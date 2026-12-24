//! Reader-study results: agreement between readers, with the AI and with
//! the reference, per question and arm; per-case disagreement for
//! adjudication; and the exports (reads CSV, shapes GeoJSON, iMRMC).
//!
//! Only submitted reads of non-training cases count. The numbers come from
//! `patina-stats`; the shape metrics (Dice, IoU, Hausdorff, object F1,
//! aggregated Jaccard) are computed here with `geo`.

use std::collections::{BTreeMap, BTreeSet};

use geo::{Area, BooleanOps, BoundingRect, HausdorffDistance, MultiPolygon};
use patina_stats as st;
use serde_json::{Map, Value, json};

use crate::geojson::shape_from_geometry;
use crate::study::{Case, Mode, QuestionKind, REFERENCE, Read, ReadStatus, Study, is_ai};

// ---- answers as data ----

fn features(v: &Value) -> &[Value] {
    v["features"].as_array().map_or(&[], Vec::as_slice)
}

/// The union of the areas in a FeatureCollection.
pub fn area_of(v: &Value) -> MultiPolygon<f64> {
    let mut out = MultiPolygon::new(vec![]);
    for f in features(v) {
        if let Some(mp) = shape_from_geometry(&f["geometry"])
            .ok()
            .and_then(|s| s.to_multi_polygon())
        {
            out = if out.0.is_empty() { mp } else { out.union(&mp) };
        }
    }
    out
}

/// The points in a FeatureCollection.
pub fn points_of(v: &Value) -> Vec<(f64, f64)> {
    features(v)
        .iter()
        .filter_map(|f| shape_from_geometry(&f["geometry"]).ok())
        .flat_map(|s| match s {
            crate::Shape::Points(p) => p.into_iter().map(|q| (q[0], q[1])).collect(),
            other => {
                let c = other.centre();
                vec![(c[0], c[1])]
            }
        })
        .collect()
}

/// One cell of a cells answer.
#[derive(Debug, Clone)]
pub struct CellAnswer {
    pub id: String,
    pub shape: MultiPolygon<f64>,
    pub area: f64,
    pub bbox: [f64; 4],
    /// Marker → positive.
    pub calls: BTreeMap<String, bool>,
}

/// The cells in a FeatureCollection: polygon features, with `calls` (an
/// object of marker → true/false) in their properties.
pub fn cells_of(v: &Value) -> Vec<CellAnswer> {
    features(v)
        .iter()
        .filter_map(|f| {
            let mp = shape_from_geometry(&f["geometry"])
                .ok()?
                .to_multi_polygon()?;
            let r = mp.bounding_rect()?;
            let calls = f["properties"]["calls"]
                .as_object()
                .map(|m| {
                    m.iter()
                        .filter_map(|(k, v)| Some((k.clone(), v.as_bool()?)))
                        .collect()
                })
                .unwrap_or_default();
            Some(CellAnswer {
                id: f["id"].as_str().map(str::to_owned).unwrap_or_default(),
                area: mp.unsigned_area(),
                bbox: [r.min().x, r.min().y, r.max().x, r.max().y],
                shape: mp,
                calls,
            })
        })
        .collect()
}

fn inter_area(a: &MultiPolygon<f64>, b: &MultiPolygon<f64>) -> f64 {
    a.intersection(b).unsigned_area()
}

/// Dice, IoU and the Hausdorff distance between two areas. `None` when
/// both are empty; Hausdorff is `None` when either is.
pub fn overlap(a: &MultiPolygon<f64>, b: &MultiPolygon<f64>) -> Option<(f64, f64, Option<f64>)> {
    let (aa, ab) = (a.unsigned_area(), b.unsigned_area());
    if aa + ab <= 0.0 {
        return None;
    }
    let i = inter_area(a, b);
    let dice = 2.0 * i / (aa + ab);
    let iou = i / (aa + ab - i);
    let h = (!a.0.is_empty() && !b.0.is_empty()).then(|| a.hausdorff_distance(b));
    Some((dice, iou, h))
}

fn boxes_meet(a: &[f64; 4], b: &[f64; 4]) -> bool {
    a[0] <= b[2] && b[0] <= a[2] && a[1] <= b[3] && b[1] <= a[3]
}

/// IoU of every overlapping pair of cells, `(i, j, intersection, iou)`.
fn cell_pairs(a: &[CellAnswer], b: &[CellAnswer]) -> Vec<(usize, usize, f64, f64)> {
    let mut order: Vec<usize> = (0..b.len()).collect();
    order.sort_by(|x, y| b[*x].bbox[0].total_cmp(&b[*y].bbox[0]));
    let mut out = Vec::new();
    for (i, ca) in a.iter().enumerate() {
        // b sorted by left edge: stop once a cell starts right of ca.
        for &j in &order {
            let cb = &b[j];
            if cb.bbox[0] > ca.bbox[2] {
                break;
            }
            if !boxes_meet(&ca.bbox, &cb.bbox) {
                continue;
            }
            let inter = inter_area(&ca.shape, &cb.shape);
            if inter > 0.0 {
                out.push((i, j, inter, inter / (ca.area + cb.area - inter)));
            }
        }
    }
    out
}

/// Match cells one to one, best IoU first, keeping pairs with IoU at least
/// `threshold`. Above 0.5 a match is unique anyway.
pub fn match_cells(a: &[CellAnswer], b: &[CellAnswer], threshold: f64) -> Vec<(usize, usize, f64)> {
    let mut pairs = cell_pairs(a, b);
    pairs.retain(|p| p.3 >= threshold);
    pairs.sort_by(|x, y| y.3.total_cmp(&x.3));
    let (mut ua, mut ub) = (vec![false; a.len()], vec![false; b.len()]);
    let mut out = Vec::new();
    for (i, j, _, iou) in pairs {
        if !ua[i] && !ub[j] {
            ua[i] = true;
            ub[j] = true;
            out.push((i, j, iou));
        }
    }
    out
}

/// Aggregated Jaccard index (Kumar et al. 2017) with `gt` as the truth:
/// each true cell joins the predicted cell it overlaps most, and predicted
/// cells left over add to the union.
pub fn aji(gt: &[CellAnswer], pred: &[CellAnswer]) -> Option<f64> {
    if gt.is_empty() && pred.is_empty() {
        return None;
    }
    let pairs = cell_pairs(gt, pred);
    let mut best: Vec<Option<(usize, f64, f64)>> = vec![None; gt.len()];
    for (i, j, inter, iou) in pairs {
        if best[i].is_none_or(|b| iou > b.2) {
            best[i] = Some((j, inter, iou));
        }
    }
    let (mut c, mut u) = (0.0, 0.0);
    let mut used = vec![false; pred.len()];
    for (i, g) in gt.iter().enumerate() {
        match best[i] {
            Some((j, inter, _)) => {
                c += inter;
                u += g.area + pred[j].area - inter;
                used[j] = true;
            }
            None => u += g.area,
        }
    }
    u += pred
        .iter()
        .zip(&used)
        .filter(|(_, u)| !**u)
        .map(|(p, _)| p.area)
        .sum::<f64>();
    (u > 0.0).then_some(c / u)
}

