//! QuPath-compatible GeoJSON for annotations.
//!
//! The layout follows what QuPath v0.4 to v0.7 read and write (see
//! `docs/reference/qupath/import-export.md`): a `FeatureCollection` of
//! `Feature`s in level-0 pixel coordinates, each with a UUID `id` and
//! `properties` holding `objectType`, `name`, `classification` (`name` and
//! `color` as `[r, g, b]`), `color` and `isLocked`. Properties Patina does not
//! use, such as `measurements`, are kept and written back unchanged.
//!
//! Rectangles and ellipses become polygons, as in QuPath; a small `patina`
//! property remembers the original shape so Patina can restore it on import.
//! Author, creation time, revision and description travel in the same
//! property.

use geo::{LineString, MultiPolygon, Polygon};
use serde_json::{Map, Value, json};

use crate::annotation::{Annotation, Annotations, PathClass, Pt, Shape, pts_of};

/// The features of `items` as a `FeatureCollection`.
pub fn to_feature_collection<'a>(
    items: impl IntoIterator<Item = &'a Annotation>,
    classes: &[PathClass],
) -> Value {
    json!({
        "type": "FeatureCollection",
        "features": items.into_iter().map(|a| to_feature(a, classes)).collect::<Vec<_>>(),
    })
}

/// Every annotation in the set as a `FeatureCollection`.
pub fn export(set: &Annotations) -> Value {
    to_feature_collection(set.all(), set.classes())
}

/// What [`merge`] did.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Merged {
    /// Features added or changed elsewhere and taken in.
    pub theirs: usize,
    /// Features changed (or deleted) both here and elsewhere: both versions
    /// were kept and marked as a conflict (see [`CONFLICT`]).
    pub both: usize,
}

/// The feature property that marks one side of a conflict: `{"with": id}`
/// names the other version, or is `null` when the other side deleted it.
/// The mark goes once the other version is gone ([`settle_conflicts`]).
pub const CONFLICT: &str = "conflict";

/// `f` marked as in conflict with feature `with`.
fn mark(f: &Value, with: Option<&str>) -> Value {
    let mut f = f.clone();
    if let Some(p) = f.get_mut("properties").and_then(Value::as_object_mut) {
        p.insert(CONFLICT.into(), json!({ "with": with }));
    } else {
        f["properties"] = json!({ CONFLICT: { "with": with } });
    }
    f
}

/// Three-way merge of feature lists by feature `id`: `base` is what was
/// last loaded or saved here, `mine` what is here now, `theirs` what the
/// store has now (saved by someone else since). Changes on either side are
/// kept. Where both sides changed the same feature, nobody's work is lost:
/// ours keeps the id and theirs comes in beside it as a copy with a new id
/// and a name ending "(other version)", both marked [`CONFLICT`]. A
/// feature deleted on one side and changed on the other comes back,
/// marked. Features without an id are kept from both sides.
pub fn merge(base: &[Value], mine: &[Value], theirs: &[Value]) -> (Vec<Value>, Merged) {
    let id = |f: &Value| f["id"].as_str().map(str::to_owned);
    let index = |v: &[Value]| -> std::collections::HashMap<String, Value> {
        v.iter().filter_map(|f| Some((id(f)?, f.clone()))).collect()
    };
    let (b, m) = (index(base), index(mine));
    let mut taken: std::collections::HashSet<String> =
        mine.iter().chain(theirs).filter_map(id).collect();
    let mut copy_of = |f: &Value, k: &str| -> Value {
        let mut n = 1;
        let mut new = format!("{k}-other");
        while taken.contains(&new) {
            n += 1;
            new = format!("{k}-other-{n}");
        }
        taken.insert(new.clone());
        let mut c = mark(f, Some(k));
        c["id"] = new.into();
        let name = c["properties"]["name"]
            .as_str()
            .unwrap_or("Shape")
            .to_owned();
        c["properties"]["name"] = format!("{name} (other version)").into();
        c
    };
    let mut report = Merged::default();
    let mut out: Vec<Value> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    // Theirs, in their order, with our edits applied.
    for f in theirs {
        let Some(k) = id(f) else {
            out.push(f.clone());
            continue;
        };
        seen.insert(k.clone());
        let theirs_changed = b.get(&k) != Some(f);
        match (b.get(&k), m.get(&k)) {
            // Deleted here: gone, unless they changed it, when it comes
            // back marked.
            (Some(_), None) => {
                if theirs_changed {
                    report.both += 1;
                    out.push(mark(f, None));
                }
            }
            (Some(base_f), Some(mine_f)) if mine_f != base_f => {
                if theirs_changed && mine_f != f {
                    report.both += 1;
                    let copy = copy_of(f, &k);
                    out.push(mark(mine_f, copy["id"].as_str()));
                    out.push(copy);
                } else {
                    out.push(mine_f.clone());
                }
            }
            (_, Some(mine_f)) if !b.contains_key(&k) && mine_f != f => {
                // Made on both sides with the same id.
                report.both += 1;
                let copy = copy_of(f, &k);
                out.push(mark(mine_f, copy["id"].as_str()));
                out.push(copy);
            }
            _ => {
                if theirs_changed {
                    report.theirs += 1;
                }
                out.push(f.clone());
            }
        }
    }
    // Ours that they do not have: new here, or deleted there.
    for f in mine {
        match id(f) {
            Some(k) if seen.contains(&k) => {}
            Some(k) => match b.get(&k) {
                // Deleted there; kept, marked, if we changed it, else gone.
                Some(base_f) if base_f == f => {}
                Some(_) => {
                    report.both += 1;
                    out.push(mark(f, None));
                }
                None => out.push(f.clone()),
            },
            None => {
                if !base.contains(f) {
                    out.push(f.clone());
                }
            }
        }
    }
    (out, report)
}

