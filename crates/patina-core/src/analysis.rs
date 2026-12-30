//! The [`Detector`] trait: analysis that reads slide pixels and writes
//! detections.
//!
//! A detector gets a [`TileSource`], a region and JSON parameters, and
//! returns detected objects with their measurements. It runs on a worker
//! thread, reports [`Progress`] and stops when asked. The built-in StarDist
//! cell detection (`patina-analysis`) is one; extensions add their own with
//! `Registry::add_detector` in `patina-api`, and every detector becomes an
//! `analysis.detect` choice for menus, scripts and agents.

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::annotation::Annotation;
use crate::detection::{Detection, Detections, Ring};
use crate::source::TileSource;
use crate::stain::Stain;

/// Where to look: a bounding box in level-0 pixels and, optionally, the
/// outline of the annotation it came from. Objects whose centroid falls
/// outside the outline are dropped.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Region {
    /// `[x0, y0, x1, y1]` in level-0 pixels.
    pub bounds: [f64; 4],
    /// Outer rings and holes of the annotation, in level-0 pixels; empty
    /// for the whole box. Even-odd rule, so holes need no marking.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(value_type = Vec<Vec<Vec<f32>>>))]
    pub rings: Vec<Ring>,
    /// Id of the annotation, recorded as each detection's parent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
}

impl Region {
    /// A rectangle with no outline.
    pub fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Self {
        Self {
            bounds: [x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1)],
            ..Default::default()
        }
    }

    pub fn width(&self) -> f64 {
        self.bounds[2] - self.bounds[0]
    }

    pub fn height(&self) -> f64 {
        self.bounds[3] - self.bounds[1]
    }

    /// An area annotation's outline, clipped to a `width` by `height` slide.
    pub fn of_annotation(a: &Annotation, width: f64, height: f64) -> Result<Self, String> {
        let mp = a
            .shape
            .to_multi_polygon()
            .filter(|_| a.shape.is_area())
            .ok_or("the annotation is not an area")?;
        let b = a.shape.bounds();
        let rings = mp
            .iter()
            .flat_map(|p| std::iter::once(p.exterior()).chain(p.interiors()))
            .map(|r| r.0.iter().map(|c| [c.x as f32, c.y as f32]).collect())
            .collect();
        Ok(Region {
            bounds: [
                b[0].max(0.0),
                b[1].max(0.0),
                b[2].min(width),
                b[3].min(height),
            ],
            rings,
            parent: Some(a.id.clone()),
        })
    }

    /// The rectangle or whole slide that command arguments name:
    /// `whole_slide: true`, or `rect: [x, y, width, height]` in level-0
    /// pixels, clipped to the slide. `None` when they name neither (the
    /// caller then looks for an annotation).
    pub fn from_args(args: &Value, width: f64, height: f64) -> Result<Option<Self>, String> {
        let (w, h) = (width, height);
        if args["whole_slide"].as_bool() == Some(true) {
            return Ok(Some(Region::rect(0.0, 0.0, w, h)));
        }
        if let Some(r) = args["rect"].as_array() {
            let r: Vec<f64> = r.iter().filter_map(Value::as_f64).collect();
            if r.len() != 4 || r[2] <= 0.0 || r[3] <= 0.0 {
                return Err("rect: use [x, y, width, height] in slide pixels".into());
            }
            let x0 = r[0].clamp(0.0, w);
            let y0 = r[1].clamp(0.0, h);
            return Ok(Some(Region::rect(
                x0,
                y0,
                (r[0] + r[2]).clamp(0.0, w),
                (r[1] + r[3]).clamp(0.0, h),
            )));
        }
        Ok(None)
    }

    /// Whether a level-0 point is inside the region.
    pub fn contains(&self, p: [f64; 2]) -> bool {
        let b = self.bounds;
        if p[0] < b[0] || p[1] < b[1] || p[0] >= b[2] || p[1] >= b[3] {
            return false;
        }
        if self.rings.is_empty() {
            return true;
        }
        let q = [p[0] as f32, p[1] as f32];
        self.rings
            .iter()
            .filter(|r| crate::detection::ring_contains(r, q))
            .count()
            % 2
            == 1
    }
}