/// Percentage of cells called positive for a marker.
pub fn percent_positive(cells: &[CellAnswer], marker: &str) -> Option<f64> {
    let calls: Vec<bool> = cells
        .iter()
        .filter_map(|c| c.calls.get(marker).copied())
        .collect();
    (!calls.is_empty())
        .then(|| 100.0 * calls.iter().filter(|c| **c).count() as f64 / calls.len() as f64)
}

/// Fill in what follows from other answers: a percentage question tied
/// to a marker takes the share of the reader's cells called positive, when
/// the reader has not typed one.
pub fn derive_answers(form: &[crate::study::Question], answers: &mut Map<String, Value>) {
    let cells: Option<Vec<CellAnswer>> = form
        .iter()
        .find(|q| matches!(q.kind, QuestionKind::Cells { .. }))
        .and_then(|q| answers.get(&q.id))
        .filter(|v| !v.is_null())
        .map(cells_of);
    let Some(cells) = cells else { return };
    for q in form {
        if let QuestionKind::Percentage { marker: Some(m) } = &q.kind
            && answers.get(&q.id).is_none_or(Value::is_null)
            && let Some(p) = percent_positive(&cells, m)
        {
            answers.insert(q.id.clone(), json!((p * 100.0).round() / 100.0));
        }
    }
}

/// A cells answer from detections: the cells whose centre is inside
/// `region` (all when `None`), each with its positivity calls from the
/// detections' gating under `properties.calls`. The gating itself rides
/// along as a `gating` member, so a reader's draft can be reopened with
/// its thresholds.
pub fn cells_answer(dets: &crate::Detections, region: Option<[f64; 4]>) -> Result<Value, String> {
    let gating = dets.gating.clone().unwrap_or_default();
    let calls = if gating.markers.is_empty() {
        None
    } else {
        Some(crate::multiplex::Calls::from_gating(dets, &gating)?)
    };
    let mut feats = Vec::new();
    let fc = dets.to_geojson(&[]);
    for (i, f) in features(&fc).iter().enumerate() {
        let c = dets.centroid(i);
        if let Some([x, y, w, h]) = region {
            let (cx, cy) = (f64::from(c[0]), f64::from(c[1]));
            if cx < x || cy < y || cx >= x + w || cy >= y + h {
                continue;
            }
        }
        let mut f = f.clone();
        if let Some(calls) = &calls
            && let Some(id) = f["id"].as_str()
            && let Some((row, _)) = calls.cells.get(id)
        {
            let m: Map<String, Value> = calls
                .markers
                .iter()
                .zip(row)
                .filter_map(|(k, v)| Some((k.clone(), json!((*v)?))))
                .collect();
            f["properties"]["calls"] = Value::Object(m);
        }
        if let Some(p) = f["properties"].as_object_mut() {
            p.remove("measurements");
        }
        feats.push(f);
    }
    let mut out = json!({"type": "FeatureCollection", "features": feats});
    if !gating.markers.is_empty() {
        out["gating"] = gating.to_json();
    }
    Ok(out)
}

/// An AI read of a case from stored detections (with their gating): the
/// cells inside the case region, each with the gating's calls, for the
/// form's cells question, and the derived percentages. This is how AI arms
/// use detector output until models run in the study itself.
pub fn ai_read_from_detections(
    study: &Study,
    case: &Case,
    dets: &crate::Detections,
    model: &crate::study::AiModel,
) -> Result<Read, String> {
    let cells = cells_answer(dets, case.region)?;
    let mut answers = Map::new();
    if let Some(q) = study
        .form
        .iter()
        .find(|q| matches!(q.kind, QuestionKind::Cells { .. }))
    {
        answers.insert(q.id.clone(), cells);
    }
    derive_answers(&study.form, &mut answers);
    Ok(Read {
        reader: model.reader(),
        arm: study
            .arms
            .iter()
            .find(|a| a.mode == Mode::AiReader)
            .map_or_else(|| "ai".to_owned(), |a| a.id.clone()),
        case: case.id.clone(),
        answers,
        status: ReadStatus::Submitted,
        started: crate::time::now_rfc3339().unwrap_or_default(),
        submitted: crate::time::now_rfc3339(),
        model_version: Some(model.version.clone()),
        ..Default::default()
    })
}

// ---- reads by reader and case ----

/// Submitted reads, indexed for lookups.
struct Index<'a> {
    study: &'a Study,
    /// (arm, reader, case) → read.
    reads: BTreeMap<(&'a str, &'a str, &'a str), &'a Read>,
    reference: BTreeMap<&'a str, &'a Read>,
    /// case → (normal AI read, seeded AI read).
    ai: BTreeMap<&'a str, (Option<&'a Read>, Option<&'a Read>)>,
}

impl<'a> Index<'a> {
    fn new(study: &'a Study, reads: &'a [Read]) -> Self {
        let mut ix = Index {
            study,
            reads: BTreeMap::new(),
            reference: BTreeMap::new(),
            ai: BTreeMap::new(),
        };
        for r in reads.iter().filter(|r| r.status == ReadStatus::Submitted) {
            if r.reader == REFERENCE {
                ix.reference.insert(&r.case, r);
            } else if is_ai(&r.reader) {
                let e = ix.ai.entry(&r.case).or_default();
                if r.seeded {
                    e.1 = Some(r);
                } else {
                    e.0 = Some(r);
                }
                if !r.seeded {
                    ix.reads.insert((&r.arm, &r.reader, &r.case), r);
                }
            } else {
                ix.reads.insert((&r.arm, &r.reader, &r.case), r);
            }
        }
        ix
    }

    /// Cases in the analysis.
    fn cases(&self) -> Vec<&'a Case> {
        self.study.cases.iter().filter(|c| !c.training).collect()
    }

    /// Readers with reads in an arm, people first.
    fn readers(&self, arm: &str) -> Vec<&'a str> {
        let mut r: Vec<&str> = self
            .reads
            .keys()
            .filter(|k| k.0 == arm)
            .map(|k| k.1)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        r.sort_by_key(|x| (is_ai(x), self.study.readers.iter().position(|y| y == x)));
        r
    }

    fn answer(&self, arm: &str, reader: &str, case: &str, q: &str) -> Option<&'a Value> {
        self.reads.get(&(arm, reader, case))?.answer(q)
    }

    /// The AI answer shown on a case: the seeded read where the case is
    /// seeded, else the normal one.
    fn ai_answer(&self, case: &Case, q: &str) -> Option<&'a Value> {
        let (normal, seeded) = self.ai.get(case.id.as_str())?;
        let r = if case.seeded_ai_error {
            seeded.or(*normal)
        } else {
            *normal
        };
        r?.answer(q)
    }
}

// ---- per question kind ----

