//! The `cellsets.*` commands: cells of the open slide kept beside its
//! current ones, and which of them are the current ones. Everything here
//! that changes what is stored is one step of Undo.

use std::sync::Arc;

use patina_api::{Layer, Viewer};
use patina_core::Detections;
use patina_core::cell_sets::{self, REACH_UM};
use patina_core::detection::Marks;
use patina_core::prediction::{KeptCells, PredictionData, PredictionLayer, slugify_layer_id};
use serde_json::{Value, json};

use super::State;
use super::history::UndoDetectionsError;
use crate::loader::block_on;

/// A kept set that a step added, took away or changed: what it is until the
/// step is taken back, and what that brings.
pub(super) struct SetChange {
    pub id: String,
    pub to: Option<PredictionLayer>,
    pub now: Option<PredictionLayer>,
}

impl SetChange {
    fn new(layer: PredictionLayer) -> Self {
        Self {
            id: layer.id.clone(),
            to: None,
            now: Some(layer),
        }
    }

    fn gone(layer: PredictionLayer) -> Self {
        Self {
            id: layer.id.clone(),
            to: Some(layer),
            now: None,
        }
    }
}

/// How far apart two centres may be, on a slide that doesn't say how large
/// its pixels are: [`REACH_UM`] at about 40x.
const REACH_PX: f64 = 12.0;

impl State {
    pub(super) fn cell_sets(&mut self, op: &str, args: &Value) -> Result<Value, String> {
        let text = |key: &str| {
            let v = args[key].as_str().map(str::trim).filter(|s| !s.is_empty());
            v.map(str::to_owned).ok_or(format!("missing {key:?}"))
        };
        let current = &self.slide.as_ref().ok_or("no slide open")?.detections;
        match op {
            "list" => {}
            "keep" => {
                if current.is_empty() {
                    return Err("there are no cells on this slide to keep".into());
                }
                let name = text("name")
                    .unwrap_or_else(|_| format!("{}, copy", cell_sets::name_of(current)));
                let layer = self.kept_layer(current, &name);
                let label = format!("Keep a copy as {}", layer.name);
                self.change_sets(label, vec![SetChange::new(layer)], None)?;
            }
            "add" => {
                let name = self.free_name(&text("name")?);
                let mut v = args.clone();
                v["kind"] = "cells".into();
                v["id"] = slugify_layer_id(&name).into();
                v["name"] = name.clone().into();
                let mut layer = PredictionLayer::from_json(&v, None)?;
                if layer.summary().count == 0 {
                    return Err("there are no cells in that GeoJSON".into());
                }
                layer.provenance.reviewed = false;
                layer.provenance.created_by = self.actor();
                layer.provenance.created_at = self.now().unwrap_or_default();
                if let PredictionData::Cells(KeptCells(cells)) = &mut layer.data {
                    Arc::make_mut(cells).explore.name = Some(name.clone());
                }
                let label = format!("Add {name}");
                self.change_sets(label, vec![SetChange::new(layer)], None)?;
            }
            "use" => self.use_set(&text("id")?)?,
            "set" => {
                let id = text("id")?;
                let on = args["visible"].as_bool().ok_or("missing \"visible\"")?;
                if on {
                    self.kept(&id)?;
                }
                let sets = &mut self.slide.as_mut().expect("checked").cell_sets;
                sets.show(&id, on)?;
                if on {
                    self.hidden.remove(&Layer::Detections);
                }
                self.ctx.request_repaint();
            }
            "rename" => self.rename_set(args["id"].as_str(), &text("name")?)?,
            "remove" => {
                let was = self.kept(&text("id")?)?;
                let label = format!("Remove {}", was.name);
                self.change_sets(label, vec![SetChange::gone(was)], None)?;
            }
            "compare" => return self.compare_sets(args),
            other => return Err(format!("unknown cell set operation {other:?}")),
        }
        let s = self.slide.as_ref().ok_or("no slide open")?;
        Ok(s.cell_sets.json(&s.detections))
    }