/// Ids of annotations marked [`CONFLICT`] whose other version is gone (or
/// which never had one): their conflict is settled and the mark can go.
pub fn settled_conflicts(set: &Annotations) -> Vec<String> {
    set.all()
        .iter()
        .filter_map(|a| {
            let c = a.extra.get(CONFLICT)?;
            match c["with"].as_str() {
                Some(w) if set.get(w).is_some() => None,
                _ => Some(a.id.clone()),
            }
        })
        .collect()
}

/// How many annotations are marked [`CONFLICT`].
pub fn conflicts(set: &Annotations) -> usize {
    set.all()
        .iter()
        .filter(|a| a.extra.contains_key(CONFLICT))
        .count()
}

/// The class a feature's `classification` names. QuPath 0.4+ writes a
/// derived class ("Tumor: Positive") as `names: ["Tumor", "Positive"]`,
/// a plain one as `name`; older files may hold a bare string (N57).
pub fn class_name(classification: &Value) -> Option<String> {
    let names: Vec<&str> = classification["names"]
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    if !names.is_empty() {
        return Some(names.join(": "));
    }
    classification["name"]
        .as_str()
        .or_else(|| classification.as_str())
        .map(str::to_owned)
}

/// A `classification` as QuPath writes it: a derived class by its parts.
pub fn class_json(name: &str, color: [u8; 3]) -> Value {
    if name.contains(": ") {
        json!({ "names": name.split(": ").collect::<Vec<_>>(), "color": color })
    } else {
        json!({ "name": name, "color": color })
    }
}

/// One annotation as a GeoJSON `Feature`.
pub fn to_feature(a: &Annotation, classes: &[PathClass]) -> Value {
    let mut props = Map::new();
    props.insert("objectType".into(), "annotation".into());
    if let Some(n) = &a.name {
        props.insert("name".into(), n.clone().into());
    }
    if let Some(c) = &a.class {
        let color = classes
            .iter()
            .find(|k| &k.name == c)
            .map_or(crate::annotation::UNCLASSIFIED_COLOR, |k| k.color);
        props.insert("classification".into(), class_json(c, color));
    }
    if let Some(c) = a.color {
        props.insert("color".into(), json!(c));
    }
    if a.locked {
        props.insert("isLocked".into(), true.into());
    }
    let mut patina = Map::new();
    match &a.shape {
        Shape::Rectangle { x, y, w, h } => {
            patina.insert("shape".into(), "rectangle".into());
            patina.insert("box".into(), json!([x, y, w, h]));
        }
        Shape::Ellipse { x, y, w, h } => {
            patina.insert("shape".into(), "ellipse".into());
            patina.insert("box".into(), json!([x, y, w, h]));
        }
        _ => {}
    }
    if let Some(d) = &a.description {
        patina.insert("description".into(), d.clone().into());
    }
    if let Some(au) = &a.author {
        patina.insert("author".into(), au.clone().into());
    }
    if let Some(c) = &a.created {
        patina.insert("created".into(), c.clone().into());
    }
    if let Some(o) = &a.owner {
        patina.insert("owner".into(), o.clone().into());
    }
    if !a.visible {
        patina.insert("visible".into(), false.into());
    }
    patina.insert("revision".into(), a.revision.into());
    props.insert("patina".into(), Value::Object(patina));
    for (k, v) in &a.extra {
        props.insert(k.clone(), v.clone());
    }
    json!({
        "type": "Feature",
        "id": a.id,
        "geometry": geometry(&a.shape),
        "properties": props,
    })
}