/// How a question's answers compare.
enum Kind<'q> {
    /// Labels as indices, `k` of them, with weights.
    Labels(&'q [String], st::Weights),
    Number,
    Points(f64),
    Region,
    Cells(&'q [String]),
}

fn kind_of(k: &QuestionKind) -> Kind<'_> {
    match k {
        QuestionKind::Category { options } => Kind::Labels(options, st::Weights::None),
        QuestionKind::Ordinal { levels } => Kind::Labels(levels, st::Weights::Quadratic),
        QuestionKind::Percentage { .. } | QuestionKind::Count => Kind::Number,
        QuestionKind::Points { radius } => Kind::Points(*radius),
        QuestionKind::Region { .. } => Kind::Region,
        QuestionKind::Cells { markers } => Kind::Cells(markers),
    }
}

fn label_index(labels: &[String], v: &Value) -> Option<usize> {
    labels.iter().position(|l| Some(l.as_str()) == v.as_str())
}

fn num(v: Option<f64>) -> Value {
    match v {
        Some(x) if x.is_finite() => json!((x * 1e6).round() / 1e6),
        _ => Value::Null,
    }
}

/// Agreement between two sets of answers over the same cases (`None`
/// where one side has no answer).
fn pair_stats(kind: &Kind, pairs: &[(&Value, &Value)], cell_iou: f64) -> Value {
    match kind {
        Kind::Labels(labels, w) => {
            let p: Vec<(usize, usize)> = pairs
                .iter()
                .filter_map(|(a, b)| Some((label_index(labels, a)?, label_index(labels, b)?)))
                .collect();
            let mut out = json!({
                "n": p.len(),
                "agreement": num(st::percent_agreement(&p)),
                "kappa": num(st::weighted_kappa(&p, labels.len(), st::Weights::None)),
            });
            if *w != st::Weights::None {
                out["weighted_kappa"] = num(st::weighted_kappa(&p, labels.len(), *w));
                out["weights"] = json!("quadratic");
            }
            out
        }
        Kind::Number => {
            let p: Vec<(f64, f64)> = pairs
                .iter()
                .filter_map(|(a, b)| Some((a.as_f64()?, b.as_f64()?)))
                .collect();
            let table: Vec<Vec<f64>> = p.iter().map(|(a, b)| vec![*a, *b]).collect();
            let ba = st::bland_altman(&p);
            json!({
                "n": p.len(),
                "icc2_1": num(st::icc(&table).map(|i| i.icc2_1)),
                "bias": num(ba.map(|b| b.bias)),
                "loa_lower": num(ba.map(|b| b.lower)),
                "loa_upper": num(ba.map(|b| b.upper)),
                "rmsd": num(ba.map(|b| b.rmsd)),
            })
        }
        Kind::Points(radius) => {
            let (mut tp, mut fa, mut fb) = (0, 0, 0);
            for (a, b) in pairs {
                let (m, oa, ob) = st::match_points(&points_of(a), &points_of(b), *radius);
                tp += m.len();
                fa += oa;
                fb += ob;
            }
            json!({
                "n": pairs.len(), "matched": tp, "only_first": fa, "only_second": fb,
                "f1": num(st::f1(tp, fa, fb)),
                "radius": radius,
            })
        }
        Kind::Region => {
            let o: Vec<(f64, f64, Option<f64>)> = pairs
                .iter()
                .filter_map(|(a, b)| overlap(&area_of(a), &area_of(b)))
                .collect();
            json!({
                "n": o.len(),
                "dice": num(st::mean(o.iter().map(|x| Some(x.0)))),
                "iou": num(st::mean(o.iter().map(|x| Some(x.1)))),
                "hausdorff": num(st::mean(o.iter().map(|x| x.2))),
            })
        }
        Kind::Cells(markers) => {
            let (mut tp, mut fa, mut fb) = (0, 0, 0);
            let mut ajis = Vec::new();
            let mut calls: BTreeMap<&str, Vec<(bool, bool)>> = BTreeMap::new();
            let mut pct: BTreeMap<&str, Vec<(f64, f64)>> = BTreeMap::new();
            for (a, b) in pairs {
                let (ca, cb) = (cells_of(a), cells_of(b));
                let m = match_cells(&ca, &cb, cell_iou);
                tp += m.len();
                fa += ca.len() - m.len();
                fb += cb.len() - m.len();
                ajis.push(aji(&ca, &cb));
                for mk in markers.iter() {
                    let e = calls.entry(mk).or_default();
                    for (i, j, _) in &m {
                        if let (Some(x), Some(y)) = (ca[*i].calls.get(mk), cb[*j].calls.get(mk)) {
                            e.push((*x, *y));
                        }
                    }
                    if let (Some(x), Some(y)) =
                        (percent_positive(&ca, mk), percent_positive(&cb, mk))
                    {
                        pct.entry(mk).or_default().push((x, y));
                    }
                }
            }
            let markers: Vec<Value> = markers
                .iter()
                .map(|mk| {
                    let p = calls.get(mk.as_str()).map_or(&[][..], Vec::as_slice);
                    let pp = pct.get(mk.as_str()).map_or(&[][..], Vec::as_slice);
                    let table: Vec<Vec<f64>> = pp.iter().map(|(a, b)| vec![*a, *b]).collect();
                    json!({
                        "marker": mk,
                        "matched_cells": p.len(),
                        "agreement": num(st::percent_agreement(p)),
                        "kappa": num(st::cohen_kappa(p)),
                        "percent_positive_icc2_1": num(st::icc(&table).map(|i| i.icc2_1)),
                        "percent_positive_bias": num(st::bland_altman(pp).map(|b| b.bias)),
                    })
                })
                .collect();
            json!({
                "n": pairs.len(),
                "matched": tp, "only_first": fa, "only_second": fb,
                "f1": num(st::f1(tp, fa, fb)),
                "aji": num(st::mean(ajis)),
                "iou_threshold": cell_iou,
                "markers": markers,
            })
        }
    }
}