/// Progress of a running analysis, shared between the worker and the UI.
#[derive(Debug, Default)]
pub struct Progress {
    done: AtomicUsize,
    total: AtomicUsize,
    cancel: AtomicBool,
    message: Mutex<String>,
}

impl Progress {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_total(&self, total: usize) {
        self.total.store(total, Ordering::Relaxed);
    }

    /// Set the units done, for work that reports its count from elsewhere
    /// (a worker on another computer).
    pub fn set_done(&self, done: usize) {
        self.done.store(done, Ordering::Relaxed);
    }

    pub fn step(&self) {
        self.done.fetch_add(1, Ordering::Relaxed);
    }

    /// `(done, total)` work units, such as tiles.
    pub fn counts(&self) -> (usize, usize) {
        (
            self.done.load(Ordering::Relaxed),
            self.total.load(Ordering::Relaxed),
        )
    }

    /// Done as a fraction from 0 to 1.
    pub fn fraction(&self) -> f32 {
        let (d, t) = self.counts();
        if t == 0 {
            0.0
        } else {
            (d as f32 / t as f32).min(1.0)
        }
    }

    /// Ask the work to stop. It returns [`CANCELLED`] soon after.
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    pub fn set_message(&self, m: impl Into<String>) {
        *self.message.lock().expect("progress lock") = m.into();
    }

    pub fn message(&self) -> String {
        self.message.lock().expect("progress lock").clone()
    }
}

/// The error a detector returns when it was cancelled.
pub const CANCELLED: &str = "cancelled";

/// What a detector found.
#[derive(Debug, Clone, Default)]
pub struct DetectorOutput {
    /// Names of the measurements, in the order of each row's values.
    pub columns: Vec<String>,
    /// Each object with its measurements.
    pub rows: Vec<(Detection, Vec<f32>)>,
    /// What was run and how (model, parameters, timings), kept with the
    /// detections so results can be traced.
    pub run: Value,
}

/// Put a finished detection run's objects into `dets`, replacing those
/// whose centroid lies in `region`, and record the run. Returns how many
/// were added. The desktop app and the server both merge this way.
pub fn merge_detections(dets: &mut Detections, region: &Region, out: DetectorOutput) -> usize {
    // Another model's cells don't go by the name of those they replace.
    let others = dets.explore.name.is_some()
        && !crate::cell_sets::replaced(dets, region, run_name(&out.run)).is_empty();
    dets.remove_where(|_, c| region.contains([f64::from(c[0]), f64::from(c[1])]));
    // None are left of the cells that were called this.
    if others || dets.is_empty() {
        dets.explore.name = None;
    }
    let n = out.rows.len();
    dets.append(&out.columns, out.rows);
    // What only the replaced cells were measured in is gone with them: an
    // empty column reads as a measurement of these.
    dets.drop_empty_columns(&out.columns);
    let mut run = out.run;
    // Which cells are this run's: the next one may find others beside them.
    if let Some(r) = run.as_object_mut() {
        let new = &dets.items()[dets.len() - n..];
        let ids = new.first().zip(new.last()).map(|(a, b)| [a.id, b.id]);
        r.insert("ids".into(), json!(ids.map_or(Vec::new(), Vec::from)));
    }
    dets.runs.push(run);
    n
}