fn ring_json(ls: &LineString<f64>) -> Value {
    let mut pts = pts_of(ls);
    if pts.first() != pts.last()
        && let Some(f) = pts.first().copied()
    {
        pts.push(f);
    }
    json!(pts)
}

fn polygon_json(p: &Polygon<f64>) -> Value {
    let mut rings = vec![ring_json(p.exterior())];
    rings.extend(p.interiors().iter().map(ring_json));
    Value::Array(rings)
}

/// The GeoJSON geometry of a shape.
pub fn geometry(shape: &Shape) -> Value {
    match shape {
        Shape::Line { a, b } => json!({ "type": "LineString", "coordinates": [a, b] }),
        Shape::Polyline(p) => json!({ "type": "LineString", "coordinates": p }),
        Shape::Points(p) => json!({ "type": "MultiPoint", "coordinates": p }),
        _ => {
            let mp = shape.to_multi_polygon().expect("area shape");
            if mp.0.len() == 1 {
                json!({ "type": "Polygon", "coordinates": polygon_json(&mp.0[0]) })
            } else {
                json!({
                    "type": "MultiPolygon",
                    "coordinates": mp.iter().map(polygon_json).collect::<Vec<_>>(),
                })
            }
        }
    }
}

fn pt(v: &Value) -> Result<Pt, String> {
    let a = v.as_array().ok_or("a coordinate is not an array")?;
    let x = a
        .first()
        .and_then(Value::as_f64)
        .ok_or("bad x coordinate")?;
    let y = a.get(1).and_then(Value::as_f64).ok_or("bad y coordinate")?;
    Ok([x, y])
}

fn pts(v: &Value) -> Result<Vec<Pt>, String> {
    v.as_array()
        .ok_or("coordinates are not an array")?
        .iter()
        .map(pt)
        .collect()
}

fn polygon(v: &Value) -> Result<Polygon<f64>, String> {
    let rings = v.as_array().ok_or("polygon rings are not an array")?;
    let mut rings = rings
        .iter()
        .map(|r| pts(r).map(|p| crate::annotation::ring_of(&p)));
    let ext = rings.next().ok_or("polygon has no rings")??;
    if ext.0.len() < 3 {
        return Err("polygon ring has fewer than 3 points".into());
    }
    Ok(Polygon::new(ext, rings.collect::<Result<_, _>>()?))
}

/// A shape from a GeoJSON geometry.
pub fn shape_from_geometry(g: &Value) -> Result<Shape, String> {
    let ty = g["type"].as_str().ok_or("geometry has no type")?;
    let c = &g["coordinates"];
    Ok(match ty {
        "Point" => Shape::Points(vec![pt(c)?]),
        "MultiPoint" => Shape::Points(pts(c)?),
        "LineString" => {
            let p = pts(c)?;
            match p.len() {
                0 | 1 => return Err("a line needs two points".into()),
                2 => Shape::Line { a: p[0], b: p[1] },
                _ => Shape::Polyline(p),
            }
        }
        "Polygon" => Shape::Area(MultiPolygon::new(vec![polygon(c)?])),
        "MultiPolygon" => Shape::Area(MultiPolygon::new(
            c.as_array()
                .ok_or("coordinates are not an array")?
                .iter()
                .map(polygon)
                .collect::<Result<_, _>>()?,
        )),
        other => return Err(format!("{other} geometries are not supported")),
    })
}

