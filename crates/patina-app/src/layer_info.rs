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

use patina_api::{Annotation, Annotations, Detections, PathClass, Value, json};

use crate::analysis;
use crate::annotate::{MY_ANNOTATIONS, catalog_layer};

/// The id of the slide's detections that came from no catalog layer.
pub const OTHER_DETECTIONS: &str = "detections";

/// `v` as a string, or null when absent or empty.
fn text(v: &Value) -> Value {
    match v.as_str() {
        Some(s) if !s.trim().is_empty() => json!(s),
        _ => Value::Null,
    }
}

/// The class rows of a legend, with each class's meaning where the layer
/// gives one.
fn classes(legend: &[(String, [u8; 3], usize)], meanings: &Value, detections: bool) -> Value {
    legend
        .iter()
        .map(|(name, color, n)| {
            let label = match (name.is_empty(), detections) {
                (false, _) => name.as_str(),
                (true, true) => "Not typed yet",
                (true, false) => "No class",
            };
            json!({
                "name": name,
                "label": label,
                "count": n,
                "color": color,
                "meaning": text(&meanings[name.as_str()]),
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

/// One detection source's record.
fn detection_record(dets: &Detections, d: &analysis::DetLayer) -> Value {
    let run = if d.tag.is_empty() {
        dets.runs
            .iter()
            .rev()
            .find(|r| r["catalogLayer"].is_null() && r["model"].is_string())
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
    } else if run["model"].is_string() {
        json!("Cell detection in Patina")
    } else {
        Value::Null
    };
    let method = if catalog {
        text(&run["method"])
    } else {
        let mut parts: Vec<String> = Vec::new();
        for k in ["detector", "model_file", "backend", "channel"] {
            if let Some(s) = run[k].as_str().filter(|s| !s.is_empty()) {
                parts.push(format!("{k}: {s}"));
            }
        }
        if parts.is_empty() {
            Value::Null
        } else {
            json!(parts.join(", "))
        }
    };
    let typed = d.classes.iter().any(|c| !c.0.is_empty());
    let description = text(&run["description"])
        .as_str()
        .map(str::to_owned)
        .or_else(|| {
            (!catalog && run["model"].is_string()).then(|| {
                format!(
                    "Cells found by {} in Patina{}.",
                    run["model"].as_str().unwrap_or("a model"),
                    if typed { ", then classified" } else { "" }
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
        "source": text(&run["source"]),
        "dataset": text(&run["dataset"]),
        "added": text(&run["time"]),
        "licence": text(&run["licence"]),
        "citation": text(&run["citation"]),
        "homepage": text(&run["homepage"]),
        "count": d.count,
        "classes": classes(&d.classes, &run["meanings"], true),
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
        "classes": classes(&crate::annotate::annotation_legend(set, shapes.iter().copied()), &info["meanings"], false),
    })
}

/// The annotations drawn on this slide.
fn my_annotations_record(set: &Annotations) -> Value {
    let mine: Vec<&Annotation> = set
        .all()
        .iter()
        .filter(|a| catalog_layer(a).is_none())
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
        "classes": classes(&crate::annotate::annotation_legend(set, mine.iter().copied()), &Value::Null, false),
    })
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
             title, description, who made it, method, licence, citation, count and classes. \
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