/// The detection runs whose cells are on the slide, newest first, each with
/// how many of them it found. `mine` says which cells to look at; those no
/// run found (imported ones) are counted last, without a run.
pub fn runs_behind(
    dets: &Detections,
    mine: impl Fn(&Detection) -> bool,
) -> Vec<(Option<&Value>, usize)> {
    let pair = |v: &Value| Some((v.get(0)?.as_u64()?, v.get(1)?.as_u64()?));
    // A run saved before runs kept their cells' ids goes by its region, and
    // one without that by being the newest.
    type Found = Box<dyn Fn(&Detection, [f32; 2]) -> bool>;
    let runs: Vec<(&Value, Found)> = dets
        .runs
        .iter()
        .rev()
        .filter(|r| r["catalogLayer"].is_null() && run_name(r).is_some())
        .map(|r| {
            let found: Found = if let Some((a, b)) = pair(&r["ids"]) {
                Box::new(move |d, _| (a..=b).contains(&d.id))
            } else if r["ids"].is_array() || r["objects"].as_u64() == Some(0) {
                Box::new(|_, _| false)
            } else if let Ok(b) = serde_json::from_value::<[f64; 4]>(r["region"].clone()) {
                let region = Region::rect(b[0], b[1], b[2], b[3]);
                Box::new(move |_, c| region.contains([f64::from(c[0]), f64::from(c[1])]))
            } else {
                Box::new(|_, _| true)
            };
            (r, found)
        })
        .collect();
    let mut counts = vec![0; runs.len() + 1];
    for (i, d) in dets.items().iter().enumerate().filter(|(_, d)| mine(d)) {
        let c = dets.centroid(i);
        let at = runs.iter().position(|(_, found)| found(d, c));
        counts[at.unwrap_or(runs.len())] += 1;
    }
    let runs = runs.iter().map(|(r, _)| Some(*r)).chain([None]);
    runs.zip(counts).filter(|(_, n)| *n > 0).collect()
}

/// Why the runs behind these cells may have done badly, each reason once.
/// `mine` says which cells to look at.
pub fn cautions_behind(dets: &Detections, mine: impl Fn(&Detection) -> bool) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for (run, _) in runs_behind(dets, mine) {
        let said = run.and_then(|r| r["cautions"].as_array());
        for c in said.into_iter().flatten().filter_map(Value::as_str) {
            if !out.iter().any(|o| o == c) {
                out.push(c.to_owned());
            }
        }
    }
    out
}

/// What a detection run is called: its model, or the method that needs none.
pub fn run_name(run: &Value) -> Option<&str> {
    ["model", "name"]
        .iter()
        .find_map(|k| run[k].as_str().filter(|s| !s.is_empty()))
        // Saved before such runs had a name.
        .or_else(|| (run["detector"] == "nuclei-threshold").then_some("Nuclei by threshold"))
        .or_else(|| run["detector"].as_str())
}

/// Put compartment measurements into `dets` and re-apply its gating.
/// `ids[k]` is the detection id of object `k` when measuring started, so
/// values land on the right cells even if detections changed meanwhile;
/// cells since deleted are skipped. Returns how many cells got values, the
/// number of columns, and why the gating could not be re-applied, if so.
pub fn merge_measurements(
    dets: &mut Detections,
    ids: &[u64],
    columns: &[String],
    rows: Vec<(usize, Vec<f32>)>,
) -> (usize, usize, Option<String>) {
    let index: std::collections::HashMap<u64, usize> = dets
        .items()
        .iter()
        .enumerate()
        .map(|(i, d)| (d.id, i))
        .collect();
    let rows: Vec<(usize, Vec<f32>)> = rows
        .into_iter()
        .filter_map(|(k, v)| Some((*index.get(ids.get(k)?)?, v)))
        .collect();
    let n = rows.len();
    dets.set_values(columns, &rows);
    let gating = match dets.gating.clone() {
        Some(g) if !g.markers.is_empty() => g.apply(dets).err(),
        _ => None,
    };
    (n, columns.len(), gating)
}

