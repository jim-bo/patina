//! What each layer on the slide is: one record per layer (a source of
//! detections, a catalog annotation layer, the annotations drawn here),
//! with who made it, how, its licence and citation, and computed counts.
//! The layer panel's ⓘ shows it, and `layers.list` / `layers.describe` give
//! agents the same record.
//!
//! Most fields come from what loading the layer already kept: a catalog
//! layer's `info` in its detection run or on its shapes (`catalogInfo`), a
//! detection run's model card. Counts, classes and columns are always
//! computed, so they stay true after edits. A field nothing records is
//! null, which the panel shows as "not stated".

use std::collections::BTreeMap;

use patina_core::labels::{self, LabelCard};

use patina_api::{Annotation, Annotations, Detections, PathClass, Value, json};

use crate::analysis;
use crate::annotate::{
    MY_ANNOTATIONS, QC_OUTLINES, TRIDENT_KEY, TRIDENT_OUTLINES, catalog_layer, layer_of,
};

/// The id of the slide's detections that came from no catalog layer.
pub const OTHER_DETECTIONS: &str = "detections";

/// `v` as a string, or null when absent or empty.
fn text(v: &Value) -> Value {
    match v.as_str() {
        Some(s) if !s.trim().is_empty() => json!(s),
        _ => Value::Null,
    }
}

/// A label card as the record gives it, with how many shapes carry it.
fn card_json(card: LabelCard, n: usize) -> Value {
    let mut v = json!({
        "count": n,
        "lines": card.lines(),
        "standard": card.standard(),
    });
    if let (Some(o), Ok(Value::Object(c))) = (v.as_object_mut(), serde_json::to_value(card)) {
        o.extend(c);
    }
    v
}

/// The published labels behind each class of a catalog layer's shapes,
/// most common first: what the dataset's mapping says about each. A shape
/// loaded before shapes kept their published label is matched by its class,
/// where only one label can have given it.
fn published<'a>(
    shapes: impl Iterator<Item = &'a Annotation>,
    tag: &str,
) -> BTreeMap<String, Vec<Value>> {
    let mut counts: BTreeMap<(&str, Option<&str>), usize> = BTreeMap::new();
    for a in shapes {
        let label = a.extra.get("catalogLabel");
        let label = label.and_then(|l| l["published"].as_str());
        let class = a.class.as_deref().unwrap_or_default();
        *counts.entry((class, label)).or_insert(0) += 1;
    }
    let mut out: BTreeMap<String, Vec<(usize, LabelCard)>> = BTreeMap::new();
    for ((class, label), n) in counts {
        let card = match label {
            Some(l) => labels::card(tag, l),
            None => labels::card_of_class(tag, class),
        };
        let Some(card) = card else { continue };
        let of = out.entry(class.to_owned()).or_default();
        match of.iter_mut().find(|(_, c)| *c == card) {
            Some(same) => same.0 += n,
            None => of.push((n, card)),
        }
    }
    out.into_iter()
        .map(|(class, mut v)| {
            v.sort_by_key(|(n, _)| std::cmp::Reverse(*n));
            let v = v.into_iter().map(|(n, c)| card_json(c, n)).collect();
            (class, v)
        })
        .collect()
}

/// The hover text of each class of a catalog layer: its published labels'
/// cards. Classes with nothing to add are left out.
pub fn class_hints<'a>(
    shapes: impl Iterator<Item = &'a Annotation>,
    tag: &str,
) -> BTreeMap<String, String> {
    published(shapes, tag)
        .into_iter()
        .map(|(class, cards)| {
            let text: Vec<String> = cards
                .iter()
                .map(|c| {
                    let lines = c["lines"].as_array().into_iter().flatten();
                    let lines: Vec<&str> = lines.filter_map(Value::as_str).collect();
                    lines.join("\n")
                })
                .collect();
            (class, text.join("\n\n"))
        })
        .collect()
}