fn color(v: &Value) -> Option<[u8; 3]> {
    if let Some(a) = v.as_array() {
        let c = |i: usize| a.get(i)?.as_u64().map(|x| x.min(255) as u8);
        return Some([c(0)?, c(1)?, c(2)?]);
    }
    // Older QuPath versions pack ARGB into one (often negative) integer.
    let n = v.as_i64()? as u32;
    Some([(n >> 16) as u8, (n >> 8) as u8, n as u8])
}

/// An annotation from a GeoJSON `Feature`, plus the class it names (with
/// its colour) if it has one.
pub fn from_feature(f: &Value) -> Result<(Annotation, Option<PathClass>), String> {
    let mut shape = shape_from_geometry(&f["geometry"])?;
    let props = f["properties"].as_object().cloned().unwrap_or_default();
    let patina = props.get("patina").cloned().unwrap_or(Value::Null);
    if let Some(b) = patina["box"].as_array().filter(|b| b.len() == 4) {
        let b: Vec<f64> = b.iter().filter_map(Value::as_f64).collect();
        if b.len() == 4 {
            let (x, y, w, h) = (b[0], b[1], b[2], b[3]);
            match patina["shape"].as_str() {
                Some("rectangle") => shape = Shape::Rectangle { x, y, w, h },
                Some("ellipse") => shape = Shape::Ellipse { x, y, w, h },
                _ => {}
            }
        }
    }
    let id = f["id"]
        .as_str()
        .or_else(|| props.get("id").and_then(Value::as_str))
        .unwrap_or("")
        .to_owned();
    let mut a = Annotation::new(id, shape);
    let mut class = None;
    for (k, v) in props {
        match k.as_str() {
            "name" => a.name = v.as_str().map(str::to_owned),
            "classification" => {
                let name = class_name(&v);
                if let Some(n) = name {
                    let col = color(&v["color"])
                        .or_else(|| color(&v["colorRGB"]))
                        .unwrap_or(crate::annotation::UNCLASSIFIED_COLOR);
                    class = Some(PathClass {
                        name: n.clone(),
                        color: col,
                    });
                    a.class = Some(n);
                }
            }
            "color" => a.color = color(&v),
            "isLocked" | "locked" => a.locked = v.as_bool().unwrap_or(false),
            "objectType" if v.as_str() == Some("annotation") => {}
            "patina" => {
                a.description = v["description"].as_str().map(str::to_owned);
                a.author = v["author"].as_str().map(str::to_owned);
                a.created = v["created"].as_str().map(str::to_owned);
                a.owner = v["owner"].as_str().map(str::to_owned);
                a.visible = v["visible"].as_bool().unwrap_or(true);
                a.revision = v["revision"].as_u64().unwrap_or(0) as u32;
            }
            _ => {
                a.extra.insert(k, v);
            }
        }
    }
    Ok((a, class))
}

/// Annotations from any GeoJSON a person is likely to have: a
/// `FeatureCollection`, one `Feature`, an array of features, or a bare
/// geometry. Also returns the classes they name.
pub fn parse(v: &Value) -> Result<(Vec<Annotation>, Vec<PathClass>), String> {
    let features: Vec<Value> = match v["type"].as_str() {
        Some("FeatureCollection") => v["features"]
            .as_array()
            .ok_or("FeatureCollection has no features array")?
            .clone(),
        Some("Feature") => vec![v.clone()],
        Some(_) => vec![json!({ "type": "Feature", "geometry": v, "properties": {} })],
        None => v
            .as_array()
            .ok_or("not GeoJSON: expected a FeatureCollection, Feature, geometry or array")?
            .clone(),
    };
    let mut anns = Vec::new();
    let mut classes: Vec<PathClass> = Vec::new();
    for (i, f) in features.iter().enumerate() {
        let (a, c) = from_feature(f).map_err(|e| format!("feature {i}: {e}"))?;
        if let Some(c) = c
            && !classes.iter().any(|k| k.name == c.name)
        {
            classes.push(c);
        }
        anns.push(a);
    }
    Ok((anns, classes))
}

/// True when a feature is locked (`properties.isLocked` or
/// `properties.locked`).
pub fn is_locked(f: &Value) -> bool {
    ["isLocked", "locked"]
        .iter()
        .any(|k| f["properties"][k].as_bool() == Some(true))
}