/// Agreement across all readers of an arm at once.
fn overall_stats(kind: &Kind, table: &[Vec<Option<&Value>>]) -> Value {
    match kind {
        Kind::Labels(labels, w) => {
            let k = labels.len();
            let rows: Vec<Vec<Option<usize>>> = table
                .iter()
                .map(|r| {
                    r.iter()
                        .map(|v| v.and_then(|v| label_index(labels, v)))
                        .collect()
                })
                .collect();
            let complete: Vec<Vec<usize>> = rows
                .iter()
                .filter(|r| r.iter().all(Option::is_some))
                .map(|r| {
                    let mut c = vec![0; k];
                    for x in r.iter().flatten() {
                        c[*x] += 1;
                    }
                    c
                })
                .collect();
            let units: Vec<Vec<Option<f64>>> = rows
                .iter()
                .map(|r| r.iter().map(|x| x.map(|i| i as f64)).collect())
                .collect();
            let level = if *w == st::Weights::None {
                st::Level::Nominal
            } else {
                st::Level::Interval
            };
            json!({
                "cases_complete": complete.len(),
                "fleiss_kappa": num(st::fleiss_kappa(&complete)),
                "krippendorff_alpha": num(st::krippendorff_alpha(&units, level)),
                "alpha_level": if level == st::Level::Nominal { "nominal" } else { "interval" },
            })
        }
        Kind::Number => {
            let rows: Vec<Vec<Option<f64>>> = table
                .iter()
                .map(|r| r.iter().map(|v| v.and_then(Value::as_f64)).collect())
                .collect();
            let complete: Vec<Vec<f64>> = rows
                .iter()
                .filter(|r| r.iter().all(Option::is_some))
                .map(|r| r.iter().flatten().copied().collect())
                .collect();
            let icc = st::icc(&complete);
            json!({
                "cases_complete": complete.len(),
                "icc2_1": num(icc.map(|i| i.icc2_1)),
                "icc3_1": num(icc.map(|i| i.icc3_1)),
                "icc2_k": num(icc.map(|i| i.icc2_k)),
                "krippendorff_alpha": num(st::krippendorff_alpha(&rows, st::Level::Interval)),
            })
        }
        Kind::Cells(markers) => {
            let per_marker: Vec<Value> = markers
                .iter()
                .map(|mk| {
                    let rows: Vec<Vec<Option<f64>>> = table
                        .iter()
                        .map(|r| {
                            r.iter()
                                .map(|v| v.and_then(|v| percent_positive(&cells_of(v), mk)))
                                .collect()
                        })
                        .collect();
                    let complete: Vec<Vec<f64>> = rows
                        .iter()
                        .filter(|r| r.iter().all(Option::is_some))
                        .map(|r| r.iter().flatten().copied().collect())
                        .collect();
                    json!({
                        "marker": mk,
                        "percent_positive_icc2_1": num(st::icc(&complete).map(|i| i.icc2_1)),
                        "cases_complete": complete.len(),
                    })
                })
                .collect();
            json!({ "markers": per_marker })
        }
        Kind::Points(_) | Kind::Region => Value::Null,
    }
}

/// How unlike each other a case's answers are, 0 (all the same) to 1.
fn case_disagreement(kind: &Kind, answers: &[&Value], cell_iou: f64, scale: f64) -> Option<f64> {
    if answers.len() < 2 {
        return None;
    }
    let mut pairs = Vec::new();
    for i in 0..answers.len() {
        for j in i + 1..answers.len() {
            pairs.push((answers[i], answers[j]));
        }
    }
    let d = |a: &Value, b: &Value| -> Option<f64> {
        match kind {
            Kind::Labels(labels, w) => {
                let (x, y) = (label_index(labels, a)?, label_index(labels, b)?);
                Some(match w {
                    st::Weights::None => f64::from(u8::from(x != y)),
                    _ => x.abs_diff(y) as f64 / (labels.len() - 1).max(1) as f64,
                })
            }
            Kind::Number => Some(((a.as_f64()? - b.as_f64()?).abs() / scale.max(1e-9)).min(1.0)),
            Kind::Points(r) => {
                let (m, oa, ob) = st::match_points(&points_of(a), &points_of(b), *r);
                Some(1.0 - st::f1(m.len(), oa, ob).unwrap_or(1.0))
            }
            Kind::Region => overlap(&area_of(a), &area_of(b)).map(|o| 1.0 - o.0),
            Kind::Cells(_) => {
                let (ca, cb) = (cells_of(a), cells_of(b));
                let m = match_cells(&ca, &cb, cell_iou).len();
                Some(1.0 - st::f1(m, ca.len() - m, cb.len() - m).unwrap_or(1.0))
            }
        }
    };
    st::mean(pairs.iter().map(|(a, b)| d(a, b)))
}

/// Edit effort in a pre-annotation arm: of the AI's shapes, how many the
/// reader kept (IoU at least 0.99, or the same point), changed (matched at
/// IoU 0.5, or a point within 2 pixels) or deleted, and how many they
/// added. Shapes are compared by geometry, since ids change on the way
/// through the viewer.
fn edit_effort(ai: &Value, reader: &Value) -> (usize, usize, usize, usize) {
    let (ca, cr) = (cells_of(ai), cells_of(reader));
    let (pa, pr) = (
        if ca.is_empty() {
            points_of(ai)
        } else {
            Vec::new()
        },
        if cr.is_empty() {
            points_of(reader)
        } else {
            Vec::new()
        },
    );
    let (matched, kept, n_ai, n_reader) = if !ca.is_empty() || !cr.is_empty() {
        let m = match_cells(&ca, &cr, 0.5);
        let kept = m.iter().filter(|x| x.2 >= 0.99).count();
        (m.len(), kept, ca.len(), cr.len())
    } else {
        let (m, _, _) = st::match_points(&pa, &pr, 2.0);
        let kept = m
            .iter()
            .filter(|(i, j)| {
                (pa[*i].0 - pr[*j].0).abs() < 1e-6 && (pa[*i].1 - pr[*j].1).abs() < 1e-6
            })
            .count();
        (m.len(), kept, pa.len(), pr.len())
    };
    (kept, matched - kept, n_ai - matched, n_reader - matched)
}