/// The class rows of a legend, with the published labels behind each.
fn classes(
    legend: &[(String, [u8; 3], usize)],
    labels: &BTreeMap<String, Vec<Value>>,
    detections: bool,
) -> Value {
    legend
        .iter()
        .map(|(name, color, n)| {
            let label = match (name.is_empty(), detections) {
                (false, _) => name.as_str(),
                (true, true) => "Unclassified",
                (true, false) => "No class",
            };
            json!({
                "name": name,
                "label": label,
                "count": n,
                "color": color,
                "published": labels.get(name).cloned().unwrap_or_default(),
            })
        })
        .collect()
}

/// Fill what a catalog layer's saved record lacks from the catalog built
/// into this app (data loaded before the record carried it). The browser
/// build has no catalog, so it shows what was saved.
fn with_catalog(tag: &str, info: Value) -> Value {
    #[cfg(not(target_arch = "wasm32"))]
    {
        fill_from_catalog(tag, info)
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = tag;
        info
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn fill_from_catalog(tag: &str, mut info: Value) -> Value {
    let Some((entry_id, layer_id)) = tag.split_once('/') else {
        return info;
    };
    let entries = patina_catalog::builtin();
    let Some(entry) = entries.iter().find(|e| e.id == entry_id) else {
        return info;
    };
    let Some(layer) = entry.layers.iter().find(|l| l.id == layer_id) else {
        return info;
    };
    let full = layer.info(entry);
    if let (Some(have), Some(all)) = (info.as_object_mut(), full.as_object()) {
        for (k, v) in all {
            let missing = have.get(k).is_none_or(|x| {
                x.is_null() || x.as_str() == Some("") || x.as_object().is_some_and(|o| o.is_empty())
            });
            if missing {
                have.insert(k.clone(), v.clone());
            }
        }
    }
    info
}

/// How a run in Patina found its cells: the method, its files and settings.
fn how_found(run: &Value) -> String {
    let mut parts: Vec<String> = Vec::new();
    for (k, label) in [
        ("detector", "detector"),
        ("model_file", "model_file"),
        ("backend", "backend"),
        ("channel", "channel"),
        ("stain", "stain"),
    ] {
        if let Some(s) = run[k].as_str().filter(|s| !s.is_empty()) {
            let assumed = k == "stain" && run["stain_assumed"] == true;
            let assumed = if assumed { " (assumed)" } else { "" };
            parts.push(format!("{label}: {s}{assumed}"));
        }
    }
    // The settings that decide what a run finds: the same model finds half as
    // many cells again at a lower threshold.
    let of = run["threshold_of"].as_str().unwrap_or("threshold");
    let diameter = match run["diameter_unit"].as_str() {
        Some("px") => " px",
        _ => " µm",
    };
    for (k, label, unit) in [
        ("prob_threshold", "probability threshold", ""),
        ("nms_threshold", "overlap threshold", ""),
        ("cellprob_threshold", "cell probability threshold", ""),
        ("flow_threshold", "flow threshold", ""),
        ("diameter", "cell diameter", diameter),
        ("threshold", of, ""),
        ("pixel_size_um", "slide read at", " µm per pixel"),
        ("min_area_um2", "smallest nucleus", " µm²"),
        ("max_area_um2", "largest nucleus", " µm²"),
        ("cell_expansion_um", "cell expansion", " µm"),
    ] {
        if let Some(x) = run[k].as_f64() {
            let above = if k == "threshold" { "above " } else { "" };
            let x = (x * 1000.0).round() / 1000.0;
            parts.push(format!("{label}: {above}{x}{unit}"));
        }
    }
    let mut out = parts.join(", ");
    for c in run["cautions"].as_array().into_iter().flatten() {
        out += &format!("\nCaution: {}", c.as_str().unwrap_or_default());
    }
    out
}

/// The measurements and cut-offs the cells of a layer got their classes
/// from, a line each with how many cells it decided, by whom and when.
fn classified_by(dets: &Detections, layer: &str) -> Value {
    let lines: Vec<String> = dets
        .classified()
        .iter()
        .filter_map(|r| Some(r.text(layer)? + &r.signature()))
        .collect();
    match lines.is_empty() {
        true => Value::Null,
        false => json!(lines.join("\n")),
    }
}

/// One detection source's record.
fn detection_record(dets: &Detections, d: &analysis::DetLayer) -> Value {
    // Cells found here can come from several runs, one beside the other.
    let behind = if d.tag.is_empty() {
        analysis::other_runs(dets)
    } else {
        Vec::new()
    };
    let run = if d.tag.is_empty() {
        behind.iter().find_map(|(r, _)| *r)
    } else {
        dets.runs
            .iter()
            .find(|r| r["catalogLayer"].as_str() == Some(d.tag.as_str()))
    };
    let mut run = run.cloned().unwrap_or_else(|| json!({}));
    if !d.tag.is_empty() {
        run = with_catalog(&d.tag, run);
    }
    let catalog = !d.tag.is_empty();
    let made_by = if catalog {
        text(&run["maker"])
    } else if patina_core::analysis::run_name(&run).is_some() {
        json!("Cell detection in Patina")
    } else {
        Value::Null
    };
    let method = if catalog {
        text(&run["method"])
    } else {
        let several = behind.len() > 1;
        let said: Vec<String> = behind
            .iter()
            .filter_map(|(r, n)| {
                let how = r.map_or("not stated".to_owned(), how_found);
                (!how.is_empty()).then(|| match several {
                    true => format!("{n} cells: {how}"),
                    false => how,
                })
            })
            .collect();
        if said.is_empty() || (!several && run.as_object().is_none_or(|r| r.is_empty())) {
            Value::Null
        } else {
            json!(said.join("\n"))
        }
    };
    let mut cautions: Vec<&Value> = Vec::new();
    for c in behind
        .iter()
        .filter_map(|(r, _)| r.as_ref()?["cautions"].as_array())
    {
        cautions.extend(
            c.iter()
                .filter(|c| !cautions.contains(c))
                .collect::<Vec<_>>(),
        );
    }
    let typed = d.classes.iter().any(|c| !c.0.is_empty());
    // A run that named types some cells still have. Another run beside it, or
    // a cut-off over some of the cells, doesn't make those types any surer.
    let guessed = behind.iter().find_map(|(r, _)| {
        let r = (*r)?;
        let named = r["types"].as_array()?;
        let still = |c: &str| named.iter().any(|t| t == c);
        d.classes.iter().any(|c| still(&c.0)).then_some(r)
    });
    let description = text(&run["description"])
        .as_str()
        .map(str::to_owned)
        .or_else(|| {
            let name = patina_core::analysis::run_name(&run)?;
            (!catalog).then(|| {
                format!(
                    "Cells found by {} in Patina{}.",
                    if behind.len() > 1 { &d.title } else { name },
                    match typed {
                        // The model said so itself.
                        true if guessed.is_some() && behind.len() == 1 =>
                            ", which gave each its type",
                        true => ", then classified",
                        false => "",
                    }
                )
            })
        });
    json!({
        "id": if catalog { d.tag.as_str() } else { OTHER_DETECTIONS },
        "kind": "detections",
        "title": d.title,
        "description": description,
        "made_by": made_by,
        "method": method,
        "cautions": cautions,
        "classified_by": classified_by(dets, &d.tag),
        "check": text(&guessed.unwrap_or(&run)["check"]),
        // To count more of the slide the same way.
        "detector": if behind.len() == 1 { text(&run["detector"]) } else { guessed.map_or(Value::Null, |r| text(&r["detector"])) },
        "source": text(&run["source"]),
        "dataset": text(&run["dataset"]),
        "added": text(&run["time"]),
        "licence": text(&run["licence"]),
        "citation": text(&run["citation"]),
        "homepage": text(&run["homepage"]),
        "count": d.count,
        "classes": classes(&d.classes, &BTreeMap::new(), true),
        "each": labels::card(&d.tag, labels::EVERY).map(|c| card_json(c, d.count)),
        "measurements": dets.columns(),
    })
}

/// One catalog annotation layer's record.
fn catalog_shapes_record(set: &Annotations, tag: &str) -> Value {
    let shapes: Vec<&Annotation> = set
        .all()
        .iter()
        .filter(|a| catalog_layer(a) == Some(tag))
        .collect();
    let first = shapes.first();
    let saved = first
        .and_then(|a| a.extra.get("catalogInfo").cloned())
        .unwrap_or_else(|| json!({}));
    let mut info = with_catalog(tag, saved);
    // Shapes loaded before `catalogInfo` still carry their maker and the
    // catalog's one-line description.
    if info["title"].is_null() || info["title"] == "" {
        let d = first.and_then(|a| a.description.as_deref()).unwrap_or("");
        info["title"] = json!(
            d.split(" from ")
                .next()
                .filter(|t| !t.is_empty())
                .unwrap_or(tag)
        );
    }
    if info["maker"].is_null() || info["maker"] == "" {
        info["maker"] = json!(first.and_then(|a| a.author.clone()));
    }
    json!({
        "id": tag,
        "kind": "annotations",
        "title": info["title"],
        "description": text(&info["description"]),
        "made_by": text(&info["maker"]),
        "method": text(&info["method"]),
        "source": Value::Null,
        "dataset": text(&info["dataset"]),
        "added": first.and_then(|a| a.created.clone()),
        "licence": text(&info["licence"]),
        "citation": text(&info["citation"]),
        "homepage": text(&info["homepage"]),
        "count": shapes.len(),
        "locked": shapes.iter().all(|a| a.locked),
        "classes": classes(&crate::annotate::annotation_legend(set, shapes.iter().copied()), &published(shapes.iter().copied(), tag), false),
    })
}

/// The annotations drawn on this slide.
fn my_annotations_record(set: &Annotations) -> Value {
    let mine: Vec<&Annotation> = set
        .all()
        .iter()
        .filter(|a| layer_of(a) == MY_ANNOTATIONS)
        .collect();
    let mut authors: Vec<&str> = mine.iter().filter_map(|a| a.author.as_deref()).collect();
    authors.sort_unstable();
    authors.dedup();
    json!({
        "id": MY_ANNOTATIONS,
        "kind": "annotations",
        "title": "My annotations",
        "description": "Shapes drawn or added on this slide, by people, scripts or agents.",
        "made_by": if authors.is_empty() { Value::Null } else { json!(authors.join(", ")) },
        "method": "Drawn in Patina",
        "count": mine.len(),
        "classes": classes(&crate::annotate::annotation_legend(set, mine.iter().copied()), &BTreeMap::new(), false),
    })
}

/// What slide QC outlined, if it has read this slide.
fn qc_record(set: &Annotations) -> Option<Value> {
    let shapes: Vec<&Annotation> = set
        .all()
        .iter()
        .filter(|a| layer_of(a) == QC_OUTLINES)
        .collect();
    (!shapes.is_empty()).then(|| {
        json!({
            "id": QC_OUTLINES,
            "kind": "annotations",
            "title": "Slide QC",
            "description": "The tissue, pieces of it too small to measure (class Ignored), and areas out of focus, folded or marked with pen. The outlines can be wrong or missing.",
            "made_by": "Patina's slide QC",
            "method": "Found by small models on the zoomed-out slide, not drawn by a person",
            "count": shapes.len(),
            "classes": classes(&crate::annotate::annotation_legend(set, shapes.iter().copied()), &BTreeMap::new(), false),
        })
    })
}

/// The tissue outlines that came from a Trident folder, with the settings
/// Trident found them with.
fn trident_record(set: &Annotations) -> Option<Value> {
    let shapes: Vec<&Annotation> = set
        .all()
        .iter()
        .filter(|a| layer_of(a) == TRIDENT_OUTLINES)
        .collect();
    let made = shapes.first()?.extra.get(TRIDENT_KEY)?;
    let maker = match made["version"].as_str() {
        Some(v) => format!("Trident {v}"),
        None => "Trident".to_owned(),
    };
    let method = made["segmenter"].as_str().map(|s| {
        let mut m = format!("segmenter: {s}");
        for (key, name) in [
            ("seg_conf_thresh", "confidence"),
            ("remove_holes", "remove_holes"),
            ("remove_artifacts", "remove_artifacts"),
            ("remove_penmarks", "remove_penmarks"),
        ] {
            if !made[key].is_null() {
                m += &format!(", {name}: {}", made[key]);
            }
        }
        m
    });
    Some(json!({
        "id": TRIDENT_OUTLINES,
        "kind": "annotations",
        "title": "Trident's tissue outlines",
        "description": "Where Trident found tissue. A person may have corrected the outlines since. They can be wrong or missing.",
        "made_by": maker,
        "method": method,
        "added": made["when"],
        "homepage": "https://github.com/mahmoodlab/TRIDENT",
        "count": shapes.len(),
        "classes": classes(&crate::annotate::annotation_legend(set, shapes.iter().copied()), &BTreeMap::new(), false),
    }))
}

/// Every layer on the slide, in the panel's order.
pub fn records(
    set: Option<&Annotations>,
    dets: Option<&Detections>,
    classes_list: &[PathClass],
) -> Vec<Value> {
    let mut out = Vec::new();
    if let Some(dets) = dets {
        for d in analysis::detection_layers(dets, classes_list) {
            out.push(detection_record(dets, &d));
        }
    }
    if let Some(set) = set {
        let mut tags: Vec<&str> = set.all().iter().filter_map(catalog_layer).collect();
        tags.sort_unstable();
        tags.dedup();
        for tag in tags {
            out.push(catalog_shapes_record(set, tag));
        }
        out.push(my_annotations_record(set));
        out.extend(qc_record(set));
        out.extend(trident_record(set));
    }
    out
}

/// One layer's record by id.
pub fn record(
    set: Option<&Annotations>,
    dets: Option<&Detections>,
    classes_list: &[PathClass],
    id: &str,
) -> Option<Value> {
    records(set, dets, classes_list)
        .into_iter()
        .find(|r| r["id"] == id)
}

/// The fields the details window shows, in order: (label, record key).
pub const FIELDS: &[(&str, &str)] = &[
    ("Made by", "made_by"),
    ("Method", "method"),
    ("Classified by", "classified_by"),
    ("Checked", "check"),
    ("Dataset", "dataset"),
    ("Source", "source"),
    ("Added", "added"),
    ("Licence", "licence"),
    ("Cite", "citation"),
    ("Homepage", "homepage"),
];

/// The `layers.*` commands.
pub fn register(r: &mut patina_api::Registry) {
    use patina_api::{Command, Menu};
    r.add(
        Command::with_args(
            "layers.list",
            "List layers",
            Menu::Annotate,
            json!({"type": "object"}),
            |v, _| {
                let classes = v
                    .annotations()
                    .map(|s| s.classes().to_vec())
                    .unwrap_or_default();
                let mut list = records(v.annotations(), v.detections(), &classes);
                // The list stays short: columns and meanings are in describe.
                for r in &mut list {
                    if let Some(o) = r.as_object_mut()
                        && let Some(m) = o.remove("measurements")
                    {
                        o.insert(
                            "measurement_count".into(),
                            json!(m.as_array().map_or(0, Vec::len)),
                        );
                    }
                }
                Ok(json!({ "layers": list }))
            },
        )
        .hidden()
        .read_only()
        .needs_slide()
        .describe(
            "The layers on the open slide, as the layer panel shows them: each source of \
             detections, each catalog annotation layer, and the annotations drawn here, with \
             title, description, who made it, method, licence, citation, count and classes. A \
             catalog layer's classes list the published labels behind them, each with what it \
             marks (an area, single cells, or no type of tissue), its standard term, how closely \
             it fits that term, its meaning and sources; for cells without classes, `each` says \
             what every shape is. Compare datasets only where both labels fit the same term. \
             Use the id with layers.describe for the measurement columns.",
        ),
    );
    r.add(
        Command::with_args(
            "layers.describe",
            "Describe layer",
            Menu::Annotate,
            json!({"type": "object", "properties": {
                "id": {"type": "string", "description": "A layer id from layers.list."}
            }, "required": ["id"]}),
            |v, args| {
                let id = args["id"].as_str().ok_or("id is required")?;
                let classes = v
                    .annotations()
                    .map(|s| s.classes().to_vec())
                    .unwrap_or_default();
                record(v.annotations(), v.detections(), &classes, id)
                    .ok_or_else(|| format!("no layer {id:?} on this slide; layers.list names them"))
            },
        )
        .hidden()
        .read_only()
        .needs_slide()
        .describe(
            "One layer's full record: what it is, who made it and how, licence and citation, \
             its classes with counts and meanings, and (for detections) the measurement columns \
             each object carries.",
        ),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn types_a_model_gave_say_that_nobody_checked_them() {
        let mut dets = Detections::default();
        let nucleus = vec![[0.0, 0.0], [9.0, 0.0], [9.0, 9.0]];
        let cell = |class: &str| patina_core::Detection {
            nucleus: nucleus.clone(),
            class: Some(class.into()),
            ..Default::default()
        };
        let out = patina_core::DetectorOutput {
            columns: Vec::new(),
            rows: vec![(cell("Neoplastic"), vec![]), (cell("Dead"), vec![])],
            run: json!({"detector": "kongnet-he", "model": "KongNet",
                "types": ["Neoplastic", "Dead"], "check": "Nobody has checked the types."}),
        };
        analysis::apply(
            &mut dets,
            &patina_api::Region::rect(0.0, 0.0, 20.0, 20.0),
            out,
        );
        let set = Annotations::default();
        let r = record(Some(&set), Some(&dets), &[], OTHER_DETECTIONS).unwrap();
        assert_eq!(
            r["description"],
            "Cells found by KongNet in Patina, which gave each its type."
        );
        assert_eq!(r["check"], "Nobody has checked the types.");
        assert_eq!(r["detector"], "kongnet-he");

        // Cells of another run beside them: some types are still a guess.
        let beside = patina_core::DetectorOutput {
            columns: Vec::new(),
            rows: vec![(cell("Neoplastic"), vec![])]
                .into_iter()
                .map(|(mut c, v)| {
                    c.class = None;
                    c.nucleus.iter_mut().for_each(|p| p[0] += 100.0);
                    (c, v)
                })
                .collect(),
            run: json!({"detector": "stardist-he", "model": "StarDist"}),
        };
        analysis::apply(
            &mut dets,
            &patina_api::Region::rect(90.0, 0.0, 20.0, 20.0),
            beside,
        );
        let r = record(Some(&set), Some(&dets), &[], OTHER_DETECTIONS).unwrap();
        assert_eq!(r["count"], 3);
        assert_eq!(r["check"], "Nobody has checked the types.");
    }

    /// The same model finds more cells at a lower threshold, so a reader
    /// needs it to say how a count was made.
    #[test]
    fn the_settings_of_a_model_are_part_of_how_cells_were_found() {
        let how = how_found(&json!({
            "detector": "stardist-he", "model": "StarDist (H&E)",
            "prob_threshold": 0.35_f32, "nms_threshold": 0.3_f32,
            "pixel_size_um": 0.5, "cell_expansion_um": 5.0,
        }));
        for said in [
            "probability threshold: 0.35,",
            "overlap threshold: 0.3,",
            "slide read at: 0.5 µm per pixel",
            "cell expansion: 5 µm",
        ] {
            assert!(how.contains(said), "{said:?} in {how:?}");
        }
        let how = how_found(&json!({
            "detector": "nuclei-threshold", "threshold": 0.2_f32,
            "threshold_of": "haematoxylin optical density",
        }));
        assert!(
            how.contains("haematoxylin optical density: above 0.2"),
            "{how}"
        );
    }
}
