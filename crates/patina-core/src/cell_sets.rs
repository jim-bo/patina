//! Two sets of cells on the same slide, such as two models' results: which
//! cells both found, which only one did, and where their classes differ.
//!
//! Cells are paired one to one by how close their centres are, nearest pair
//! first. That suits sets whose outlines differ in kind (a nucleus in one, a
//! whole cell in the other), and stays quick on a whole slide. It says
//! nothing about how well the outlines agree, and neither set is the truth.
//!
//! A slide has one current set, which is measured, classified and explored.
//! The others are kept beside it as prediction layers ([`KeptCells`]), so
//! that a run by another model takes nothing away ([`replaced`], [`holds`]).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use crate::Detections;
use crate::analysis::{Region, run_name, runs_behind};
use crate::multiplex::cohen_kappa;
use crate::prediction::{
    KeptCells, PredictionData, PredictionDisplay, PredictionLayer, PredictionProvenance,
    PredictionSummary, slugify_layer_id,
};
use crate::{PatinaError, ProjectId, ProjectStore, SlideId};

/// What a set of cells is called: what a person named it, or else the model
/// that found the newest of its cells.
pub fn name_of(cells: &Detections) -> String {
    if let Some(name) = &cells.explore.name {
        return name.clone();
    }
    let runs = runs_behind(cells, |_| true);
    let model = runs.into_iter().find_map(|(run, _)| run_name(run?));
    model.unwrap_or(imported(cells)).to_owned()
}

/// What came from a file is called.
fn imported(cells: &Detections) -> &'static str {
    if cells.are_tiles() {
        "Imported tiles"
    } else {
        "Imported cells"
    }
}

/// Which models found these cells and how many each, most first. Those that
/// came from a file are counted as "Imported cells".
pub fn found_by(cells: &Detections) -> Vec<(String, usize)> {
    let mut by: Vec<(String, usize)> = Vec::new();
    for (run, n) in runs_behind(cells, |_| true) {
        let name = run.and_then(run_name).unwrap_or(imported(cells));
        match by.iter_mut().find(|b| b.0 == name) {
            Some(b) => b.1 += n,
            None => by.push((name.to_owned(), n)),
        }
    }
    by.sort_by_key(|b| std::cmp::Reverse(b.1));
    by
}

/// `name`, or with a number after it if a set of that name is `taken`. The
/// ids are told apart too, as `"A b"` and `"A-b"` have the same one.
pub fn free_name(name: &str, taken: impl Fn(&str) -> bool) -> String {
    let free = |n: &String| !taken(&slugify_layer_id(n));
    let names = (2..).map(|k| format!("{name} ({k})"));
    let mut names = std::iter::once(name.to_owned()).chain(names);
    names.find(free).expect("there is always another number")
}

/// `cells` as a layer to keep beside the current set. They stay called
/// `name` when they are the current ones again.
pub fn keep(cells: &Detections, name: &str, by: &str, at: &str) -> PredictionLayer {
    let mut cells = cells.clone();
    cells.explore.name = Some(name.to_owned());
    cells.select(None);
    let method = runs_behind(&cells, |_| true)
        .into_iter()
        .find_map(|(run, _)| run_name(run?))
        .unwrap_or_default()
        .to_owned();
    PredictionLayer {
        id: slugify_layer_id(name),
        name: name.to_owned(),
        provenance: PredictionProvenance {
            method,
            created_by: by.to_owned(),
            created_at: at.to_owned(),
            ..PredictionProvenance::default()
        },
        display: PredictionDisplay::default(),
        data: PredictionData::Cells(KeptCells(Arc::new(cells))),
    }
}

/// The cells in `region` that a run of the model `by` would replace though
/// that model did not find them.
pub fn replaced(cells: &Detections, region: &Region, by: Option<&str>) -> Vec<usize> {
    let inside: Vec<usize> = (0..cells.len())
        .filter(|&i| region.contains(cells.centroid(i).map(f64::from)))
        .collect();
    let ids: HashSet<u64> = inside.iter().map(|&i| cells.items()[i].id).collect();
    let runs = runs_behind(cells, |d| ids.contains(&d.id));
    let same = |run: Option<&serde_json::Value>| by.is_some() && run.and_then(run_name) == by;
    if runs.iter().all(|(run, _)| same(*run)) {
        return Vec::new();
    }
    // A model's own cells give way to its newer ones, as ever.
    let own: Vec<(u64, u64)> = cells
        .runs
        .iter()
        .filter(|r| same(Some(r)))
        .filter_map(|r| Some((r["ids"][0].as_u64()?, r["ids"][1].as_u64()?)))
        .collect();
    let id = |i: usize| cells.items()[i].id;
    inside
        .into_iter()
        .filter(|&i| !own.iter().any(|(a, b)| (*a..=*b).contains(&id(i))))
        .collect()
}