/// All the study's numbers. `reps` bootstrap resamples (0 to skip) and
/// the threshold of per-case disagreement above which a case is listed
/// for adjudication.
pub fn results(study: &Study, reads: &[Read], reps: usize, adjudicate_above: f64) -> Value {
    let ix = Index::new(study, reads);
    let cases = ix.cases();
    let cell_iou = study.design.cell_iou;
    let mut questions = Vec::new();
    let mut case_scores: BTreeMap<&str, Vec<(String, f64)>> = BTreeMap::new();

    for q in &study.form {
        let kind = kind_of(&q.kind);
        // A scale for numeric disagreement: the spread of all answers.
        let scale = match q.kind {
            QuestionKind::Percentage { .. } => 100.0,
            _ => {
                let v: Vec<f64> = reads
                    .iter()
                    .filter_map(|r| r.answer(&q.id).and_then(Value::as_f64))
                    .collect();
                let (lo, hi) = v
                    .iter()
                    .fold((f64::MAX, f64::MIN), |m, x| (m.0.min(*x), m.1.max(*x)));
                if v.is_empty() {
                    1.0
                } else {
                    (hi - lo).max(1.0)
                }
            }
        };
        let mut arms = Vec::new();
        for arm in &study.arms {
            let readers = ix.readers(&arm.id);
            if readers.is_empty() {
                continue;
            }
            let answers_of = |r: &str| -> Vec<Option<&Value>> {
                cases
                    .iter()
                    .map(|c| ix.answer(&arm.id, r, &c.id, &q.id))
                    .collect()
            };
            let cols: Vec<Vec<Option<&Value>>> = readers.iter().map(|r| answers_of(r)).collect();
            let mut pairwise = Vec::new();
            for i in 0..readers.len() {
                for j in i + 1..readers.len() {
                    let p = zip_owned(&cols[i], &cols[j]);
                    let refs: Vec<(&Value, &Value)> = p.iter().map(|(a, b)| (a, b)).collect();
                    let mut s = pair_stats(&kind, &refs, cell_iou);
                    s["a"] = json!(readers[i]);
                    s["b"] = json!(readers[j]);
                    pairwise.push(s);
                }
            }
            let reference: Vec<Option<&Value>> = cases
                .iter()
                .map(|c| {
                    ix.reference
                        .get(c.id.as_str())
                        .and_then(|r| r.answer(&q.id))
                })
                .collect();
            let ai: Vec<Option<&Value>> = cases.iter().map(|c| ix.ai_answer(c, &q.id)).collect();
            let mut vs_ref = Vec::new();
            let mut vs_ai = Vec::new();
            for (ri, r) in readers.iter().enumerate() {
                let p = zip_owned(&cols[ri], &reference);
                if !p.is_empty() {
                    let refs: Vec<(&Value, &Value)> = p.iter().map(|(a, b)| (a, b)).collect();
                    let mut s = pair_stats(&kind, &refs, cell_iou);
                    s["reader"] = json!(r);
                    vs_ref.push(s);
                }
                if !is_ai(r) {
                    let p = zip_owned(&cols[ri], &ai);
                    if !p.is_empty() {
                        let refs: Vec<(&Value, &Value)> = p.iter().map(|(a, b)| (a, b)).collect();
                        let mut s = pair_stats(&kind, &refs, cell_iou);
                        s["reader"] = json!(r);
                        vs_ai.push(s);
                    }
                }
            }
            let table: Vec<Vec<Option<&Value>>> = (0..cases.len())
                .map(|ci| cols.iter().map(|c| c[ci]).collect())
                .collect();
            let human_table: Vec<Vec<Option<&Value>>> = (0..cases.len())
                .map(|ci| {
                    readers
                        .iter()
                        .zip(&cols)
                        .filter(|(r, _)| !is_ai(r))
                        .map(|(_, c)| c[ci])
                        .collect()
                })
                .collect();
            let mut block = json!({
                "arm": arm.id,
                "mode": arm.mode,
                "readers": readers,
                "pairwise": pairwise,
                "overall": overall_stats(&kind, &table),
                "vs_reference": vs_ref,
                "vs_ai": vs_ai,
            });
            if arm.mode.human() {
                for (ci, c) in cases.iter().enumerate() {
                    let given: Vec<&Value> = human_table[ci].iter().flatten().copied().collect();
                    if let Some(d) = case_disagreement(&kind, &given, cell_iou, scale) {
                        case_scores
                            .entry(c.id.as_str())
                            .or_default()
                            .push((format!("{}/{}", q.id, arm.id), d));
                    }
                }
            }
            if arm.mode == Mode::SecondRead {
                block["revisions"] = second_read_changes(&ix, &cases, &arm.id, &q.id, &kind);
            }
            if arm.mode == Mode::PreAnnotation && q.kind.is_shape() {
                let (mut k, mut ch, mut d, mut a) = (0, 0, 0, 0);
                for r in readers.iter().filter(|r| !is_ai(r)) {
                    for c in &cases {
                        if let (Some(aiv), Some(rv)) =
                            (ix.ai_answer(c, &q.id), ix.answer(&arm.id, r, &c.id, &q.id))
                        {
                            let e = edit_effort(aiv, rv);
                            k += e.0;
                            ch += e.1;
                            d += e.2;
                            a += e.3;
                        }
                    }
                }
                let total = (k + ch + d).max(1) as f64;
                block["edit_effort"] = json!({
                    "ai_shapes": k + ch + d, "kept": k, "changed": ch, "deleted": d, "added": a,
                    "kept_share": num(Some(k as f64 / total)),
                });
            }
            if matches!(kind, Kind::Labels(..)) && arm.mode.human() && arm.mode != Mode::Unaided {
                block["seeded_errors"] = seeded_follow(&ix, &cases, &arm.id, &q.id);
            }
            arms.push(block);
        }
        let mut qv = json!({
            "id": q.id, "label": q.label, "type": q.kind.name(), "arms": arms,
        });
        if let Kind::Labels(labels, w) = &kind {
            qv["assisted_vs_unaided"] =
                assisted_vs_unaided(study, &ix, &cases, &q.id, labels, *w, reps);
        }
        questions.push(qv);
    }

    let mut by_case: Vec<Value> = case_scores
        .iter()
        .map(|(c, v)| {
            let mean = st::mean(v.iter().map(|x| Some(x.1))).unwrap_or(0.0);
            json!({
                "case": c,
                "disagreement": num(Some(mean)),
                "by_question": v.iter().map(|(k, d)| (k.clone(), num(Some(*d)))).collect::<Map<String, Value>>(),
            })
        })
        .collect();
    by_case.sort_by(|a, b| {
        b["disagreement"]
            .as_f64()
            .unwrap_or(0.0)
            .total_cmp(&a["disagreement"].as_f64().unwrap_or(0.0))
    });
    let adjudicate: Vec<Value> = by_case
        .iter()
        .filter(|c| c["disagreement"].as_f64().unwrap_or(0.0) > adjudicate_above)
        .map(|c| c["case"].clone())
        .collect();
    json!({
        "study": study.id,
        "status": study.status,
        "cases": cases.len(),
        "submitted_reads": reads.iter().filter(|r| r.status == ReadStatus::Submitted && !is_ai(&r.reader) && r.reader != REFERENCE).count(),
        "questions": questions,
        "case_disagreement": by_case,
        "adjudicate": adjudicate,
        "adjudicate_above": adjudicate_above,
    })
}

/// In a second-read arm: how often readers changed an answer after the AI
/// was revealed, and whether toward the reference.
fn second_read_changes(ix: &Index, cases: &[&Case], arm: &str, q: &str, kind: &Kind) -> Value {
    let (mut n, mut changed, mut better, mut worse, mut toward_ai) = (0, 0, 0, 0, 0);
    for ((a, _, case), r) in &ix.reads {
        if *a != arm || !cases.iter().any(|c| c.id == *case) {
            continue;
        }
        let (Some(first), Some(last)) =
            (r.first_answers.as_ref().and_then(|f| f.get(q)), r.answer(q))
        else {
            continue;
        };
        n += 1;
        if first == last {
            continue;
        }
        changed += 1;
        let c = cases.iter().find(|c| c.id == *case).expect("case");
        if ix.ai_answer(c, q) == Some(last) {
            toward_ai += 1;
        }
        if let (Kind::Labels(..) | Kind::Number, Some(truth)) =
            (kind, ix.reference.get(*case).and_then(|r| r.answer(q)))
        {
            let dist = |v: &Value| match kind {
                Kind::Labels(l, _) => label_index(l, v)
                    .zip(label_index(l, truth))
                    .map(|(x, y)| x.abs_diff(y) as f64),
                _ => v.as_f64().zip(truth.as_f64()).map(|(x, y)| (x - y).abs()),
            };
            match (dist(first), dist(last)) {
                (Some(x), Some(y)) if y < x => better += 1,
                (Some(x), Some(y)) if y > x => worse += 1,
                _ => {}
            }
        }
    }
    json!({
        "reads": n, "changed": changed, "changed_to_ai_answer": toward_ai,
        "closer_to_reference": better, "further_from_reference": worse,
    })
}