/// A background analysis job on a Patina server, as its API reports it.
/// The desktop app, the browser build and agents read the same shape.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct JobStatus {
    pub id: String,
    /// `detect`, `measure`, `slide_qc`, `phi_check` or `models` (a model
    /// download).
    pub kind: String,
    /// `queued`, `running`, `cancelling`, `done`, `failed` or `cancelled`.
    /// A job the server was running when it stopped is `failed` with an
    /// error that says so, unless it could be started again.
    pub state: String,
    /// Who started it.
    pub user: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slide: Option<String>,
    /// What runs, for people: "Cell detection: StarDist H&E nuclei".
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detector: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region: Option<Region>,
    /// Work units (tiles, blocks or files) done and in all.
    #[serde(default)]
    pub done: usize,
    #[serde(default)]
    pub total: usize,
    #[serde(default)]
    pub fraction: f32,
    #[serde(default)]
    pub message: String,
    /// RFC 3339 times.
    pub created: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished: Option<String>,
    /// Seconds spent running so far (not counting the queue).
    #[serde(default)]
    pub seconds: f64,
    /// What it produced: `objects` for detection, `cells` and `columns`
    /// for measuring, `models` for a download.
    #[serde(default)]
    pub result: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// The storage location the job's slide is in, when it is in one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location: Option<String>,
    /// The worker running it, when a worker near the data runs it rather
    /// than the server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker: Option<String>,
    /// Why it runs where it does, for people: "on a worker next to
    /// archive (jobs = auto, gpu-1 asked 12 s ago)".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placement: Option<String>,
    /// What the jobs started together share, such as those of one run over
    /// many slides.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<String>,
    /// How many others must end before it can start, while it is queued. Not
    /// given in lists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ahead: Option<usize>,
}

impl JobStatus {
    /// Done, failed or cancelled: nothing more will happen.
    pub fn finished(&self) -> bool {
        matches!(self.state.as_str(), "done" | "failed" | "cancelled")
    }
}

/// What a detector would look at, before it does ([`Detector::plan`]).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Plan {
    /// Work units, all about as long as each other.
    pub tiles: usize,
    /// What they cover, in mm²; `None` when the slide has no pixel size.
    pub area_mm2: Option<f64>,
}

/// One machine's share of a detection that several do together.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Share {
    /// From 0.
    pub part: usize,
    pub of: usize,
}

impl Share {
    pub const ALL: Self = Self { part: 0, of: 1 };

    /// Which of `n` units are this share's. The shares have as many each, or
    /// one more, and together they are all of them, once.
    pub fn range(&self, n: usize) -> std::ops::Range<usize> {
        let at = |part: usize| part * n / self.of.max(1);
        at(self.part)..at(self.part + 1)
    }
}

/// The slides a detector does well on, so that a person hears before a run,
/// and reads in its record, that theirs is not one of them.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MadeFor {
    /// The coarsest pixels, in µm, at which it still finds most nuclei.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coarsest_um: Option<f64>,
    /// What to know before using it on a slide with this stain
    /// ([`Stain::id`]).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub stains: BTreeMap<String, String>,
}

impl MadeFor {
    /// What to know before a run with `params` on a slide of `mpp` µm per
    /// pixel, stained with `stain` where that is known.
    pub fn cautions(&self, mpp: Option<f64>, stain: Option<Stain>, params: &Value) -> Vec<String> {
        let mut out = Vec::new();
        let asked = params["pixel_size_um"].as_f64().unwrap_or(0.0);
        // Two decimals, as they are shown: 1.004 is not coarser than 1.
        let round = |um: f64| (um * 100.0).round() / 100.0;
        if let (Some(most), Some(mpp)) = (self.coarsest_um, mpp.filter(|m| *m > 0.0)) {
            let (mpp, asked) = (round(mpp), round(asked));
            if mpp > most {
                out.push(format!(
                    "This slide is too coarse for this method: {mpp} µm per pixel, and it needs \
                     {most} or finer. Expect it to miss many nuclei."
                ));
            } else if asked > most {
                out.push(format!(
                    "A pixel size of {asked} µm is too coarse for this method, which needs {most} \
                     or finer. Expect it to miss many nuclei."
                ));
            }
        }
        out.extend(stain.and_then(|s| self.stains.get(s.id()).cloned()));
        out
    }
}