    fn free_name(&self, name: &str) -> String {
        let sets = self.slide.as_ref().map(|s| &s.cell_sets);
        cell_sets::free_name(name, |id| {
            let s = self.slide.as_ref();
            sets.is_some_and(|k| k.has(id)) || s.is_some_and(|s| s.predictions.get(id).is_some())
        })
    }

    fn kept_layer(&self, cells: &Detections, name: &str) -> PredictionLayer {
        let at = self.now().unwrap_or_default();
        cell_sets::keep(cells, &self.free_name(name), &self.actor(), &at)
    }

    /// The kept set `id`, read from the project the first time.
    fn kept(&mut self, id: &str) -> Result<PredictionLayer, String> {
        let none = || format!("this slide has no kept set of cells {id:?}");
        let s = self.slide.as_mut().ok_or("no slide open")?;
        if let Some(layer) = s.cell_sets.layer(id).ok_or_else(none)? {
            return Ok(layer.clone());
        }
        let p = self.project.as_ref().ok_or_else(none)?;
        let open = p.open.as_ref().ok_or_else(none)?;
        let bytes = block_on(p.store.load_prediction(&p.id, &open.slide, id))
            .map_err(|e| format!("Could not read the set of cells: {e}"))?;
        let layer = PredictionLayer::decode(&bytes.ok_or_else(none)?)?;
        s.cell_sets.read(layer.clone());
        Ok(layer)
    }

    /// Make the kept set `id` the current one, and keep those there were.
    fn use_set(&mut self, id: &str) -> Result<(), String> {
        let set = self.kept(id)?;
        let label = format!("Switch to {}", set.name);
        let next = cell_sets::cells_of(set.clone()).ok_or("that layer has no cells")?;
        let mut changes = Vec::new();
        let current = &self.slide.as_ref().expect("checked").detections;
        if !current.is_empty() {
            let layer = self.kept_layer(current, &cell_sets::name_of(current));
            changes.push(SetChange::new(layer));
        }
        changes.push(SetChange::gone(set));
        self.change_sets(label, changes, Some((*next).clone()))?;
        self.hidden.remove(&Layer::Detections);
        Ok(())
    }

    fn rename_set(&mut self, id: Option<&str>, name: &str) -> Result<(), String> {
        let label = format!("Rename to {name}");
        let Some(id) = id else {
            let mut next = self.slide.as_ref().expect("checked").detections.clone();
            if next.is_empty() {
                return Err("there are no cells on this slide to name".into());
            }
            next.explore.name = Some(name.to_owned());
            return self.change_sets(label, Vec::new(), Some(next));
        };
        let was = self.kept(id)?;
        if was.name == name {
            return Ok(());
        }
        let cells = cell_sets::cells_of(was.clone()).ok_or("that layer has no cells")?;
        let mut new = self.kept_layer(&cells, name);
        new.provenance = was.provenance.clone();
        let visible = self.slide.as_ref().is_some_and(|s| s.cell_sets.shows(id));
        let new_id = new.id.clone();
        let changes = vec![SetChange::new(new), SetChange::gone(was)];
        self.change_sets(label, changes, None)?;
        let sets = &mut self.slide.as_mut().expect("checked").cell_sets;
        sets.show(&new_id, visible)
    }

    /// Store these changes, show them, and make them a step of Undo.
    fn change_sets(
        &mut self,
        label: String,
        changes: Vec<SetChange>,
        cells: Option<Detections>,
    ) -> Result<(), String> {
        let was = self.put_sets(&changes, cells).map_err(|e| match e {
            UndoDetectionsError::Conflict => {
                "The cells were changed elsewhere in the meantime".to_owned()
            }
            UndoDetectionsError::Other(e) => e,
        })?;
        self.remember_sets(label, changes, was);
        self.ctx.request_repaint();
        Ok(())
    }