/// On cases with a seeded (wrong) AI read: how often readers in an assisted
/// arm gave the AI's answer, against how often on other cases.
fn seeded_follow(ix: &Index, cases: &[&Case], arm: &str, q: &str) -> Value {
    let count = |seeded: bool| {
        let (mut n, mut same) = (0, 0);
        for c in cases.iter().filter(|c| c.seeded_ai_error == seeded) {
            let Some(ai) = ix.ai_answer(c, q) else {
                continue;
            };
            for ((a, r, case), read) in &ix.reads {
                if *a == arm
                    && *case == c.id
                    && !is_ai(r)
                    && let Some(v) = read.answer(q)
                {
                    n += 1;
                    same += usize::from(v == ai);
                }
            }
        }
        json!({"reads": n, "agreed_with_ai": same, "share": num((n > 0).then_some(same as f64 / n as f64))})
    };
    json!({ "seeded_cases": count(true), "other_cases": count(false) })
}

/// AI-assisted against unaided: each assisted arm's mean (over readers)
/// weighted kappa against the reference minus the unaided arm's, with a
/// bootstrap interval over cases, tested against the study's margin.
fn assisted_vs_unaided(
    study: &Study,
    ix: &Index,
    cases: &[&Case],
    q: &str,
    labels: &[String],
    w: st::Weights,
    reps: usize,
) -> Value {
    let Some(base) = study.arms.iter().find(|a| a.mode == Mode::Unaided) else {
        return Value::Null;
    };
    let truth: Vec<Option<usize>> = cases
        .iter()
        .map(|c| {
            ix.reference
                .get(c.id.as_str())
                .and_then(|r| r.answer(q))
                .and_then(|v| label_index(labels, v))
        })
        .collect();
    if truth.iter().all(Option::is_none) {
        return Value::Null;
    }
    let w = if w == st::Weights::None {
        st::Weights::None
    } else {
        w
    };
    let calls = |arm: &str| -> Vec<Vec<Option<usize>>> {
        ix.readers(arm)
            .into_iter()
            .filter(|r| !is_ai(r))
            .map(|r| {
                cases
                    .iter()
                    .map(|c| {
                        ix.answer(arm, r, &c.id, q)
                            .and_then(|v| label_index(labels, v))
                    })
                    .collect()
            })
            .collect()
    };
    let mean_kappa = |readers: &[Vec<Option<usize>>], idx: &[usize]| -> Option<f64> {
        st::mean(readers.iter().map(|rc| {
            let p: Vec<(usize, usize)> = idx
                .iter()
                .filter_map(|&i| Some((rc[i]?, truth[i]?)))
                .collect();
            st::weighted_kappa(&p, labels.len(), w)
        }))
    };
    let base_calls = calls(&base.id);
    let all: Vec<usize> = (0..cases.len()).collect();
    let mut out = Vec::new();
    for arm in study
        .arms
        .iter()
        .filter(|a| a.mode.human() && a.mode != Mode::Unaided)
    {
        let arm_calls = calls(&arm.id);
        if arm_calls.is_empty() || base_calls.is_empty() {
            continue;
        }
        let diff =
            |idx: &[usize]| Some(mean_kappa(&arm_calls, idx)? - mean_kappa(&base_calls, idx)?);
        let est = diff(&all);
        let ci = if reps > 0 {
            st::bootstrap_ci(
                cases.len(),
                reps,
                st::seed_of(&study.design.seed),
                0.95,
                diff,
            )
        } else {
            None
        };
        out.push(json!({
            "arm": arm.id,
            "mode": arm.mode,
            "against": base.id,
            "statistic": if w == st::Weights::None { "kappa" } else { "quadratic weighted kappa" },
            "assisted": num(mean_kappa(&arm_calls, &all)),
            "unaided": num(mean_kappa(&base_calls, &all)),
            "difference": num(est),
            "ci95": ci.map(|c| json!([num(Some(c.0)), num(Some(c.1))])),
            "margin": study.design.margin,
            "non_inferior": ci.map(|c| c.0 > -study.design.margin),
            "bootstrap_reps": reps,
        }));
    }
    json!(out)
}

fn zip_owned(a: &[Option<&Value>], b: &[Option<&Value>]) -> Vec<(Value, Value)> {
    a.iter()
        .zip(b)
        .filter_map(|(x, y)| Some(((*x)?.clone(), (*y)?.clone())))
        .collect()
}

// ---- exports ----

fn csv_field(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_owned()
    }
}

fn scalar(v: Option<&Value>, kind: &QuestionKind) -> String {
    match v {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        Some(v) if kind.is_shape() => match kind {
            QuestionKind::Region { .. } => format!("{:.1}", area_of(v).unsigned_area()),
            _ => features(v).len().to_string(),
        },
        Some(v) => v.to_string(),
    }
}

/// One row per read and question: the answer (for shapes, the area in
/// pixels or the number of points or cells), the answer before any AI
/// reveal, time spent and status. The format for R or Python.
pub fn reads_csv(study: &Study, reads: &[Read]) -> String {
    let mut out = String::from(
        "study,reader,reader_type,arm,mode,case,training,seeded_ai_error,question,question_type,answer,first_answer,seconds,status,submitted,revision,ai_events\n",
    );
    for r in reads {
        let arm = study.arm(&r.arm);
        let case = study.case(&r.case);
        let rtype = if r.reader == REFERENCE {
            "reference"
        } else if is_ai(&r.reader) {
            "ai"
        } else {
            "human"
        };
        for q in &study.form {
            let row = [
                study.id.clone(),
                r.reader.clone(),
                rtype.into(),
                r.arm.clone(),
                arm.map_or(String::new(), |a| a.mode.name().into()),
                r.case.clone(),
                case.is_some_and(|c| c.training).to_string(),
                case.is_some_and(|c| c.seeded_ai_error).to_string(),
                q.id.clone(),
                q.kind.name().into(),
                scalar(r.answer(&q.id), &q.kind),
                scalar(r.first_answers.as_ref().and_then(|f| f.get(&q.id)), &q.kind),
                format!("{:.1}", r.seconds),
                match r.status {
                    ReadStatus::Draft => "draft".into(),
                    ReadStatus::Submitted => "submitted".into(),
                },
                r.submitted.clone().unwrap_or_default(),
                r.revision.to_string(),
                r.events.len().to_string(),
            ];
            out.push_str(
                &row.iter()
                    .map(|s| csv_field(s))
                    .collect::<Vec<_>>()
                    .join(","),
            );
            out.push('\n');
        }
    }
    out
}

/// Every drawn answer as one FeatureCollection, each feature tagged with
/// its reader, arm, case and question.
pub fn shapes_geojson(study: &Study, reads: &[Read]) -> Value {
    let mut out = Vec::new();
    for r in reads {
        for q in study.form.iter().filter(|q| q.kind.is_shape()) {
            if let Some(v) = r.answer(&q.id) {
                for f in features(v) {
                    let mut f = f.clone();
                    let p = &mut f["properties"];
                    if !p.is_object() {
                        *p = json!({});
                    }
                    p["study"] = json!(study.id);
                    p["reader"] = json!(r.reader);
                    p["arm"] = json!(r.arm);
                    p["case"] = json!(r.case);
                    p["question"] = json!(q.id);
                    out.push(f);
                }
            }
        }
    }
    json!({"type": "FeatureCollection", "features": out})
}