/// How much of each class (`""` for none) a GeoJSON `FeatureCollection` of
/// annotations holds: every shape is one, and a set of counted points is as
/// many as it has points.
pub fn class_counts(features: &Value) -> std::collections::BTreeMap<String, usize> {
    let mut out = std::collections::BTreeMap::new();
    for f in features["features"].as_array().into_iter().flatten() {
        let class = f["properties"]["classification"]["name"].as_str();
        let g = &f["geometry"];
        let n = match (g["type"].as_str(), g["coordinates"].as_array()) {
            (Some("MultiPoint"), Some(points)) => points.len(),
            _ => 1,
        };
        *out.entry(class.unwrap_or("").to_owned()).or_insert(0) += n;
    }
    out
}

#[cfg(test)]
mod tests {

    #[test]
    fn derived_classes_keep_their_names() {
        let fc = json!({"type": "FeatureCollection", "features": [{
            "type": "Feature", "id": "a",
            "geometry": {"type": "Polygon", "coordinates": [[[0, 0], [10, 0], [10, 10], [0, 0]]]},
            "properties": {"objectType": "annotation",
                "classification": {"names": ["Tumor", "Positive"], "color": [200, 0, 0]}}
        }]});
        let (anns, classes) = parse(&fc).unwrap();
        assert_eq!(anns[0].class.as_deref(), Some("Tumor: Positive"));
        assert_eq!(classes[0].color, [200, 0, 0]);
        let out = to_feature_collection(&anns, &classes);
        assert_eq!(
            out["features"][0]["properties"]["classification"]["names"],
            json!(["Tumor", "Positive"])
        );
    }

    #[test]
    fn merge_keeps_both_sides_changes() {
        let f = |id: &str, v: i64| json!({"type": "Feature", "id": id, "properties": {"v": v}});
        let base = vec![f("a", 1), f("b", 1), f("c", 1), f("d", 1)];
        // Here: a changed, b deleted, e added.
        let mine = vec![f("a", 2), f("c", 1), f("d", 1), f("e", 1)];
        // There: c changed, d deleted, x added.
        let theirs = vec![f("a", 1), f("b", 1), f("c", 3), f("x", 1)];
        let (out, r) = merge(&base, &mine, &theirs);
        assert_eq!(out, vec![f("a", 2), f("c", 3), f("x", 1), f("e", 1)]);
        assert_eq!(r, Merged { theirs: 2, both: 0 });
        // Both changed a: both versions kept, marked, theirs as a copy.
        let theirs = vec![f("a", 5), f("b", 1), f("c", 1), f("d", 1)];
        let (out, r) = merge(&base, &mine, &theirs);
        assert_eq!(out[0]["properties"]["v"], 2);
        assert_eq!(out[0]["properties"][CONFLICT]["with"], "a-other");
        assert_eq!(out[1]["id"], "a-other");
        assert_eq!(out[1]["properties"]["v"], 5);
        assert_eq!(out[1]["properties"][CONFLICT]["with"], "a");
        assert_eq!(out[1]["properties"]["name"], "Shape (other version)");
        assert_eq!(r.both, 1);
        // Deleted here, changed there: it comes back, marked.
        let mine = vec![f("a", 1), f("c", 1), f("d", 1)];
        let theirs = vec![f("a", 1), f("b", 7), f("c", 1), f("d", 1)];
        let (out, r) = merge(&base, &mine, &theirs);
        assert_eq!(out[1]["properties"]["v"], 7);
        assert!(out[1]["properties"][CONFLICT]["with"].is_null());
        assert_eq!(r.both, 1);
        // The same change on both sides is no conflict.
        let mine = vec![f("a", 9), f("b", 1), f("c", 1), f("d", 1)];
        let (out, r) = merge(&base, &mine, &mine);
        assert_eq!(out, mine);
        assert_eq!(r, Merged::default());
    }
    use super::*;