    /// Bring every changed set from `to` to `now`, and `cells` in the place
    /// of the current ones, which are returned. New sets are stored first
    /// and old ones taken away last, so that nothing is lost on the way.
    pub(super) fn put_sets(
        &mut self,
        changes: &[SetChange],
        cells: Option<Detections>,
    ) -> Result<Option<(Detections, Marks)>, UndoDetectionsError> {
        let other = UndoDetectionsError::Other;
        for c in changes {
            self.prediction_is(&c.id, c.to.as_ref()).map_err(other)?;
        }
        let new = || changes.iter().filter_map(|c| c.now.as_ref());
        for (k, layer) in new().enumerate() {
            if let Err(e) = self.save_prediction_to_store(&layer.id, Some(layer)) {
                self.take_back(new().take(k));
                return Err(other(e));
            }
        }
        let mut was = None;
        if let Some(next) = cells {
            if let Err(e) = self.store_cells(&next) {
                self.take_back(new());
                return Err(e);
            }
            let s = self.slide.as_mut().expect("a slide is open");
            let before = s.detections.exchange(next);
            was = Some((before, s.detections.marks()));
            s.follow_names();
            self.cells_are_stored();
        }
        for c in changes.iter().filter(|c| c.now.is_none()) {
            // It is there twice then, which can be put right by hand.
            if let Err(e) = self.save_prediction_to_store(&c.id, None) {
                self.notify(format!("The old copy of these cells is still kept: {e}"));
            }
        }
        if let Some(s) = &mut self.slide {
            for c in changes {
                match &c.now {
                    Some(layer) => s.cell_sets.put(layer.clone()),
                    None => s.cell_sets.remove(&c.id),
                }
            }
        }
        Ok(was)
    }

    /// Take away sets that were kept for a run which did not go through.
    pub(super) fn unkeep(&mut self, kept: &[SetChange]) {
        self.take_back(kept.iter().filter_map(|c| c.now.as_ref()));
        if let Some(s) = &mut self.slide {
            for c in kept {
                s.cell_sets.remove(&c.id);
            }
        }
    }