/// How a reference answer becomes the binary truth iMRMC needs.
#[derive(Debug, Clone)]
pub struct Truth {
    /// For category and ordinal questions: answers counted as signal
    /// present.
    pub positive: Vec<String>,
    /// For numbers: at or above this is signal present.
    pub threshold: Option<f64>,
}

/// The input file for the FDA's iMRMC (Java program and R package): a
/// free-text header, `BEGIN DATA:`, then `readerID, caseID, modalityID,
/// score` rows, with one truth row per case (`-1, case, 0, 0|1`). Scores
/// are the reader's answer: the number, or the level's position for
/// ordinal questions (higher means more likely positive), or 1/0 for
/// categories. Modalities are arm ids; AI-reader arms and training cases
/// are left out.
pub fn imrmc(
    study: &Study,
    reads: &[Read],
    question: &str,
    truth: &Truth,
) -> Result<String, String> {
    let q = study
        .question(question)
        .ok_or_else(|| format!("no question {question:?}"))?;
    let score = |v: &Value| -> Option<f64> {
        match &q.kind {
            QuestionKind::Ordinal { levels } => label_index(levels, v).map(|i| i as f64),
            QuestionKind::Category { .. } => v
                .as_str()
                .map(|s| f64::from(u8::from(truth.positive.iter().any(|p| p == s)))),
            QuestionKind::Percentage { .. } | QuestionKind::Count => v.as_f64(),
            _ => None,
        }
    };
    if q.kind.is_shape() {
        return Err(
            "iMRMC needs a question with a score: category, ordinal, percentage or count".into(),
        );
    }
    let ix = Index::new(study, reads);
    let mut truths = BTreeMap::new();
    for c in ix.cases() {
        let Some(v) = ix
            .reference
            .get(c.id.as_str())
            .and_then(|r| r.answer(question))
        else {
            continue;
        };
        let t = match (&q.kind, v) {
            (QuestionKind::Category { .. } | QuestionKind::Ordinal { .. }, Value::String(s)) => {
                if truth.positive.is_empty() {
                    return Err("say which answers count as positive".into());
                }
                truth.positive.iter().any(|p| p == s)
            }
            (_, v) => {
                let th = truth
                    .threshold
                    .ok_or("say the threshold at which a number counts as positive")?;
                v.as_f64().is_some_and(|x| x >= th)
            }
        };
        truths.insert(c.id.clone(), t);
    }
    if truths.is_empty() {
        return Err("no case has a reference answer to this question yet".into());
    }
    if !truths.values().any(|t| *t) || truths.values().all(|t| *t) {
        return Err("iMRMC needs both positive and negative reference cases".into());
    }
    let mut out = format!(
        "Patina reader study export for iMRMC\nStudy: {} ({})\nQuestion: {} ({})\nTruth: reference answers; positive = {}\nModalities: {}\n\nBEGIN DATA:\n",
        study.title,
        study.id,
        q.label,
        q.id,
        if truth.positive.is_empty() {
            format!(">= {}", truth.threshold.unwrap_or_default())
        } else {
            truth.positive.join(" | ")
        },
        study
            .arms
            .iter()
            .filter(|a| a.mode.human())
            .map(|a| format!("{} = {}", a.id, a.name))
            .collect::<Vec<_>>()
            .join("; "),
    );
    for (c, t) in &truths {
        out.push_str(&format!("-1, {c}, 0, {}\n", u8::from(*t)));
    }
    for ((arm, reader, case), r) in &ix.reads {
        let human_arm = study.arm(arm).is_some_and(|a| a.mode.human());
        if !human_arm || is_ai(reader) || !truths.contains_key(*case) {
            continue;
        }
        if let Some(s) = r.answer(question).and_then(score) {
            out.push_str(&format!("{reader}, {case}, {arm}, {s}\n"));
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::study::{AiModel, Arm, Question};

    fn square(x: f64, y: f64, s: f64) -> Value {
        json!({"type": "Polygon", "coordinates": [[[x, y], [x + s, y], [x + s, y + s], [x, y + s], [x, y]]]})
    }

    fn cells(list: &[(f64, f64, bool)]) -> Value {
        json!({"type": "FeatureCollection", "features": list.iter().enumerate().map(|(i, (x, y, pos))| json!({
            "type": "Feature", "id": format!("c{i}"), "geometry": square(*x, *y, 10.0),
            "properties": {"calls": {"CD3": pos}}
        })).collect::<Vec<_>>()})
    }

    fn region(x: f64) -> Value {
        json!({"type": "FeatureCollection", "features": [{"type": "Feature", "geometry": square(x, 0.0, 100.0), "properties": {}}]})
    }

    fn study() -> Study {
        let mut s = Study {
            id: "s".into(),
            title: "T".into(),
            readers: vec!["ann".into(), "bob".into()],
            arms: vec![
                Arm {
                    id: "u".into(),
                    name: String::new(),
                    mode: Mode::Unaided,
                },
                Arm {
                    id: "sr".into(),
                    name: String::new(),
                    mode: Mode::SecondRead,
                },
            ],
            cases: (0..4)
                .map(|i| Case {
                    id: format!("C{i}"),
                    slide: format!("s{i}"),
                    region: None,
                    training: false,
                    seeded_ai_error: i == 3,
                })
                .collect(),
            form: vec![
                Question {
                    id: "pos".into(),
                    label: "Positive".into(),
                    kind: QuestionKind::Category {
                        options: vec!["no".into(), "yes".into()],
                    },
                    required: true,
                    help: String::new(),
                },
                Question {
                    id: "pct".into(),
                    label: "CD3 %".into(),
                    kind: QuestionKind::Percentage {
                        marker: Some("CD3".into()),
                    },
                    required: false,
                    help: String::new(),
                },
                Question {
                    id: "tumour".into(),
                    label: "Tumour".into(),
                    kind: QuestionKind::Region { class: None },
                    required: false,
                    help: String::new(),
                },
                Question {
                    id: "cells".into(),
                    label: "Cells".into(),
                    kind: QuestionKind::Cells {
                        markers: vec!["CD3".into()],
                    },
                    required: false,
                    help: String::new(),
                },
            ],
            ai: Some(AiModel {
                model: "m".into(),
                version: "1".into(),
            }),
            ..Default::default()
        };
        s.normalise();
        s
    }

    fn read(reader: &str, arm: &str, case: usize, pos: &str, pct: f64, rx: f64, c: Value) -> Read {
        let mut r = Read {
            reader: reader.into(),
            arm: arm.into(),
            case: format!("C{case}"),
            status: ReadStatus::Submitted,
            ..Default::default()
        };
        r.answers.insert("pos".into(), json!(pos));
        r.answers.insert("pct".into(), json!(pct));
        r.answers.insert("tumour".into(), region(rx));
        r.answers.insert("cells".into(), c);
        r
    }

    #[test]
    fn shape_metrics() {
        let a = area_of(&region(0.0));
        let b = area_of(&region(50.0));
        let (d, iou, h) = overlap(&a, &b).unwrap();
        assert!((d - 0.5).abs() < 1e-9 && (iou - 1.0 / 3.0).abs() < 1e-9);
        assert!((h.unwrap() - 50.0).abs() < 1e-9);
        let ca = cells_of(&cells(&[
            (0.0, 0.0, true),
            (20.0, 0.0, false),
            (40.0, 0.0, true),
        ]));
        let cb = cells_of(&cells(&[
            (1.0, 0.0, true),
            (20.0, 0.0, true),
            (100.0, 0.0, true),
        ]));
        let m = match_cells(&ca, &cb, 0.5);
        assert_eq!(m.len(), 2);
        let j = aji(&ca, &cb).unwrap();
        // c = 90 + 100, u = 110 + 100 + 100 (unmatched gt) + 100 (unused pred)
        assert!((j - 190.0 / 410.0).abs() < 1e-9, "{j}");
        assert_eq!(percent_positive(&ca, "CD3").map(|p| p.round()), Some(67.0));
    }

    #[test]
    fn edit_effort_compares_geometry() {
        let ai = cells(&[(0.0, 0.0, true), (20.0, 0.0, true), (40.0, 0.0, true)]);
        // Kept one, moved one a little, deleted one, added one.
        let reader = cells(&[(0.0, 0.0, true), (21.0, 0.0, true), (100.0, 0.0, true)]);
        assert_eq!(edit_effort(&ai, &reader), (1, 1, 1, 1));
        let mut d = crate::Detections::new();
        d.append(
            &[],
            vec![(
                crate::Detection {
                    cell: vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]],
                    nucleus: vec![[2.0, 2.0], [8.0, 2.0], [8.0, 8.0]],
                    ..Default::default()
                },
                vec![],
            )],
        );
        let a = cells_answer(&d, Some([0.0, 0.0, 100.0, 100.0])).unwrap();
        assert_eq!(features(&a).len(), 1);
        assert_eq!(
            features(&cells_answer(&d, Some([50.0, 50.0, 10.0, 10.0])).unwrap()).len(),
            0
        );
    }

    #[test]
    fn results_and_exports() {
        let s = study();
        let c1 = cells(&[(0.0, 0.0, true), (20.0, 0.0, false)]);
        let c2 = cells(&[(0.0, 0.0, true), (20.0, 0.0, true)]);
        let mut reads = vec![
            read("ann", "u", 0, "yes", 40.0, 0.0, c1.clone()),
            read("bob", "u", 0, "yes", 50.0, 10.0, c2.clone()),
            read("ann", "u", 1, "no", 5.0, 0.0, c1.clone()),
            read("bob", "u", 1, "yes", 10.0, 0.0, c1.clone()),
            read("ann", "u", 2, "no", 0.0, 0.0, c1.clone()),
            read("bob", "u", 2, "no", 2.0, 0.0, c1.clone()),
            read("ann", "sr", 0, "yes", 45.0, 0.0, c1.clone()),
            read("bob", "sr", 0, "yes", 45.0, 0.0, c1.clone()),
            read("ann", "sr", 1, "no", 5.0, 0.0, c1.clone()),
            read("bob", "sr", 1, "no", 5.0, 0.0, c1.clone()),
            read("ann", "sr", 2, "no", 1.0, 0.0, c1.clone()),
            read("bob", "sr", 2, "no", 1.0, 0.0, c1.clone()),
            read("ann", "u", 3, "yes", 40.0, 0.0, c1.clone()),
            read("bob", "u", 3, "yes", 40.0, 0.0, c1.clone()),
            read("ann", "sr", 3, "yes", 40.0, 0.0, c1.clone()),
            read("bob", "sr", 3, "yes", 40.0, 0.0, c1.clone()),
        ];
        let mut first = Map::new();
        first.insert("pos".into(), json!("yes"));
        reads[8].first_answers = Some(first);
        for i in 0..4 {
            let truth = ["yes", "no", "no", "no"][i];
            let mut r = read(REFERENCE, REFERENCE, i, truth, 40.0, 0.0, c1.clone());
            r.arm = REFERENCE.into();
            reads.push(r);
            let mut ai = read("ai:m", "ai", i, truth, 40.0, 0.0, c1.clone());
            ai.arm = "ai".into();
            reads.push(ai);
        }
        let mut seeded = read("ai:m", "ai", 3, "yes", 40.0, 0.0, c1.clone());
        seeded.seeded = true;
        reads.push(seeded);

        let r = results(&s, &reads, 200, 0.1);
        let q = &r["questions"][0];
        assert_eq!(q["id"], "pos");
        let u = &q["arms"][0];
        assert_eq!(u["arm"], "u");
        assert_eq!(u["pairwise"][0]["n"], 4);
        assert_eq!(u["pairwise"][0]["agreement"], json!(0.75));
        assert_eq!(q["arms"][1]["pairwise"][0]["agreement"], json!(1.0));
        assert_eq!(q["arms"][1]["revisions"]["changed"], 1);
        assert_eq!(q["arms"][1]["revisions"]["closer_to_reference"], 1);
        assert_eq!(
            q["arms"][1]["seeded_errors"]["seeded_cases"]["agreed_with_ai"],
            2
        );
        let ni = &q["assisted_vs_unaided"][0];
        assert_eq!(ni["arm"], "sr");
        assert!(ni["difference"].as_f64().unwrap() > 0.0);
        let cellq = &r["questions"][3]["arms"][0];
        assert_eq!(cellq["pairwise"][0]["f1"], json!(1.0));
        assert_eq!(cellq["pairwise"][0]["markers"][0]["matched_cells"], 8);
        let region = &r["questions"][2]["arms"][0]["pairwise"][0];
        assert!(region["dice"].as_f64().unwrap() < 1.0);
        assert_eq!(
            r["case_disagreement"][0]["case"], "C1",
            "{:#}",
            r["case_disagreement"]
        );
        assert!(r["adjudicate"].as_array().unwrap().contains(&json!("C1")));

        let csv = reads_csv(&s, &reads);
        assert!(
            csv.lines()
                .nth(1)
                .unwrap()
                .starts_with("s,ann,human,u,unaided,C0,false,false,pos,category,yes,")
        );
        let g = shapes_geojson(&s, &reads[..1]);
        assert_eq!(g["features"].as_array().unwrap().len(), 3);
        assert_eq!(g["features"][0]["properties"]["reader"], "ann");

        let m = imrmc(
            &s,
            &reads,
            "pos",
            &Truth {
                positive: vec!["yes".into()],
                threshold: None,
            },
        )
        .unwrap();
        let data: Vec<&str> = m.split("BEGIN DATA:\n").nth(1).unwrap().lines().collect();
        assert_eq!(data[0], "-1, C0, 0, 1");
        assert_eq!(data.iter().filter(|l| l.starts_with("-1")).count(), 4);
        assert!(data.contains(&"ann, C0, u, 1"));
        assert!(!data.iter().any(|l| l.starts_with("ai:")));
        assert!(
            imrmc(
                &s,
                &reads,
                "pos",
                &Truth {
                    positive: vec![],
                    threshold: None
                }
            )
            .is_err()
        );
    }
}