    /// Shaped like a QuPath v0.5 export.
    const QUPATH: &str = r#"{
      "type": "FeatureCollection",
      "features": [
        {
          "type": "Feature",
          "id": "3f1c1d2e-8f0a-4c55-9b8d-0a1b2c3d4e5f",
          "geometry": { "type": "Polygon", "coordinates": [[[100, 100], [300, 100], [300, 250], [100, 250], [100, 100]]] },
          "properties": {
            "objectType": "annotation",
            "name": "Tumour region",
            "classification": { "name": "Tumor", "color": [200, 0, 0] },
            "isLocked": true,
            "measurements": { "Area µm^2": 7500.0 }
          }
        },
        {
          "type": "Feature",
          "id": "a8e2c5aa-1111-4c55-9b8d-0a1b2c3d4e5f",
          "geometry": { "type": "LineString", "coordinates": [[0, 0], [30, 40]] },
          "properties": { "objectType": "annotation", "classification": { "name": "Custom", "colorRGB": -16711936 } }
        },
        {
          "type": "Feature",
          "geometry": { "type": "MultiPoint", "coordinates": [[5, 5], [6, 7]] },
          "properties": { "objectType": "annotation" }
        }
      ]
    }"#;

    #[test]
    fn reads_qupath_geojson() {
        let v: Value = serde_json::from_str(QUPATH).unwrap();
        let (anns, classes) = parse(&v).unwrap();
        assert_eq!(anns.len(), 3);
        let a = &anns[0];
        assert_eq!(a.id, "3f1c1d2e-8f0a-4c55-9b8d-0a1b2c3d4e5f");
        assert_eq!(a.name.as_deref(), Some("Tumour region"));
        assert_eq!(a.class.as_deref(), Some("Tumor"));
        assert!(a.locked);
        assert_eq!(a.shape.area(), 30_000.0);
        assert!(a.extra.contains_key("measurements"));
        assert!(matches!(anns[1].shape, Shape::Line { .. }));
        assert_eq!(classes[1].color, [0, 255, 0]);
        assert!(matches!(&anns[2].shape, Shape::Points(p) if p.len() == 2));
    }

    #[test]
    fn round_trips_through_our_own_output() {
        let mut set = Annotations::new(7);
        let mut e = Annotation::new(
            String::new(),
            Shape::ellipse_from_corners([0.0, 0.0], [40.0, 20.0]),
        );
        e.class = Some("Stroma".into());
        e.description = Some("check margin".into());
        e.owner = Some("reader-1".into());
        e.visible = false;
        set.add(e);
        set.add(Annotation::new(
            String::new(),
            Shape::rect_from_corners([5.0, 5.0], [10.0, 10.0]),
        ));
        set.add(Annotation::new(
            String::new(),
            Shape::Polyline(vec![[0.0, 0.0], [1.0, 1.0], [2.0, 0.0]]),
        ));
        let out = export(&set);
        // QuPath sees a polygon for the ellipse.
        assert_eq!(out["features"][0]["geometry"]["type"], "Polygon");
        assert_eq!(
            out["features"][0]["properties"]["classification"]["color"],
            json!([150, 200, 150])
        );
        let (back, _) = parse(&out).unwrap();
        assert_eq!(back, set.all());
    }

    #[test]
    fn accepts_bare_geometry_and_rejects_junk() {
        let g = json!({ "type": "Point", "coordinates": [1, 2] });
        assert_eq!(parse(&g).unwrap().0.len(), 1);
        assert!(parse(&json!({ "foo": 1 })).is_err());
        assert!(parse(&json!({ "type": "LineString", "coordinates": [[1, 2]] })).is_err());
    }

    #[test]
    fn counted_points_are_counted_one_by_one() {
        let shape = |kind: &str, at: Value, class: Option<&str>| {
            json!({ "type": "Feature", "geometry": { "type": kind, "coordinates": at },
                "properties": { "classification": class.map(|c| json!({ "name": c })) } })
        };
        let all = json!({ "type": "FeatureCollection", "features": [
            shape("MultiPoint", json!([[1, 1], [2, 2], [3, 3]]), Some("Tumor")),
            shape("Point", json!([4, 4]), Some("Tumor")),
            shape("Polygon", json!([[[0, 0], [9, 0], [9, 9], [0, 0]]]), None),
        ] });
        let counts: Vec<_> = super::class_counts(&all).into_iter().collect();
        assert_eq!(counts, [(String::new(), 1), ("Tumor".to_owned(), 4)]);
    }
}