/// Work that reads tiles and writes detections.
///
/// Implementations block (they run on a worker thread) and should check
/// [`Progress::cancelled`] between tiles.
pub trait Detector: Send + Sync {
    /// Namespaced id, such as `stardist-he` or `my-extension.threshold`.
    fn id(&self) -> &str;
    /// Name for menus.
    fn label(&self) -> &str;
    /// One sentence for agents and tooltips.
    fn description(&self) -> &str {
        ""
    }
    /// What a person should know before choosing it, in a sentence or two
    /// that the detection dialogs show; empty for nothing.
    fn about(&self) -> &str {
        ""
    }
    /// About how long one tile of [`Self::plan`] takes without a graphics
    /// card, to say beforehand how long a whole slide will take.
    fn seconds_a_tile(&self) -> usize {
        1
    }
    /// JSON Schema of the parameters object.
    fn params(&self) -> Value {
        serde_json::json!({ "type": "object" })
    }
    /// `Err` with a reason when it cannot run here, such as a missing model
    /// file.
    fn available(&self) -> Result<(), String> {
        Ok(())
    }
    /// `Err` with a reason when it cannot read a slide with these
    /// channels (a fluorescence model on an RGB slide), so a request is
    /// refused before a job starts (N48).
    fn fits(&self, _channels: &crate::Channels) -> Result<(), String> {
        Ok(())
    }
    /// The slides it does well on.
    fn made_for(&self) -> MadeFor {
        MadeFor::default()
    }
    /// Find objects in `region` of `source`.
    fn detect(
        &self,
        source: &dyn TileSource,
        region: &Region,
        params: &Value,
        progress: &Progress,
    ) -> Result<DetectorOutput, String>;