/// Whether `kept` has all of these `cells` as they are, with their
/// measurements, so that taking them off the slide loses nothing.
pub fn holds(kept: &Detections, cells: &Detections, which: &[usize]) -> bool {
    let at: HashMap<u64, usize> = kept.items().iter().map(|d| d.id).zip(0..).collect();
    let columns: Vec<(usize, Option<usize>)> = (0..)
        .zip(cells.columns())
        .map(|(c, name)| (c, kept.column_index(name)))
        .collect();
    which.iter().all(|&i| {
        let cell = &cells.items()[i];
        let Some(&k) = at.get(&cell.id).filter(|&&k| kept.items()[k] == *cell) else {
            return false;
        };
        columns.iter().all(|&(c, there)| {
            let v = cells.value(i, c);
            v.is_nan() || there.is_some_and(|there| kept.value(k, there) == v)
        })
    })
}

/// Before a `run` in `region` puts its cells in the place of these: if that
/// would take away another model's cells which no kept set has, the layer
/// that keeps them. `kept` are the sets there are, `load` reads one.
pub async fn before_run<F>(
    cells: &Detections,
    region: &Region,
    run: &serde_json::Value,
    kept: &[PredictionSummary],
    load: impl Fn(String) -> F,
    by: &str,
) -> crate::Result<Option<PredictionLayer>>
where
    F: Future<Output = crate::Result<Option<Arc<Detections>>>>,
{
    let lost = replaced(cells, region, run_name(run));
    if lost.is_empty() {
        return Ok(None);
    }
    let sets = kept.iter().filter(|s| s.kind == "cells");
    for s in sets.filter(|s| s.count >= lost.len()) {
        if load(s.id.clone())
            .await?
            .is_some_and(|k| holds(&k, cells, &lost))
        {
            return Ok(None);
        }
    }
    let name = free_name(&name_of(cells), |id| kept.iter().any(|s| s.id == id));
    let at = crate::time::now_rfc3339().unwrap_or_default();
    Ok(Some(keep(cells, &name, by, &at)))
}

/// [`before_run`] for a slide of a project, where the layer is saved too.
pub async fn keep_before_run(
    store: &dyn ProjectStore,
    (project, slide): (&ProjectId, &SlideId),
    cells: &Detections,
    region: &Region,
    run: &serde_json::Value,
    by: &str,
) -> crate::Result<Option<PredictionLayer>> {
    if cells.is_empty() {
        return Ok(None);
    }
    let kept = store.list_predictions(project, slide).await?;
    let load = |id: String| async move {
        let bytes = store.load_prediction(project, slide, &id).await?;
        let layer = bytes.map(|b| PredictionLayer::decode(&b)).transpose();
        Ok(layer.map_err(PatinaError::Backend)?.and_then(cells_of))
    };
    let layer = before_run(cells, region, run, &kept, load, by).await?;
    if let Some(l) = &layer {
        let bytes = Some(l.encode());
        store.save_prediction(project, slide, &l.id, bytes).await?;
    }
    Ok(layer)
}

/// The cells of a layer that keeps some.
pub fn cells_of(layer: PredictionLayer) -> Option<Arc<Detections>> {
    match layer.data {
        PredictionData::Cells(KeptCells(cells)) => Some(cells),
        _ => None,
    }
}

/// The rectangles in which cells were looked for, or `None` when that isn't
/// known for some of them (imported cells, say).
pub fn searched(cells: &Detections) -> Option<Vec<[f64; 4]>> {
    let runs = runs_behind(cells, |_| true);
    // One that found nothing also looked.
    let all = cells.runs.iter().filter(|r| run_name(r).is_some());
    if runs.iter().any(|(run, _)| run.is_none()) {
        return None;
    }
    all.map(|r| serde_json::from_value(r["region"].clone()).ok())
        .collect()
}