    fn take_back<'a>(&self, layers: impl Iterator<Item = &'a PredictionLayer>) {
        for l in layers {
            if let Err(e) = self.save_prediction_to_store(&l.id, None) {
                log::warn!("kept cells: {e}");
            }
        }
    }

    /// Store `next` as the current cells now, not with the next autosave.
    fn store_cells(&mut self, next: &Detections) -> Result<(), UndoDetectionsError> {
        self.save_detections_over(next)?;
        let Some(p) = self.project.as_ref().filter(|p| !p.is_remote()) else {
            return Ok(());
        };
        let Some(open) = &p.open else { return Ok(()) };
        let saved = if next.is_empty() {
            block_on(p.store.save_detections(&p.id, &open.slide, None))
        } else {
            block_on(p.store.write_detections(&p.id, &open.slide, next))
        };
        saved.map_err(|e| UndoDetectionsError::Other(format!("Could not save the cells: {e}")))
    }

    fn cells_are_stored(&mut self) {
        let generation = self.slide.as_ref().map(|s| s.detections.generation());
        let open = self.project.as_mut().and_then(|p| p.open.as_mut());
        if let (Some(open), Some(generation)) = (open, generation) {
            open.saved_detections = generation;
        }
    }

    /// In the browser the server runs the models, and keeps the cells.
    #[cfg(target_arch = "wasm32")]
    pub(super) fn keep_before_run(&mut self, _: &patina_core::Region, _: &Value) -> Vec<SetChange> {
        Vec::new()
    }

    /// Before a `run` takes the place of the cells in `region`: keep those
    /// of another model. What was kept is part of the run's step of Undo.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn keep_before_run(
        &mut self,
        region: &patina_core::Region,
        run: &Value,
    ) -> Vec<SetChange> {
        let (by, Some(s)) = (self.actor(), &self.slide) else {
            return Vec::new();
        };
        let project = self.project.as_ref();
        let project = project.and_then(|p| Some((p, &p.open.as_ref()?.slide)));
        let kept = match project {
            // Nothing is saved there, so nothing is lost either.
            Some((p, _)) if !p.access.allows(patina_core::Action::Annotate) => return Vec::new(),
            Some((p, slide)) => block_on(cell_sets::keep_before_run(
                p.store.as_ref(),
                (&p.id, slide),
                &s.detections,
                region,
                run,
                &by,
            )),
            None => {
                let load = |id: String| {
                    let layer = s.cell_sets.layer(&id).flatten().cloned();
                    std::future::ready(Ok(layer.and_then(cell_sets::cells_of)))
                };
                let kept = s.cell_sets.summaries();
                let run = cell_sets::before_run(&s.detections, region, run, &kept, load, &by);
                block_on(run)
            }
        };
        match kept {
            Ok(None) => Vec::new(),
            Ok(Some(layer)) => {
                let s = self.slide.as_mut().expect("checked");
                s.cell_sets.put(layer.clone());
                vec![SetChange::new(layer)]
            }
            Err(e) => {
                self.notify(format!(
                    "The cells that were there could not be kept as a set: {e}. Undo brings them back"
                ));
                Vec::new()
            }
        }
    }

    fn compare_sets(&mut self, args: &Value) -> Result<Value, String> {
        let id = args["id"].as_str().ok_or("missing \"id\"")?;
        let kept = self.kept(id)?;
        let kept_cells = cell_sets::cells_of(kept.clone()).ok_or("that layer has no cells")?;
        let s = self.slide.as_mut().expect("checked");
        let mpp = s.info().microns_per_pixel;
        let um = args["reach_um"].as_f64().unwrap_or(REACH_UM);
        if !(um > 0.0 && um <= 50.0) {
            return Err("reach_um must be more than 0 and at most 50".into());
        }
        let reach = mpp.map_or(REACH_PX, |m| um / m);
        let (a, b) = (&s.detections, &*kept_cells);
        let (in_a, in_b) = (cell_sets::searched(a), cell_sets::searched(b));
        let inside =
            |c| cell_sets::within(in_a.as_deref(), c) && cell_sets::within(in_b.as_deref(), c);
        let c = cell_sets::compare(a, b, reach as f32, inside);
        let classes = c.classes(a, b);
        // Whether both models looked all over the slide.
        let size = [s.source.info().width(), s.source.info().height()];
        let whole = |places: &Option<Vec<[f64; 4]>>| {
            let all = |b: &[f64; 4]| {
                b[0] <= 0.0 && b[1] <= 0.0 && b[2] >= size[0] as f64 && b[3] >= size[1] as f64
            };
            places.as_ref().is_some_and(|p| p.iter().any(all))
        };
        let left_out = a.len() + b.len() - 2 * c.both.len() - c.only_a.len() - c.only_b.len();
        let table: Vec<Value> = classes
            .counts
            .iter()
            .map(|((x, y), n)| json!({ "current": x, "kept": y, "cells": n }))
            .collect();
        let out = json!({
            "current": cell_sets::name_of(a),
            "kept": kept.name,
            "both": c.both.len(),
            "only_current": c.only_a.len(),
            "only_kept": c.only_b.len(),
            "agreement": c.agreement(),
            "reach_um": mpp.map(|_| um),
            "reach_px": reach,
            "left_out": left_out,
            "area_known": in_a.is_some() && in_b.is_some(),
            "whole_slide": whole(&in_a) && whole(&in_b),
            "classes": table,
            "kappa": classes.kappa,
        });
        let chosen: Option<Vec<usize>> = match args["select"].as_str() {
            None | Some("only_kept") => None,
            Some("both") => Some(c.both.iter().map(|p| p.0).collect()),
            Some("only_current") => Some(c.only_a.clone()),
            Some(other) => {
                return Err(format!(
                    "select is both, only_current or only_kept, not {other:?}"
                ));
            }
        };
        if let Some(chosen) = chosen {
            let set = patina_core::explore::CellSet::from_indices(a.len(), chosen);
            s.detections.set_cell_selection(set);
        }
        if args["select"] == "only_kept" {
            s.cell_sets.show_only(id, c.only_b)?;
            self.hidden.remove(&Layer::Detections);
        }
        let s = self.slide.as_mut().expect("checked");
        s.cell_sets.compared = Some((id.to_owned(), s.detections.generation(), out.clone()));
        self.ctx.request_repaint();
        Ok(out)
    }
}