    /// What [`Self::detect`] would look at. `None` for a detector whose work
    /// can't be shared: then [`Self::detect_share`] and [`Self::join`] fail.
    fn plan(
        &self,
        _source: &dyn TileSource,
        _region: &Region,
        _params: &Value,
    ) -> Result<Option<Plan>, String> {
        Ok(None)
    }
    /// Do one share of [`Self::detect`]. [`Self::join`] of every share gives
    /// what `detect` does, whichever machines did them.
    fn detect_share(
        &self,
        _source: &dyn TileSource,
        _region: &Region,
        _params: &Value,
        _share: Share,
        _progress: &Progress,
    ) -> Result<DetectorOutput, String> {
        Err(format!("{} can't share its work", self.label()))
    }
    /// Put the shares together, and count once what two of them found.
    fn join(&self, _shares: Vec<DetectorOutput>) -> Result<DetectorOutput, String> {
        Err(format!("{} can't share its work", self.label()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Cells side by side, each found by its own run, and those of a run
    /// saved before runs kept ids.
    #[test]
    fn cells_belong_to_the_run_that_found_them() {
        let cell = |x: f32| {
            let nucleus = vec![[x, 0.0], [x + 2.0, 0.0], [x + 2.0, 2.0], [x, 2.0]];
            let d = Detection {
                nucleus,
                ..Default::default()
            };
            (d, Vec::new())
        };
        let mut d = Detections::new();
        d.append(&[], vec![cell(0.0), cell(10.0), cell(100.0)]);
        d.runs.push(json!({ "model": "Old" }));
        let find = |d: &mut Detections, name: &str, x: f64, rows: Vec<f32>| {
            let out = DetectorOutput {
                columns: Vec::new(),
                rows: rows.into_iter().map(cell).collect(),
                run: json!({ "detector": "nuclei-threshold", "name": name }),
            };
            merge_detections(d, &Region::rect(x, -5.0, 20.0, 20.0), out)
        };
        let named = |d: &Detections| -> Vec<(String, usize)> {
            let all = runs_behind(d, |_| true).into_iter();
            let name = |r: Option<&Value>| r.and_then(run_name).unwrap_or("?").to_owned();
            all.map(|(r, n)| (name(r), n)).collect()
        };
        assert_eq!(named(&d), [("Old".to_owned(), 3)]);
        // One saved with its region only has the cells that lie in it.
        let mut old = Detections::new();
        old.append(&[], vec![cell(0.0), cell(10.0), cell(100.0)]);
        old.runs.push(json!({ "model": "Old" }));
        old.runs
            .push(json!({ "model": "Right", "region": [90.0, -5.0, 120.0, 20.0] }));
        let of = [("Right".to_owned(), 1), ("Old".to_owned(), 2)];
        assert_eq!(named(&old), of);
        assert_eq!(find(&mut d, "First", -1.0, vec![5.0, 6.0]), 2);
        assert_eq!(named(&d), [("First".to_owned(), 2), ("Old".to_owned(), 1)]);
        // One that finds nothing takes the cells away and has none.
        assert_eq!(find(&mut d, "Second", -1.0, vec![]), 0);
        assert_eq!(named(&d), [("Old".to_owned(), 1)]);
    }

    #[test]
    fn a_measurement_goes_with_the_last_cell_that_had_it() {
        let find = |d: &mut Detections, x: f32, column: &str| {
            let nucleus = vec![[x, 0.0], [x + 2.0, 0.0], [x + 2.0, 2.0], [x, 2.0]];
            let cell = Detection {
                nucleus,
                ..Default::default()
            };
            let out = DetectorOutput {
                columns: vec!["Area".to_owned(), column.to_owned()],
                rows: vec![(cell, vec![x, 0.5])],
                run: json!({}),
            };
            merge_detections(
                d,
                &Region::rect(f64::from(x) - 1.0, -1.0, f64::from(x) + 4.0, 4.0),
                out,
            )
        };
        let mut d = Detections::new();
        find(&mut d, 0.0, "DAB");
        find(&mut d, 10.0, "DAB");
        find(&mut d, 0.0, "Circularity");
        assert_eq!(d.columns(), ["Area", "DAB", "Circularity"]);
        find(&mut d, 10.0, "Circularity");
        assert_eq!(d.columns(), ["Area", "Circularity"]);
        assert_eq!(d.row(0), &[0.0, 0.5]);
        assert_eq!(d.row(1), &[10.0, 0.5]);
    }

    #[test]
    fn region_outline_and_holes() {
        let mut r = Region::rect(0.0, 0.0, 100.0, 100.0);
        assert!(r.contains([50.0, 50.0]));
        assert!(!r.contains([150.0, 50.0]));
        r.rings = vec![
            vec![[0.0, 0.0], [100.0, 0.0], [100.0, 100.0], [0.0, 100.0]],
            vec![[40.0, 40.0], [60.0, 40.0], [60.0, 60.0], [40.0, 60.0]],
        ];
        assert!(r.contains([10.0, 10.0]));
        assert!(!r.contains([50.0, 50.0]));
    }

    #[test]
    fn shares_are_everything_once() {
        for (n, of) in [(0, 3), (2, 5), (7, 3), (600, 1), (1201, 40)] {
            let all: Vec<usize> = (0..of)
                .flat_map(|part| Share { part, of }.range(n))
                .collect();
            assert_eq!(all, (0..n).collect::<Vec<_>>(), "{n} in {of}");
        }
    }

    /// Issue 736.
    #[test]
    fn a_slide_a_method_is_not_made_for_is_told() {
        let m = MadeFor {
            coarsest_um: Some(1.0),
            stains: [("H-DAB".to_owned(), "Trained on H&E.".to_owned())].into(),
        };
        let none = json!({});
        assert!(m.cautions(Some(0.5), Some(Stain::He), &none).is_empty());
        assert!(m.cautions(Some(1.004), None, &none).is_empty());
        // Nothing is known, so nothing is claimed.
        assert!(m.cautions(None, None, &none).is_empty());
        let said = m.cautions(Some(2.0), Some(Stain::HDab), &none);
        assert!(said[0].contains("2 µm per pixel"), "{said:?}");
        assert_eq!(said[1], "Trained on H&E.");
        // A fine slide, read coarsely on purpose.
        let said = m.cautions(Some(0.25), None, &json!({ "pixel_size_um": 2.0 }));
        assert!(said[0].starts_with("A pixel size of 2 µm"), "{said:?}");
        assert!(
            MadeFor::default()
                .cautions(Some(9.0), None, &none)
                .is_empty()
        );
    }

    #[test]
    fn progress_counts_and_cancels() {
        let p = Progress::new();
        p.set_total(4);
        p.step();
        assert_eq!(p.fraction(), 0.25);
        assert!(!p.cancelled());
        p.cancel();
        assert!(p.cancelled());
    }
}