/// Whether a point is in a place that [`searched`] gave.
pub fn within(places: Option<&[[f64; 4]]>, c: [f32; 2]) -> bool {
    let [x, y] = c.map(f64::from);
    places.is_none_or(|p| {
        p.iter()
            .any(|b| (b[0]..=b[2]).contains(&x) && (b[1]..=b[3]).contains(&y))
    })
}

/// How far apart two centres may be and still be the same cell, when nobody
/// says otherwise: about the radius of a small nucleus.
pub const REACH_UM: f64 = 3.0;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Comparison {
    /// Indices of the same cell in the first set and in the second.
    pub both: Vec<(usize, usize)>,
    pub only_a: Vec<usize>,
    pub only_b: Vec<usize>,
}

impl Comparison {
    /// How much the sets agree on where cells are, from 0 to 1: twice the
    /// shared cells over all cells of both. `None` without any cells.
    pub fn agreement(&self) -> Option<f64> {
        patina_stats::f1(self.both.len(), self.only_a.len(), self.only_b.len())
    }

    /// The class each set gave the shared cells, with how many have that
    /// pair, and Cohen's kappa over them. Cells without a class in either
    /// set are left out: no class is no opinion.
    pub fn classes<'a>(&self, a: &'a Detections, b: &'a Detections) -> Classes<'a> {
        let pairs: Vec<(&str, &str)> = self
            .both
            .iter()
            .filter_map(|&(i, j)| {
                let (a, b) = (&a.items()[i].class, &b.items()[j].class);
                Some((a.as_deref()?, b.as_deref()?))
            })
            .collect();
        let mut counts = BTreeMap::new();
        for pair in &pairs {
            *counts.entry(*pair).or_insert(0) += 1;
        }
        Classes {
            counts,
            kappa: cohen_kappa(&pairs).1,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Classes<'a> {
    pub counts: BTreeMap<(&'a str, &'a str), usize>,
    /// `None` when there is nothing to compare, or only one class.
    pub kappa: Option<f64>,
}

/// Pair the cells of `a` and `b` whose centres are at most `reach` full-size
/// pixels apart, among those `inside` says to look at. Sets found in
/// different areas should be compared only where both looked: elsewhere,
/// every cell counts as missed by the other.
pub fn compare(
    a: &Detections,
    b: &Detections,
    reach: f32,
    inside: impl Fn([f32; 2]) -> bool,
) -> Comparison {
    let reach = if reach.is_finite() {
        reach.max(0.0)
    } else {
        0.0
    };
    let side = reach.max(1.0);
    let square = |c: [f32; 2]| c.map(|v| (v / side).floor() as i64);
    let looked_at = |d: &Detections| -> Vec<(usize, [f32; 2])> {
        let all = (0..d.len()).map(|i| (i, d.centroid(i)));
        all.filter(|(_, c)| inside(*c)).collect()
    };
    let (in_a, in_b) = (looked_at(a), looked_at(b));

    let mut squares: HashMap<[i64; 2], Vec<(usize, [f32; 2])>> = HashMap::new();
    for &(j, c) in &in_b {
        squares.entry(square(c)).or_default().push((j, c));
    }
    let mut near: Vec<(f32, usize, usize)> = Vec::new();
    for &(i, c) in &in_a {
        let [x, y] = square(c);
        for at in (x - 1..=x + 1).flat_map(|x| (y - 1..=y + 1).map(move |y| [x, y])) {
            for &(j, d) in squares.get(&at).into_iter().flatten() {
                let far = (c[0] - d[0]).hypot(c[1] - d[1]);
                if far <= reach {
                    near.push((far, i, j));
                }
            }
        }
    }
    // By place in the sets where the distance is the same, so that the
    // answer never depends on the order of a hash map.
    near.sort_unstable_by(|p, q| p.0.total_cmp(&q.0).then((p.1, p.2).cmp(&(q.1, q.2))));
    let (mut had_a, mut had_b) = (vec![false; a.len()], vec![false; b.len()]);
    let mut both = Vec::new();
    for (_, i, j) in near {
        if !had_a[i] && !had_b[j] {
            (had_a[i], had_b[j]) = (true, true);
            both.push((i, j));
        }
    }
    both.sort_unstable();
    let rest = |all: Vec<(usize, _)>, had: &[bool]| {
        let left = all.into_iter().map(|(i, _)| i);
        left.filter(|i| !had[*i]).collect()
    };
    Comparison {
        only_a: rest(in_a, &had_a),
        only_b: rest(in_b, &had_b),
        both,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Detection;

    fn set(cells: &[(f32, f32, Option<&str>)]) -> Detections {
        let mut d = Detections::new();
        let rows = cells.iter().map(|&(x, y, class)| {
            let nucleus = vec![
                [x - 4.0, y - 4.0],
                [x + 4.0, y - 4.0],
                [x + 4.0, y + 4.0],
                [x - 4.0, y + 4.0],
            ];
            let cell = Detection {
                nucleus,
                class: class.map(str::to_owned),
                ..Detection::default()
            };
            (cell, Vec::new())
        });
        d.append(&[], rows.collect());
        d
    }

    fn at(cells: &[(f32, f32)]) -> Detections {
        set(&cells.iter().map(|&(x, y)| (x, y, None)).collect::<Vec<_>>())
    }

    /// What `model` finds at these places, put on the slide.
    fn run(onto: &mut Detections, model: &str, region: [f64; 4], cells: &[(f32, f32)]) {
        let found = at(cells);
        let rows = found.items().iter().cloned().map(|d| (d, vec![1.5]));
        let out = crate::analysis::DetectorOutput {
            columns: vec!["Area".into()],
            rows: rows.collect(),
            run: serde_json::json!({ "model": model }),
        };
        crate::analysis::merge_detections(onto, &rect(region), out);
    }

    fn rect([x, y, x1, y1]: [f64; 4]) -> Region {
        Region::rect(x, y, x1, y1)
    }

    const ALL: [f64; 4] = [0.0, 0.0, 1000.0, 1000.0];

    /// Reading a stored set and writing it again gives the same bytes, or it
    /// would look as if somebody had changed it.
    #[test]
    fn a_kept_set_reads_back_exactly() {
        for k in 0..2000u32 {
            let seconds = f64::from(k).mul_add(0.000_731_419, 0.151_260_341);
            let mut d = set(&[(10.0, 10.0, None)]);
            let run = serde_json::json!({ "model": "A", "seconds": seconds, "ids": [0, 0] });
            d.runs.push(run);
            let layer = keep(&d, "A", "me", "2026-12-29T00:00:00Z");
            let bytes = layer.encode();
            let again = PredictionLayer::decode(&bytes).unwrap();
            assert_eq!(again.encode(), bytes, "{seconds}");
            assert_eq!(again.content_fingerprint(), layer.content_fingerprint());
        }
    }

    /// The browser's build orders the fields of a run by name, the server's
    /// keeps them as they came. Both have to give the same fingerprint.
    #[test]
    fn a_kept_set_is_the_same_whatever_the_order_of_its_settings() {
        let content = |run: &str| {
            let mut d = set(&[(10.0, 10.0, None)]);
            d.runs.push(serde_json::from_str(run).unwrap());
            keep(&d, "A", "me", "").content_fingerprint()
        };
        assert_eq!(
            content(r#"{"name":"A","ids":[0,0],"at":{"y":1,"x":2}}"#),
            content(r#"{"at":{"x":2,"y":1},"ids":[0,0],"name":"A"}"#)
        );
    }

    #[test]
    fn another_models_cells_do_not_take_the_name() {
        let run = |model: &str, at: f32| crate::analysis::DetectorOutput {
            columns: Vec::new(),
            rows: set(&[(at, 10.0, None)])
                .items()
                .iter()
                .map(|d| (d.clone(), Vec::new()))
                .collect(),
            run: serde_json::json!({ "model": model }),
        };
        let everywhere = Region::rect(0.0, 0.0, 100.0, 100.0);
        let mut d = Detections::new();
        crate::analysis::merge_detections(&mut d, &everywhere, run("A", 10.0));
        let left = Region::rect(200.0, 0.0, 300.0, 100.0);
        crate::analysis::merge_detections(&mut d, &left, run("A", 250.0));
        d.explore.name = Some("Mine".into());
        crate::analysis::merge_detections(&mut d, &everywhere, run("A", 12.0));
        assert_eq!(name_of(&d), "Mine", "the same model again");
        crate::analysis::merge_detections(&mut d, &everywhere, run("B", 10.0));
        assert_eq!(name_of(&d), "B");
        // The other model's cells beside them are still there.
        let mut by = found_by(&d);
        by.sort();
        assert_eq!(by, [("A".to_owned(), 1), ("B".to_owned(), 1)]);
    }

    #[test]
    fn another_models_cells_are_the_ones_to_keep() {
        let mut d = Detections::new();
        run(&mut d, "A", ALL, &[(10.0, 10.0), (500.0, 500.0)]);
        assert_eq!(name_of(&d), "A");
        assert!(replaced(&d, &rect(ALL), Some("A")).is_empty());
        assert_eq!(replaced(&d, &rect(ALL), Some("B")), [0, 1]);
        let corner = rect([0.0, 0.0, 100.0, 100.0]);
        assert_eq!(replaced(&d, &corner, Some("B")), [0]);
        let empty = rect([700.0, 700.0, 800.0, 800.0]);
        assert!(replaced(&d, &empty, Some("B")).is_empty());

        // Once kept, another run beside it has nothing more to keep.
        let kept = keep(&d, "A", "me", "");
        let PredictionData::Cells(KeptCells(kept)) = &kept.data else {
            panic!("not cells")
        };
        run(&mut d, "B", [0.0, 0.0, 100.0, 100.0], &[(12.0, 12.0)]);
        let lost = replaced(&d, &rect(ALL), Some("B"));
        assert_eq!(lost.len(), 1, "one of A is still there");
        assert!(holds(kept, &d, &lost));
        let lost = replaced(&d, &rect(ALL), Some("A"));
        assert!(!holds(kept, &d, &lost), "B's cell isn't kept anywhere");
        let old: Vec<usize> = (0..2).filter(|&i| d.items()[i].id == 1).collect();
        assert!(holds(kept, &d, &old));
        d.set_values(&["New".to_owned()], &[(old[0], vec![3.0])]);
        assert!(!holds(kept, &d, &old), "it was measured since");
    }

    #[test]
    fn imported_cells_and_renamed_sets_have_names() {
        let mut d = at(&[(10.0, 10.0)]);
        assert_eq!(name_of(&d), "Imported cells");
        assert_eq!(replaced(&d, &rect(ALL), None), [0]);
        d.explore.name = Some("Checked".into());
        assert_eq!(name_of(&d), "Checked");
        let back = Detections::decode(&d.encode()).unwrap();
        assert_eq!(name_of(&back), "Checked");
        run(&mut d, "B", ALL, &[(1.0, 1.0)]);
        assert_eq!(name_of(&d), "B", "none of those called so are left");

        let taken = ["a-b", "a-b-2"].map(|id| id.to_owned());
        assert_eq!(free_name("New", |id| taken.iter().any(|t| t == id)), "New");
        let next = free_name("A b", |id| taken.iter().any(|t| t == id));
        assert_eq!(next, "A b (2)");
    }

    #[test]
    fn sets_are_compared_only_where_both_looked() {
        let mut d = Detections::new();
        run(&mut d, "A", ALL, &[(10.0, 10.0)]);
        assert_eq!(searched(&d), None, "the run doesn't say");
        d.runs[0]["region"] = serde_json::json!([0, 0, 100, 100]);
        let places = searched(&d).unwrap();
        assert!(within(Some(&places), [100.0, 5.0]));
        assert!(!within(Some(&places), [101.0, 5.0]));
        assert!(within(None, [101.0, 5.0]));
        assert_eq!(searched(&at(&[(1.0, 1.0)])), None, "imported");
    }

    #[test]
    fn a_kept_set_keeps_everything() {
        let mut d = Detections::new();
        run(&mut d, "A", ALL, &[(10.0, 10.0), (500.0, 500.0)]);
        let genes = Arc::new(crate::genes::Genes::new(
            vec![["1", "EPCAM", "Gene Expression"].map(str::to_owned)],
            d.items().iter().map(|d| d.id).collect(),
            vec!["a".into(), "b".into()],
            |_| [(0, 3)],
        ));
        d.runs[0]["genes"] = genes.fingerprint().into();
        assert!(d.set_genes(genes));

        let layer = keep(&d, "First pass", "me", "2026-01-01T00:00:00Z");
        let bytes = layer.encode();
        let back = PredictionLayer::decode(&bytes).unwrap();
        assert_eq!(back, layer);
        let PredictionData::Cells(KeptCells(cells)) = &back.data else {
            panic!("not cells")
        };
        assert_eq!(cells.items(), d.items());
        assert_eq!(cells.value(1, 0), 1.5);
        assert_eq!(cells.genes().unwrap().features().len(), 1);
        assert_eq!(name_of(cells), "First pass");

        let summary = PredictionLayer::decode_summary(&bytes).unwrap();
        assert_eq!(summary, layer.summary());
        assert_eq!((&*summary.kind, summary.count), ("cells", 2));
        assert_eq!(
            (&*summary.id, &*summary.provenance.method),
            ("first-pass", "A")
        );
        for cut in [bytes.len() - 1, bytes.len() / 2, 40] {
            assert!(PredictionLayer::decode(&bytes[..cut]).is_err());
        }

        let v = layer.to_json();
        let again = PredictionLayer::from_json(&v, None).unwrap();
        assert_eq!(again.summary().count, 2);
        assert!(layer.to_csv().lines().count() == 3);
        let bad = serde_json::json!({ "name": "x", "kind": "cells" });
        assert!(PredictionLayer::from_json(&bad, None).is_err());
    }

    #[test]
    fn cells_pair_with_the_nearest_and_only_once() {
        // The second of `a` is nearer to the only cell in reach of both.
        let a = at(&[(100.0, 100.0), (106.0, 100.0), (500.0, 500.0)]);
        let b = at(&[(108.0, 100.0), (900.0, 900.0)]);
        let c = compare(&a, &b, 12.0, |_| true);
        assert_eq!(c.both, [(1, 0)]);
        assert_eq!(
            (c.only_a.as_slice(), c.only_b.as_slice()),
            (&[0, 2][..], &[1][..])
        );
        assert_eq!(c.agreement(), Some(0.4));
        assert_eq!(compare(&a, &b, 1.0, |_| true).both, []);
        assert_eq!(
            compare(&at(&[]), &at(&[]), 12.0, |_| true).agreement(),
            None
        );
    }

    #[test]
    fn pairs_are_found_across_the_edges_of_the_squares() {
        // Either side of a corner where four search squares meet.
        let (a, b) = (at(&[(119.0, 119.0)]), at(&[(121.0, 121.0)]));
        assert_eq!(compare(&a, &b, 12.0, |_| true).both, [(0, 0)]);
        assert_eq!(compare(&b, &a, 12.0, |_| true).both, [(0, 0)]);
    }

    #[test]
    fn cells_outside_the_area_are_not_counted_as_missed() {
        let a = at(&[(10.0, 10.0), (500.0, 10.0)]);
        let b = at(&[(11.0, 10.0)]);
        let c = compare(&a, &b, 12.0, |c| c[0] < 100.0);
        assert_eq!((c.both.len(), c.only_a.len()), (1, 0));
    }

    #[test]
    fn classes_are_compared_only_where_both_gave_one() {
        let a = set(&[
            (0.0, 0.0, Some("Tumor")),
            (50.0, 0.0, Some("Tumor")),
            (100.0, 0.0, Some("Immune cells")),
            (150.0, 0.0, None),
        ]);
        let b = set(&[
            (0.0, 0.0, Some("Tumor")),
            (50.0, 0.0, Some("Immune cells")),
            (100.0, 0.0, Some("Immune cells")),
            (150.0, 0.0, Some("Tumor")),
        ]);
        let c = compare(&a, &b, 12.0, |_| true);
        assert_eq!(c.both.len(), 4);
        let classes = c.classes(&a, &b);
        assert_eq!(classes.counts.values().sum::<usize>(), 3);
        assert_eq!(classes.counts[&("Tumor", "Immune cells")], 1);
        // Same in 2 of 3; by chance 4 in 9: (2/3 - 4/9) / (1 - 4/9).
        assert!((classes.kappa.unwrap() - 0.4).abs() < 1e-9);
    }

    /// `cargo test --release -p patina-core --lib cell_sets -- --ignored --nocapture`
    #[test]
    #[ignore = "a measurement, not a check"]
    fn a_million_cells() {
        let grid = |shift: f32| -> Detections {
            let cell = |i: usize| ((i % 1000) as f32 * 30.0 + shift, (i / 1000) as f32 * 30.0);
            at(&(0..1_000_000).map(cell).collect::<Vec<_>>())
        };
        let (a, b) = (grid(10.0), grid(13.0));
        let start = std::time::Instant::now();
        let c = compare(&a, &b, 12.0, |_| true);
        println!("{} pairs in {:?}", c.both.len(), start.elapsed());
        assert_eq!(c.both.len(), 1_000_000);
    }
}
