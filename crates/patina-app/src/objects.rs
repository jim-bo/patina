//! Built-in commands for annotations, drawing tools, undo and state reads.
//!
//! Everything here goes through the [`Registry`], so the menus, keyboard
//! shortcuts, the canvas tools, `--automation` scripts and MCP agents all
//! change annotations the same way and land in the same undo history and
//! action log. Argument-taking commands document their arguments as JSON
//! Schema; MCP clients read it as the tool's input schema.

use patina_api::{
    Annotation, Command, CommandResult, Key, Layer, Menu, Modifiers, PathClass, Registry, Shape,
    Tool, Value, Viewer, json,
};
use patina_core::Action as Permission;
use patina_core::explore::CellSet;
use patina_core::geojson;

/// `objects.add`: one annotation from a shape and its properties.
pub(crate) fn add(v: &mut dyn Viewer, args: &Value) -> Result<Value, String> {
    let shape = shape_arg(args)?;
    off_slide(v, &shape)?;
    let (author, created) = (v.actor(), v.now());
    let set = need_annotations(v)?;
    let mut a = Annotation::new(String::new(), shape);
    a.owner = Some(author.clone());
    a.author = Some(author);
    a.created = created;
    apply_props(&mut a, args, set.classes())?;
    if args["draft"].as_bool() == Some(true) {
        let by = a.author.clone();
        a.extra.insert(
            patina_core::pixel_classifier::DRAFT.into(),
            json!({ "by": by }),
        );
    }
    let id = set.add(a);
    if args["select"].as_bool().unwrap_or(true) {
        set.select(std::slice::from_ref(&id));
    }
    Ok(json!({ "id": id }))
}

fn need_annotations(v: &mut dyn Viewer) -> Result<&mut patina_api::Annotations, String> {
    v.annotations_mut()
        .ok_or_else(|| "no slide open".to_owned())
}

/// The ids among `ids` that are locked, and those that name nothing.
fn locked_and_missing(set: &patina_api::Annotations, ids: &[String]) -> (Vec<String>, Vec<String>) {
    let mut locked = Vec::new();
    let mut missing = Vec::new();
    for id in ids {
        match set.get(id) {
            Some(a) if a.locked => locked.push(id.clone()),
            Some(_) => {}
            None => missing.push(id.clone()),
        }
    }
    (locked, missing)
}

/// Why a locked annotation was left as it is.
fn is_locked(a: &patina_core::Annotation) -> String {
    let name = crate::annotate::display_name(a);
    format!("“{name}” is locked. Unlock it first.")
}

/// What a drag has just moved, for the message that offers Undo.
pub fn moved(set: &patina_api::Annotations) -> String {
    let n = set.selected().filter(|a| !a.locked).count();
    match set.primary() {
        Some(a) if n == 1 => format!("Moved \u{201c}{}\u{201d}", crate::annotate::display_name(a)),
        _ => format!("Moved {n} annotations"),
    }
}

/// What command `id` with `args` is about to do to counted points, where that
/// can be more or less than was meant. `picked` is the point picked by itself.
/// None where there is nothing to say.
pub fn change_to_points(
    set: &patina_api::Annotations,
    picked: Option<(String, usize)>,
    id: &str,
    args: &Value,
) -> Option<String> {
    let points = |id: &str| match &set.get(id)?.shape {
        patina_core::Shape::Points(p) => Some(p.len()),
        _ => None,
    };
    let one = |did: &str, of: &str| {
        let n = points(of).filter(|n| *n > 1)?;
        Some(format!(
            "{did} 1 of {} points",
            crate::annotate::thousands(n)
        ))
    };
    match id {
        "objects.set-class" => class_change(set, args),
        "objects.move-point" => one("Moved", args["id"].as_str()?),
        "objects.remove-point" => {
            let given = args["id"].as_str().map(str::to_owned);
            one("Removed", &given.or(picked.map(|p| p.0))?)
        }
        "edit.delete" => {
            if let Some((of, _)) = picked.filter(|_| args["ids"].is_null()) {
                return one("Removed", &of);
            }
            let named = |a: &&patina_core::Annotation| match args["ids"].as_array() {
                Some(ids) => ids.iter().any(|i| i.as_str() == Some(&a.id)),
                None => set.is_selected(&a.id),
            };
            let force = args["force"].as_bool().unwrap_or(false);
            let gone = set.all().iter().filter(named);
            let n: usize = gone
                .filter(|a| force || !a.locked)
                .filter_map(|a| points(&a.id))
                .sum();
            (n > 1).then(|| format!("Deleted {} points", crate::annotate::thousands(n)))
        }
        _ => None,
    }
}

/// What `objects.set-class` with `args` is about to do to counted points: one
/// press gives all of them another class. None where that is not so.
fn class_change(set: &patina_api::Annotations, args: &Value) -> Option<String> {
    let given = args["ids"].as_array();
    let to = args["class"].as_str().filter(|c| !c.is_empty());
    let named = |a: &patina_core::Annotation| match given {
        Some(ids) => ids.iter().any(|i| i.as_str() == Some(&a.id)),
        None => set.is_selected(&a.id),
    };
    let (mut n, mut from) = (0, std::collections::BTreeSet::new());
    for a in set.all() {
        if let patina_core::Shape::Points(p) = &a.shape
            && !a.locked
            && a.class.as_deref() != to
            && named(a)
        {
            n += p.len();
            from.insert(a.class.as_deref().unwrap_or("No class"));
        }
    }
    let to = to.unwrap_or("No class");
    let was = match from.len() {
        1 => format!(" from {}", from.first()?),
        _ => String::new(),
    };
    (n > 1).then(|| format!("{n} points changed{was} to {to}"))
}

/// Which of the annotations `locked` before Undo, or Redo with `again`, came
/// unlocked by it.
pub fn unlocked(set: &patina_api::Annotations, locked: &[String], again: bool) -> Option<String> {
    let open: Vec<_> = locked
        .iter()
        .filter_map(|id| set.get(id))
        .filter(|a| !a.locked)
        .collect();
    let back = if again { "Undo" } else { "Redo" };
    match open[..] {
        [] => None,
        [a] => Some(format!(
            "“{}” is no longer locked. {back} locks it again.",
            crate::annotate::display_name(a)
        )),
        _ => Some(format!(
            "{} annotations are no longer locked. {back} locks them again.",
            open.len()
        )),
    }
}

/// The reply of a change that skips locked annotations (N61): an error
/// when the request named nothing it could change, else the count with
/// what was left alone and why.
fn locked_reply(
    set: &patina_api::Annotations,
    count_key: &str,
    n: usize,
    locked: Vec<String>,
    missing: Vec<String>,
) -> Result<Value, String> {
    if n == 0 && !locked.is_empty() {
        return Err(match set.get(&locked[0]) {
            Some(a) if locked.len() == 1 => is_locked(a),
            _ => format!(
                "{} annotations are locked. Unlock them first.",
                locked.len()
            ),
        });
    }
    if n == 0 && !missing.is_empty() {
        return Err(format!("no annotation {}", missing.join(", ")));
    }
    let mut out = json!({ count_key: n });
    if !locked.is_empty() {
        out["locked"] = json!(locked);
    }
    if !missing.is_empty() {
        out["missing"] = json!(missing);
    }
    Ok(out)
}

/// Refuse a shape that lies wholly off the slide (N16): an agent's typo
/// or swapped units would otherwise add something nobody can see.
fn off_slide(v: &dyn Viewer, shape: &patina_core::annotation::Shape) -> Result<(), String> {
    let Some(l) = v.slide_info().and_then(|i| i.levels.first()) else {
        return Ok(());
    };
    let (w, h) = (l.width as f64, l.height as f64);
    let [x0, y0, x1, y1] = shape.bounds();
    if x1 < 0.0 || y1 < 0.0 || x0 > w || y0 > h {
        return Err(format!(
            "the shape ({x0:.0}, {y0:.0} to {x1:.0}, {y1:.0}) lies outside the slide, which is {w:.0} x {h:.0} pixels"
        ));
    }
    Ok(())
}

/// The selected annotations that are locked.
fn selected_locked(set: &patina_api::Annotations) -> Vec<String> {
    set.selected()
        .filter(|a| a.locked)
        .map(|a| a.id.clone())
        .collect()
}

/// The set of points `args` names, else the one with a point picked by itself,
/// and which point.
fn point_arg(args: &Value, v: &dyn Viewer) -> Result<(String, usize), String> {
    let picked = v.picked_point();
    let id = args["id"].as_str().map(str::to_owned);
    let index = args["point"].as_u64().map(|i| i as usize);
    match (id, index, picked) {
        (Some(id), Some(i), _) => Ok((id, i)),
        (None, None, Some(p)) => Ok(p),
        _ => Err("give the id of a set of points and which point".into()),
    }
}

/// Change the points of set `id`. With none left it is deleted.
fn edit_points(
    v: &mut dyn Viewer,
    id: &str,
    index: usize,
    label: &str,
    f: impl FnOnce(&mut Vec<patina_core::annotation::Pt>),
) -> Result<usize, String> {
    let set = need_annotations(v)?;
    let old = set.get(id).ok_or_else(|| format!("no annotation {id}"))?;
    let patina_core::Shape::Points(p) = &old.shape else {
        return Err(format!("{id} is not a set of points"));
    };
    if index >= p.len() {
        return Err(format!("it has {} points, counted from 0", p.len()));
    }
    if old.locked {
        return Err(is_locked(old));
    }
    let mut p = p.clone();
    f(&mut p);
    let left = p.len();
    if left == 0 {
        set.remove(&[id.to_owned()], false);
    } else {
        set.edit(id, label, |a| a.shape = patina_core::Shape::Points(p));
    }
    Ok(left)
}

fn remove_point(v: &mut dyn Viewer, id: &str, index: usize) -> Result<Value, String> {
    let picked = v.picked_point().is_some_and(|(of, _)| of == id);
    let left = edit_points(v, id, index, "Remove point", |p| {
        p.remove(index);
    })?;
    if picked && left > 0 {
        v.pick_point(Some(left));
    }
    Ok(json!({ "id": id, "removed": 1, "points": left }))
}

fn ids_arg(args: &Value, v: &dyn Viewer) -> Vec<String> {
    match args.get("ids").and_then(Value::as_array) {
        Some(a) => a
            .iter()
            .filter_map(|x| x.as_str().map(str::to_owned))
            .collect(),
        None => v
            .annotations()
            .map(|a| a.selected_ids().to_vec())
            .unwrap_or_default(),
    }
}

fn color_arg(v: &Value) -> Result<Option<[u8; 3]>, String> {
    if v.is_null() {
        return Ok(None);
    }
    if let Some(s) = v.as_str() {
        let s = s.trim_start_matches('#');
        if s.len() == 6
            && let Ok(n) = u32::from_str_radix(s, 16)
        {
            return Ok(Some([(n >> 16) as u8, (n >> 8) as u8, n as u8]));
        }
        return Err(format!("colour {s}: use \"#rrggbb\" or [r, g, b]"));
    }
    let a = v
        .as_array()
        .filter(|a| a.len() == 3)
        .ok_or("colour: use \"#rrggbb\" or [r, g, b]")?;
    let c = |i: usize| {
        a[i].as_u64()
            .map(|x| x.min(255) as u8)
            .ok_or("colour values are 0-255")
    };
    Ok(Some([c(0)?, c(1)?, c(2)?]))
}

fn box_arg(v: &Value, what: &str) -> Result<[f64; 4], String> {
    let a: Vec<f64> = v
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_f64).collect())
        .unwrap_or_default();
    if a.len() != 4 || a[2] <= 0.0 || a[3] <= 0.0 {
        return Err(format!("{what}: use [x, y, width, height] in slide pixels"));
    }
    Ok([a[0], a[1], a[2], a[3]])
}

/// The shape described by `args`: `rectangle`, `ellipse` (each
/// `[x, y, w, h]`) or a GeoJSON `geometry`.
pub fn shape_arg(args: &Value) -> Result<Shape, String> {
    if !args["rectangle"].is_null() {
        let [x, y, w, h] = box_arg(&args["rectangle"], "rectangle")?;
        return Ok(Shape::Rectangle { x, y, w, h });
    }
    if !args["ellipse"].is_null() {
        let [x, y, w, h] = box_arg(&args["ellipse"], "ellipse")?;
        return Ok(Shape::Ellipse { x, y, w, h });
    }
    if !args["geometry"].is_null() {
        return geojson::shape_from_geometry(&args["geometry"]);
    }
    Err("give a shape: geometry (GeoJSON), rectangle or ellipse".into())
}

/// Apply the optional property arguments shared by `objects.add` and
/// `objects.update`. Returns a class to add to the class list, if new.
fn apply_props(a: &mut Annotation, args: &Value, classes: &[PathClass]) -> Result<(), String> {
    if let Some(n) = args.get("name") {
        a.name = n.as_str().filter(|s| !s.is_empty()).map(str::to_owned);
    }
    if let Some(c) = args.get("class") {
        let c = c.as_str().filter(|s| !s.is_empty());
        if let Some(c) = c
            && !classes.iter().any(|k| k.name == c)
        {
            return Err(format!(
                "no class {c}; add it with objects.add-class or pick one of: {}",
                classes
                    .iter()
                    .map(|k| k.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        a.class = c.map(str::to_owned);
    }
    if let Some(c) = args.get("color") {
        a.color = color_arg(c)?;
    }
    if let Some(l) = args.get("locked").and_then(Value::as_bool) {
        a.locked = l;
    }
    if let Some(d) = args.get("description") {
        a.description = d.as_str().filter(|s| !s.is_empty()).map(str::to_owned);
    }
    if let Some(o) = args.get("owner") {
        a.owner = o.as_str().filter(|s| !s.is_empty()).map(str::to_owned);
    }
    if let Some(v) = args.get("visible").and_then(Value::as_bool) {
        a.visible = v;
    }
    Ok(())
}

/// Width and height of a slide in its pixels.
pub(crate) fn slide_size(i: &patina_core::SlideInfo) -> [f64; 2] {
    [i.width() as f64, i.height() as f64]
}

/// The annotations as GeoJSON with measurements, for reads.
pub fn features_json(v: &dyn Viewer, args: &Value) -> Value {
    let Some(set) = v.annotations() else {
        return json!({ "type": "FeatureCollection", "features": [] });
    };
    let mpp = v.slide_info().and_then(|i| i.microns_per_pixel);
    let size = v.slide_info().map(slide_size);
    let only: Option<Vec<String>> = args.get("ids").and_then(Value::as_array).map(|a| {
        a.iter()
            .filter_map(|x| x.as_str().map(str::to_owned))
            .collect()
    });
    let selected_only = args["selected_only"].as_bool().unwrap_or(false);
    let bbox: Option<Vec<f64>> = args["bbox"]
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_f64).collect())
        .filter(|b: &Vec<f64>| b.len() == 4);
    let features: Vec<Value> = set
        .all()
        .iter()
        .filter(|a| only.as_ref().is_none_or(|o| o.contains(&a.id)))
        .filter(|a| !selected_only || set.is_selected(&a.id))
        .filter(|a| {
            bbox.as_ref().is_none_or(|b| {
                let s = a.shape.bounds();
                s[0] <= b[2] && s[2] >= b[0] && s[1] <= b[3] && s[3] >= b[1]
            })
        })
        .map(|a| {
            let mut f = geojson::to_feature(a, set.classes());
            f["properties"]["patina"]["measurements"] = a.measurements(mpp, size);
            f["properties"]["patina"]["selected"] = set.is_selected(&a.id).into();
            f
        })
        .collect();
    json!({ "type": "FeatureCollection", "features": features })
}

const PROPS_SCHEMA: &str = r##"{
  "name": {"type": "string", "description": "Display name; empty clears it."},
  "class": {"type": "string", "description": "Classification, one of the class list (see objects.classes); empty clears it."},
  "color": {"description": "Own colour overriding the class colour: \"#rrggbb\" or [r, g, b]; null clears it."},
  "locked": {"type": "boolean", "description": "Locked annotations cannot be moved, edited or deleted with tools."},
  "description": {"type": "string", "description": "Free text; empty clears it."},
  "owner": {"type": "string", "description": "Who owns it (defaults to whoever adds it); empty clears it."},
  "visible": {"type": "boolean", "description": "Hidden annotations are kept but not drawn or picked."}
}"##;

const SHAPE_SCHEMA: &str = r#"{
  "geometry": {"type": "object", "description": "A GeoJSON geometry (Polygon, MultiPolygon, LineString, Point or MultiPoint) in level-0 slide pixels, y down."},
  "rectangle": {"type": "array", "items": {"type": "number"}, "minItems": 4, "maxItems": 4, "description": "[x, y, width, height] in level-0 slide pixels."},
  "ellipse": {"type": "array", "items": {"type": "number"}, "minItems": 4, "maxItems": 4, "description": "Bounding box [x, y, width, height] in level-0 slide pixels."}
}"#;

fn schema(parts: &[&str], extra: Value, required: &[&str]) -> Value {
    let mut props = serde_json::Map::new();
    for p in parts {
        let v: Value = serde_json::from_str(p).expect("schema literal");
        props.extend(v.as_object().expect("schema object").clone());
    }
    if let Some(e) = extra.as_object() {
        props.extend(e.clone());
    }
    json!({ "type": "object", "properties": props, "required": required })
}

const IDS: &str = r#"{"ids": {"type": "array", "items": {"type": "string"}, "description": "Annotation ids; defaults to the selection."}}"#;

/// The objects, edit, tools and state commands.
pub fn register(r: &mut Registry) {
    crate::layer_info::register(r);
    let none = Modifiers::NONE;
    let cmd = Modifiers::COMMAND;
    let shift = Modifiers::SHIFT;

    // ---- File ----
    r.add(
        Command::with_args(
            "file.open-path",
            "Open slide by path or URL",
            Menu::File,
            json!({"type": "object", "properties": {"target": {"type": "string", "description": "A slide file path or a patina-server slide URL."}}, "required": ["target"]}),
            |v, args| {
                let t = args["target"].as_str().ok_or("target is required")?;
                v.open(t)?;
                Ok(v.state_json())
            },
        )
        .hidden()
        .describe("Open a slide file (SVS, NDPI, MRXS, OME-TIFF, DICOM...) or a patina-server URL."),
    );
    r.add(
        Command::with_args(
            "file.import-annotations",
            "Import annotations…",
            Menu::File,
            json!({"type": "object", "properties": {
                "path": {"type": "string", "description": "A GeoJSON file (QuPath's format). Without it, a file dialog opens."}
            }}),
            |v, args| match args["path"].as_str() {
                None => {
                    v.request_import();
                    Ok(Value::Null)
                }
                Some(p) => {
                    let text = read_file(p)?;
                    import_text(v, &text, &format!("Import {p}"))
                }
            },
        )
        .needs_slide()
        .describe("Import annotations from a QuPath-compatible GeoJSON file."),
    );
    r.add(
        Command::with_args(
            "file.export-annotations",
            "Export annotations…",
            Menu::File,
            json!({"type": "object", "properties": {
                "path": {"type": "string", "description": "Where to write GeoJSON. Without it, a file dialog opens."},
                "selected_only": {"type": "boolean", "description": "Export only the selection."}
            }}),
            |v, args| match args["path"].as_str() {
                None => {
                    v.request_export();
                    Ok(Value::Null)
                }
                Some(p) => {
                    let set = need_annotations(v)?;
                    let fc = if args["selected_only"].as_bool().unwrap_or(false) {
                        geojson::to_feature_collection(set.selected(), set.classes())
                    } else {
                        geojson::export(set)
                    };
                    let n = fc["features"].as_array().map_or(0, Vec::len);
                    write_file(p, &serde_json::to_string_pretty(&fc).expect("json"))?;
                    Ok(json!({ "path": p, "count": n }))
                }
            },
        )
        .needs_slide()
        .describe("Export annotations as QuPath-compatible GeoJSON."),
    );

    // ---- Edit ----
    // Undo above Redo, as in every Mac app. Shortcuts are matched most
    // specific first, so Cmd+Shift+Z still goes to Redo.
    r.add(
        Command::with_args(
            "edit.undo",
            "Undo",
            Menu::Edit,
            json!({"type": "object"}),
            |v, _| Ok(v.undo()?.map_or(Value::Null, |l| json!({ "undone": l }))),
        )
        .shortcut(cmd, Key::Z)
        .describe("Undo the last change, whoever made it (person, script or agent): to annotations, gates, phenotypes, populations, channel and brightness settings, or the open project's tags, datasets, values, names and slides. The state's undo names it."),
    );
    r.add(
        Command::with_args(
            "edit.redo",
            "Redo",
            Menu::Edit,
            json!({"type": "object"}),
            |v, _| Ok(v.redo()?.map_or(Value::Null, |l| json!({ "redone": l }))),
        )
        .shortcut(cmd | shift, Key::Z)
        .shortcut(cmd, Key::Y)
        .describe("Redo the last undone change."),
    );
    // Cut, Copy and Paste act on the selected annotations. In a text field
    // the same keys edit the text instead (the Mac menu bar hands them
    // back to the field; elsewhere egui takes them first).
    r.add(
        Command::with_args("edit.cut", "Cut", Menu::Edit, json!({"type": "object"}), |v, _| {
            let set = need_annotations(v)?;
            let ids = set.selected_ids().to_vec();
            if ids.is_empty() {
                return Err("select annotations to cut".into());
            }
            let fc = geojson::to_feature_collection(set.selected(), set.classes());
            let (locked, missing) = locked_and_missing(set, &ids);
            let n = set.remove(&ids, false);
            let reply = locked_reply(set, "cut", n, locked, missing);
            v.copy_text(fc.to_string());
            reply
        })
        .shortcut(cmd, Key::X)
        .needs_slide()
        .requires(Permission::Annotate)
        .describe("Cut the selected annotations: copy them to the clipboard as GeoJSON and delete them (locked ones are copied but kept)."),
    );
    r.add(
        Command::new("edit.copy", "Copy", Menu::Edit, |v| {
            let Some(set) = v.annotations() else { return };
            if set.selected_ids().is_empty() {
                v.notify("Select annotations to copy".into());
                return;
            }
            let fc = geojson::to_feature_collection(set.selected(), set.classes());
            v.copy_text(fc.to_string());
        })
        .shortcut(cmd, Key::C)
        .needs_slide()
        .describe("Copy the selected annotations to the clipboard as GeoJSON."),
    );
    r.add(
        Command::with_args("edit.paste", "Paste", Menu::Edit, json!({"type": "object"}), |v, _| {
            let text = v
                .clipboard_text()
                .filter(|t| t.trim_start().starts_with(['{', '[']))
                .ok_or("nothing to paste: the clipboard holds no annotations (GeoJSON)")?;
            import_text(v, &text, "Paste")
        })
        .shortcut(cmd, Key::V)
        .needs_slide()
        .requires(Permission::Annotate)
        .describe("Paste annotations (GeoJSON) from the clipboard onto the open slide. Ids already present get new ids."),
    );
    r.add(
        Command::with_args(
            "edit.delete",
            "Delete selected",
            Menu::Edit,
            schema(&[IDS], json!({"force": {"type": "boolean", "description": "Also delete locked annotations."}}), &[]),
            |v, args| {
                if args["ids"].is_null()
                    && let Some((id, index)) = v.picked_point()
                {
                    return remove_point(v, &id, index);
                }
                // Delete pressed twice for one point.
                if args["ids"].is_null() && v.picked_point_went() {
                    v.notify("One point was removed. Pick another to remove it too. To delete the whole set, select it again first".into());
                    return Ok(json!({ "deleted": 0 }));
                }
                let ids = ids_arg(args, v);
                let force = args["force"].as_bool().unwrap_or(false);
                let set = need_annotations(v)?;
                let (locked, missing) = locked_and_missing(set, &ids);
                let locked = if force { Vec::new() } else { locked };
                let n = set.remove(&ids, force);
                let left = locked.len();
                let reply = locked_reply(set, "deleted", n, locked, missing);
                if left > 0 && n > 0 {
                    v.notify(format!("{left} locked annotation(s) not deleted"));
                }
                reply
            },
        )
        .shortcut(none, Key::Delete)
        .shortcut(none, Key::Backspace)
        .needs_slide()
        .requires(Permission::Annotate)
        .describe("Delete annotations (the selection by default). Locked ones are kept unless force is set. With no ids, while one point of a set of points is picked by itself, only that point goes."),
    );
    r.add(
        Command::new(
            "edit.select-all",
            "Select all annotations",
            Menu::Edit,
            |v| {
                if let Some(s) = v.annotations_mut() {
                    s.select_all();
                }
                v.pick_point(None);
            },
        )
        .shortcut(cmd, Key::A)
        .needs_slide()
        .describe("Select every annotation."),
    );
    r.add(
        Command::new(
            "edit.escape",
            "Cancel",
            Menu::Edit,
            |v| {
                if v.cancel_drawing() {
                    return;
                }
                if v.tool() != Tool::Move {
                    v.set_tool(Tool::Move);
                    return;
                }
                if let Some(s) = v.annotations_mut() {
                    s.clear_selection();
                }
                let picked = |d: &patina_core::Detections| d.selected().is_some() || d.cell_selection().count() > 0;
                if v.detections().is_some_and(picked)
                    && let Some(d) = v.detections_mut()
                {
                    d.select(None);
                    d.set_cell_selection(CellSet::new(d.len()));
                }
            },
        )
        .shortcut(none, Key::Escape)
        .hidden()
        .describe("Step back once: end the shape being drawn, where an outline with corners enough is kept; with none, put the drawing tool down; with the Move tool in hand, clear the selection, of annotations and of cells."),
    );

    // ---- Tools ----
    for (tool, label, key, desc) in [
        (
            Tool::Move,
            "Move",
            Key::M,
            "Move tool: pan, click to select, drag a selected annotation to move it, drag its vertices to edit.",
        ),
        (
            Tool::Rectangle,
            "Rectangle",
            Key::R,
            "Rectangle tool: drag a box.",
        ),
        (
            Tool::Ellipse,
            "Ellipse",
            Key::O,
            "Ellipse tool: drag a box to fit an ellipse in.",
        ),
        (
            Tool::Line,
            "Line",
            Key::L,
            "Line tool: drag a straight line.",
        ),
        (
            Tool::Polygon,
            "Polygon",
            Key::P,
            "Polygon tool: click vertices, then double-click, press Enter or click the first vertex to close; or drag freehand. Stopping closes it too, and Undo takes back the last vertex.",
        ),
        (
            Tool::Polyline,
            "Polyline",
            Key::V,
            "Polyline tool: click vertices and double-click to finish, or drag freehand.",
        ),
        (
            Tool::Brush,
            "Brush",
            Key::B,
            "Brush tool: paint an area; the brush scales with zoom. Hold Alt to erase. Starting inside the selected area adds to it.",
        ),
        (
            Tool::Wand,
            "Wand",
            Key::W,
            "Wand tool: like the brush, but grows into nearby pixels of similar colour so it snaps to tissue edges. Hold Alt to erase.",
        ),
        (
            Tool::Points,
            "Points",
            Key::Period,
            "Points tool: click to add points, such as cell counts.",
        ),
    ] {
        let c = Command::new(tool.command_id(), label, Menu::Annotate, move |v| {
            v.set_tool(tool)
        })
        .shortcut(none, key)
        .describe(desc);
        // Drawing needs the right to annotate on a server project.
        r.add(if tool == Tool::Move {
            c
        } else {
            c.requires(Permission::Annotate)
        });
    }

    r.add(
        Command::new(
            "tools.selection-mode",
            "Selection mode",
            Menu::Annotate,
            |v| {
                let on = !v.selection_mode();
                v.set_selection_mode(on);
            },
        )
        .shortcut(none, Key::S)
        .describe("Turn selection mode on or off: the rectangle, ellipse, polygon, brush and wand tools select the annotations whose centre lies inside the shape, and line tools select what they cross, instead of drawing."),
    );

    // ---- View ----
    for (id, label, layer, key, desc) in [
        (
            "view.annotation-panel",
            "Annotation panel",
            Layer::AnnotationPanel,
            Some((shift, Key::A)),
            "Show or hide the layers panel: a card per layer with its legend, and the annotations drawn here.",
        ),
        (
            "view.annotations",
            "Show annotations",
            Layer::Annotations,
            None,
            "Show or hide annotations on the slide.",
        ),
        (
            "view.notes",
            "Show agent notes",
            Layer::Notes,
            None,
            "Show or hide agent notes' pins and outlines and the agent's focus box on the slide.",
        ),
        (
            "view.fill-annotations",
            "Fill annotations",
            Layer::AnnotationFill,
            Some((none, Key::F)),
            "Fill annotations with a translucent colour.",
        ),
        (
            "view.annotation-names",
            "Show names",
            Layer::AnnotationNames,
            Some((none, Key::N)),
            "Show annotation names on the slide.",
        ),
    ] {
        let mut c = Command::new(id, label, Menu::View, move |v| {
            let on = v.layer_visible(layer);
            v.set_layer_visible(layer, !on);
        })
        .describe(desc);
        if let Some((m, k)) = key {
            c = c.shortcut(m, k);
        }
        r.add(c);
    }
    r.add(
        Command::with_args(
            "view.qc-outlines",
            "Show slide QC outlines",
            Menu::View,
            json!({"type": "object", "properties": {
                "on": {"type": "boolean", "description": "On or off. Without it, the other way round."}
            }}),
            |v, args| {
                let on = args["on"].as_bool().unwrap_or(!v.layer_visible(Layer::QcOutlines));
                v.set_layer_visible(Layer::QcOutlines, on);
                Ok(json!({ "on": on }))
            },
        )
        .describe("Show or hide what slide QC outlined: the tissue, pieces too small to measure, and areas out of focus, folded or marked with pen. Off at first in a project you can only look at. Hiding the background works either way."),
    );
    people_commands(r);
    differences_commands(r);
    for (id, label, layer, desc) in [
        (
            "view.qc-blackout",
            "Hide background",
            Layer::Blackout,
            "Cover everything outside the tissue, on a slide that slide QC has read: in white on a brightfield slide, in black on a fluorescence slide. view.qc-fill switches the colour. Tissue is every annotation of class Tissue, so one drawn by hand brings back what QC missed; pale tissue such as fat can be missed. Only the view changes: the slide file, copies and exports keep every pixel. It does not remove patient details. Stays on for the next slides that QC has read.",
        ),
        (
            "view.qc-blackout-flagged",
            "Hide flagged areas too",
            Layer::BlackoutFlagged,
            "With the background hidden, also cover what slide QC outlined as out of focus, fold or pen, in grey so that it doesn't look like empty glass. Those outlines are often wrong or missing. Turning this on turns view.qc-blackout on.",
        ),
    ] {
        r.add(
            Command::with_args(
                id,
                label,
                Menu::View,
                json!({"type": "object", "properties": {
                    "on": {"type": "boolean", "description": "On or off. Without it, the other way round."}
                }}),
                move |v, args| {
                    let on = args["on"].as_bool().unwrap_or(!v.layer_visible(layer));
                    if on {
                        needs_qc(v)?;
                    }
                    v.set_layer_visible(layer, on);
                    if on {
                        v.set_layer_visible(Layer::Blackout, true);
                    }
                    Ok(json!({
                        "background": v.layer_visible(Layer::Blackout),
                        "flagged": v.layer_visible(Layer::BlackoutFlagged),
                        "fill": v.background_fill().name(),
                    }))
                },
            )
            .needs_slide()
            .describe(desc),
        );
    }
    r.add(
        Command::with_args(
            "view.qc-fill",
            "Switch background between white and black",
            Menu::View,
            json!({"type": "object", "properties": {
                "colour": {"type": "string", "enum": ["white", "black"], "description": "Without it, the other one."}
            }}),
            |v, args| {
                use patina_api::BackgroundFill;
                needs_qc(v)?;
                let fill = match args["colour"].as_str() {
                    None => v.background_fill().other(),
                    Some("white") => BackgroundFill::White,
                    Some("black") => BackgroundFill::Black,
                    Some(_) => return Err("colour must be white or black".into()),
                };
                v.set_background_fill(fill);
                v.set_layer_visible(Layer::Blackout, true);
                Ok(json!({ "background": true, "fill": fill.name() }))
            },
        )
        .needs_slide()
        .describe("What covers the hidden background: white or black. It starts as white on a brightfield slide and black on a fluorescence slide; a switch is kept for slides of that kind until the window closes. Turns view.qc-blackout on."),
    );
    r.add(
        Command::with_args(
            "view.set",
            "Set view",
            Menu::View,
            json!({"type": "object", "properties": {
                "region": {"type": "array", "items": {"type": "number"}, "minItems": 4, "maxItems": 4, "description": "[x0, y0, x1, y1] in level-0 slide pixels: fit this region in the canvas."},
                "center": {"type": "array", "items": {"type": "number"}, "minItems": 2, "maxItems": 2, "description": "[x, y] slide pixel to centre on."},
                "zoom": {"type": "number", "description": "Screen points per level-0 pixel (1 = full resolution on a 1x display)."},
                "annotation": {"type": "string", "description": "An annotation id to centre and fit."},
                "look_at": {"type": "string", "description": "An annotation id to centre on without changing the zoom."}
            }}),
            |v, args| {
                let mut vp = v.viewport().ok_or("no slide open")?;
                let canvas = v.canvas();
                let mut region = args["region"]
                    .as_array()
                    .map(|a| a.iter().filter_map(Value::as_f64).collect::<Vec<_>>())
                    .filter(|r| r.len() == 4);
                if let Some(id) = args["annotation"].as_str() {
                    let a = v
                        .annotations()
                        .and_then(|s| s.get(id))
                        .ok_or_else(|| format!("no annotation {id}"))?;
                    let b = a.shape.bounds();
                    // A little margin around it.
                    let m = ((b[2] - b[0]).max(b[3] - b[1]) * 0.15).max(20.0);
                    region = Some(vec![b[0] - m, b[1] - m, b[2] + m, b[3] + m]);
                }
                if let Some(r) = region {
                    let (w, h) = ((r[2] - r[0]).abs().max(1.0), (r[3] - r[1]).abs().max(1.0));
                    let clear = v.clear_canvas();
                    vp.zoom = (clear.width() / w).min(clear.height() / h);
                    let mid = patina_core::Vec2::new((r[0] + r[2]) / 2.0, (r[1] + r[3]) / 2.0);
                    vp.look_at(mid, canvas, clear);
                }
                if let Some(id) = args["look_at"].as_str() {
                    let a = v
                        .annotations()
                        .and_then(|s| s.get(id))
                        .ok_or_else(|| format!("no annotation {id}"))?;
                    let b = a.shape.bounds();
                    let mid = patina_core::Vec2::new((b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0);
                    vp.look_at(mid, canvas, v.clear_canvas());
                }
                if let Some(c) = args["center"].as_array().filter(|c| c.len() == 2) {
                    let x = c[0].as_f64().ok_or("center x")?;
                    let y = c[1].as_f64().ok_or("center y")?;
                    vp.center = patina_core::Vec2::new(x, y);
                }
                if let Some(z) = args["zoom"].as_f64() {
                    if z <= 0.0 {
                        return Err("zoom must be positive".into());
                    }
                    vp.zoom = z;
                }
                v.set_viewport(vp);
                let vp = v.viewport().expect("slide");
                let r = vp.visible_slide_rect(canvas);
                Ok(json!({
                    "center": [vp.center.x, vp.center.y],
                    "zoom": vp.zoom,
                    "visible_rect": [r.min.x, r.min.y, r.max.x, r.max.y],
                }))
            },
        )
        .hidden()
        .needs_slide()
        .describe("Move the view: fit a slide region or an annotation, or set the centre and zoom."),
    );

    r.add(
        Command::with_args(
            "view.insets",
            "Set covered edges",
            Menu::View,
            json!({"type": "object", "properties": {
                "left": {"type": "number", "minimum": 0},
                "top": {"type": "number", "minimum": 0},
                "right": {"type": "number", "minimum": 0},
                "bottom": {"type": "number", "minimum": 0}
            }}),
            |v, args| {
                let side = |k: &str| match &args[k] {
                    Value::Null => Ok(0.0),
                    x => x
                        .as_f64()
                        .filter(|x| *x >= 0.0)
                        .ok_or_else(|| format!("{k} must be a number of screen points, 0 or more")),
                };
                v.set_insets([side("left")?, side("top")?, side("right")?, side("bottom")?]);
                Ok(Value::Null)
            },
        )
        .hidden()
        .describe("Say how much of the canvas's edges a page's own panels cover, in screen points (CSS pixels in a browser); sides left out are 0. Fitting the slide, going to an annotation, region or cell, the compare panes, the overview map and the scale bar then use the uncovered part. Kept for this window until set again."),
    );

    r.add(
        Command::with_args(
            "view.scroll",
            "Scrolling over a slide",
            Menu::View,
            json!({"type": "object", "properties": {
                "does": {"type": "string", "enum": ["auto", "zoom", "move"], "description": "auto (the default): a mouse wheel zooms and a trackpad moves the slide"}
            }, "required": ["does"]}),
            |v, args| {
                v.set_slide_scroll(match args["does"].as_str() {
                    Some("auto") => None,
                    Some("zoom") => Some(patina_api::SlideScroll::Zoom),
                    Some("move") => Some(patina_api::SlideScroll::Move),
                    _ => return Err("does must be auto, zoom or move".into()),
                });
                Ok(Value::Null)
            },
        )
        .hidden()
        .describe("What scrolling does over a slide: zoom at the pointer, or move the slide. Pinching, and scrolling with Ctrl or Cmd held, always zoom. Kept for this window until set again."),
    );

    // ---- Objects ----
    r.add(
        Command::with_args(
            "objects.add",
            "Add annotation",
            Menu::Annotate,
            schema(
                &[SHAPE_SCHEMA, PROPS_SCHEMA],
                json!({"select": {"type": "boolean", "description": "Select the new annotation (default true)."},
                    "draft": {"type": "boolean", "description": "Mark it as a draft for a person to check, drawn dashed: classifiers do not learn from it until a person approves it."}}),
                &[],
            ),
            add,
        )
        .hidden()
        .needs_slide()
        .requires(Permission::Annotate)
        .describe("Add an annotation from a GeoJSON geometry, a rectangle or an ellipse, with optional name, class, colour, lock and description. Returns its id."),
    );
    r.add(
        Command::with_args(
            "objects.update",
            "Update annotation",
            Menu::Annotate,
            schema(
                &[SHAPE_SCHEMA, PROPS_SCHEMA],
                json!({"id": {"type": "string", "description": "The annotation to change."}}),
                &["id"],
            ),
            |v, args| {
                let id = args["id"].as_str().ok_or("id is required")?.to_owned();
                let has_shape = ["geometry", "rectangle", "ellipse"]
                    .iter()
                    .any(|k| !args[*k].is_null());
                let shape = if has_shape {
                    Some(shape_arg(args)?)
                } else {
                    None
                };
                if let Some(s) = &shape {
                    off_slide(v, s)?;
                }
                let set = need_annotations(v)?;
                let old = set.get(&id).ok_or_else(|| format!("no annotation {id}"))?;
                if old.locked && shape.is_some() && args["locked"].as_bool() != Some(false) {
                    return Err(is_locked(old));
                }
                let mut new = old.clone();
                apply_props(&mut new, args, set.classes())?;
                if old.locked && new.class != old.class && args["locked"].as_bool() != Some(false) {
                    return Err(is_locked(old));
                }
                if let Some(s) = shape {
                    new.shape = s;
                }
                set.edit(&id, "Edit annotation", |a| *a = new);
                Ok(json!({ "id": id, "revision": set.get(&id).map(|a| a.revision) }))
            },
        )
        .hidden()
        .needs_slide()
        .requires(Permission::Annotate)
        .describe("Change an annotation's shape, name, class, colour, lock or description."),
    );
    r.add(
        Command::with_args(
            "objects.settle-conflicts",
            "Mark conflicts settled",
            Menu::Annotate,
            schema(&[IDS], json!({}), &[]),
            |v, args| {
                let set = need_annotations(v)?;
                let marked = |a: &patina_core::Annotation| a.extra.get(geojson::CONFLICT).cloned();
                let given: Option<Vec<String>> = args
                    .get("ids")
                    .and_then(Value::as_array)
                    .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_owned)).collect());
                let mut ids = match given {
                    Some(ids) => ids,
                    None if set.selected_ids().is_empty() => set
                        .all()
                        .iter()
                        .filter(|a| marked(a).is_some())
                        .map(|a| a.id.clone())
                        .collect(),
                    None => set.selected_ids().to_vec(),
                };
                // Each side's other version is settled with it.
                let partners: Vec<String> = set
                    .all()
                    .iter()
                    .filter_map(|a| {
                        let with = marked(a)?["with"].as_str().map(str::to_owned);
                        if ids.contains(&a.id) {
                            with
                        } else if with.as_ref().is_some_and(|w| ids.contains(w)) {
                            Some(a.id.clone())
                        } else {
                            None
                        }
                    })
                    .collect();
                ids.extend(partners);
                let n = set.unmark(&ids, geojson::CONFLICT);
                Ok(json!({ "settled": n, "conflicts": geojson::conflicts(set) }))
            },
        )
        .needs_slide()
        .requires(Permission::Annotate)
        .describe("Keep both versions of shapes changed in two places at once and drop their conflict mark (the given ids and their other versions; by default the selection, or every conflict when nothing is selected). To keep only one version, delete the other instead."),
    );
    r.add(
        Command::with_args(
            "objects.select",
            "Select annotations",
            Menu::Annotate,
            json!({"type": "object", "properties": {
                "ids": {"type": "array", "items": {"type": "string"}, "description": "Ids to select; empty clears the selection."},
                "toggle": {"type": "boolean", "description": "Add or remove these from the current selection instead of replacing it."},
                "point": {"type": "integer", "minimum": 0, "description": "Of one set of points, also pick this point by itself, counted from 0: edit.delete then removes only it."}
            }, "required": ["ids"]}),
            |v, args| {
                let ids = ids_arg(args, v);
                let set = need_annotations(v)?;
                if args["toggle"].as_bool().unwrap_or(false) {
                    for id in &ids {
                        set.toggle_selected(id);
                    }
                } else {
                    set.select(&ids);
                }
                let selected = json!({ "selected": set.selected_ids() });
                v.pick_point(args["point"].as_u64().map(|i| i as usize));
                Ok(selected)
            },
        )
        .hidden()
        .needs_slide()
        .describe("Select annotations by id."),
    );
    r.add(
        Command::with_args(
            "objects.select-in",
            "Select annotations in a shape",
            Menu::Annotate,
            schema(
                &[SHAPE_SCHEMA],
                json!({"toggle": {"type": "boolean", "description": "Add or remove these from the current selection instead of replacing it."}}),
                &[],
            ),
            |v, args| {
                let shape = shape_arg(args)?;
                let toggle = args["toggle"].as_bool().unwrap_or(false);
                let set = need_annotations(v)?;
                let ids = set.ids_in(&shape);
                if toggle {
                    for id in &ids {
                        set.toggle_selected(id);
                    }
                } else {
                    set.select(&ids);
                }
                let selected = set.selected_ids().to_vec();
                // Brushing on the slide (Explore): an area also selects the
                // cells inside it, shared with the plots and the table.
                let mut cells = Value::Null;
                if let Some(d) = v.detections_mut()
                    && !d.is_empty()
                    && let Some(inside) = crate::explore::cells_in_shape(d, &shape)
                {
                    let mut cur = d.cell_selection().clone();
                    let op = if toggle {
                        patina_core::explore::SetOp::Add
                    } else {
                        patina_core::explore::SetOp::Set
                    };
                    cur.apply(&inside, op);
                    cells = json!(cur.count());
                    d.set_cell_selection(cur);
                }
                Ok(json!({ "selected": selected, "cells": cells }))
            },
        )
        .hidden()
        .needs_slide()
        .describe("Select the visible annotations whose centre lies inside an area (or that a line crosses), as selection mode does with the drawing tools. An area also selects the cells inside it (Explore); toggle adds them."),
    );
    r.add(
        Command::with_args(
            "objects.wand",
            "Wand annotation",
            Menu::Annotate,
            schema(
                &[PROPS_SCHEMA],
                json!({
                    "x": {"type": "number", "description": "Seed point x, level-0 slide pixels."},
                    "y": {"type": "number", "description": "Seed point y, level-0 slide pixels."},
                    "radius": {"type": "number", "description": "Grow within this many level-0 pixels of the seed (default 100)."},
                    "sensitivity": {"type": "number", "description": "Colour tolerance in multiples of the local colour spread (default: the app's wand setting, 2)."},
                    "add": {"type": "boolean", "description": "Add the region as an annotation (default true); false only returns the geometry."}
                }),
                &["x", "y"],
            ),
            |v, args| {
                let num = |k: &str| args[k].as_f64();
                let (x, y) = (num("x").ok_or("x is required")?, num("y").ok_or("y is required")?);
                let radius = num("radius").unwrap_or(100.0);
                if radius.is_nan() || radius <= 0.0 {
                    return Err("radius must be positive".into());
                }
                let geometry = v.wand(x, y, radius, num("sensitivity"))?;
                if !args["add"].as_bool().unwrap_or(true) {
                    return Ok(json!({ "geometry": geometry }));
                }
                let shape = shape_arg(&json!({ "geometry": geometry }))?;
                let (author, created) = (v.actor(), v.now());
                let set = need_annotations(v)?;
                let mut a = Annotation::new(String::new(), shape);
                a.owner = Some(author.clone());
                a.author = Some(author);
                a.created = created;
                apply_props(&mut a, args, set.classes())?;
                let id = set.add(a);
                set.select(std::slice::from_ref(&id));
                Ok(json!({ "id": id, "geometry": geometry }))
            },
        )
        .hidden()
        .needs_slide()
        .requires(Permission::Annotate)
        .describe("Grow a wand region from a seed point, using the displayed colours, and add it as an annotation (as the wand tool does with one click). Returns its id and geometry."),
    );
    r.add(
        Command::new(
            "objects.properties",
            "Set properties…",
            Menu::Annotate,
            |v| v.request_properties(),
        )
        .shortcut(none, Key::Enter)
        .needs_slide()
        .describe("Edit the selected annotation's name, class, colour, lock and description."),
    );
    r.add(
        Command::with_args(
            "objects.set-class",
            "Set class of selected",
            Menu::Annotate,
            schema(
                &[IDS],
                json!({"class": {"type": "string", "description": "Class name; empty clears it."}}),
                &["class"],
            ),
            |v, args| {
                let ids = ids_arg(args, v);
                let set = need_annotations(v)?;
                let class = args["class"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
                if let Some(c) = &class
                    && set.class(c).is_none()
                {
                    return Err(format!("no class {c}"));
                }
                let (locked, missing) = locked_and_missing(set, &ids);
                let n = if ids.len() > locked.len() + missing.len() {
                    set.change("Set class", |items, _| {
                        let mut n = 0;
                        for a in items
                            .iter_mut()
                            .filter(|a| ids.contains(&a.id) && !a.locked)
                        {
                            a.class = class.clone();
                            n += 1;
                        }
                        n
                    })
                } else {
                    0
                };
                let left = locked.len();
                let reply = locked_reply(set, "changed", n, locked, missing);
                if left > 0 && n > 0 {
                    v.notify(format!("{left} locked annotation(s) not changed"));
                }
                reply
            },
        )
        .hidden()
        .needs_slide()
        .requires(Permission::Annotate)
        .describe("Set the classification of annotations (the selection by default). Locked ones stay as they are."),
    );
    for (id, label, lock) in [
        ("objects.lock", "Lock selected", true),
        ("objects.unlock", "Unlock selected", false),
    ] {
        r.add(
            Command::with_args(
                id,
                label,
                Menu::Annotate,
                schema(&[IDS], json!({}), &[]),
                move |v, args| {
                    let ids = ids_arg(args, v);
                    let set = need_annotations(v)?;
                    let n = set.change(label, |items, _| {
                        let mut n = 0;
                        for a in items.iter_mut().filter(|a| ids.contains(&a.id)) {
                            a.locked = lock;
                            n += 1;
                        }
                        n
                    });
                    Ok(json!({ "changed": n }))
                },
            )
            .needs_slide()
            .describe(if lock {
                "Lock annotations (the selection by default) so tools cannot move or delete them."
            } else {
                "Unlock annotations (the selection by default)."
            }),
        );
    }
    r.add(
        Command::with_args(
            "objects.translate",
            "Move annotations",
            Menu::Annotate,
            schema(&[IDS], json!({
                "dx": {"type": "number", "description": "Slide pixels right."},
                "dy": {"type": "number", "description": "Slide pixels down."}
            }), &["dx", "dy"]),
            |v, args| {
                let ids = ids_arg(args, v);
                let dx = args["dx"].as_f64().ok_or("dx is required")?;
                let dy = args["dy"].as_f64().ok_or("dy is required")?;
                let set = need_annotations(v)?;
                let (locked, missing) = locked_and_missing(set, &ids);
                let n = ids.len() - locked.len() - missing.len();
                if n > 0 {
                    set.change("Move", |items, _| {
                        for a in items.iter_mut().filter(|a| ids.contains(&a.id) && !a.locked) {
                            a.shape.translate(dx, dy);
                        }
                    });
                }
                locked_reply(set, "moved", n, locked, missing)
            },
        )
        .hidden()
        .needs_slide()
        .requires(Permission::Annotate)
        .describe("Move annotations (the selection by default) by dx, dy slide pixels. Locked ones stay put."),
    );
    r.add(
        Command::with_args(
            "objects.move-point",
            "Move one point",
            Menu::Annotate,
            json!({"type": "object", "properties": {
                "id": {"type": "string", "description": "The set of points."},
                "point": {"type": "integer", "minimum": 0, "description": "Which of its points, counted from 0."},
                "to": {"type": "array", "items": {"type": "number"}, "minItems": 2, "maxItems": 2, "description": "[x, y] in level-0 slide pixels."}
            }, "required": ["id", "point", "to"]}),
            |v, args| {
                let (id, index) = point_arg(args, v)?;
                let at = |i: usize| args["to"][i].as_f64().ok_or("to must be [x, y]");
                let to = [at(0)?, at(1)?];
                off_slide(v, &patina_core::Shape::Points(vec![to]))?;
                let n = edit_points(v, &id, index, "Move point", |p| p[index] = to)?;
                v.pick_point(Some(index));
                Ok(json!({ "id": id, "points": n }))
            },
        )
        .hidden()
        .needs_slide()
        .requires(Permission::Annotate)
        .describe("Move one point of a set of points; the others stay."),
    );
    r.add(
        Command::with_args(
            "objects.remove-point",
            "Remove one point",
            Menu::Annotate,
            json!({"type": "object", "properties": {
                "id": {"type": "string", "description": "The set of points; by default the one with a point picked by itself."},
                "point": {"type": "integer", "minimum": 0, "description": "Which of its points, counted from 0."}
            }}),
            |v, args| {
                let (id, index) = point_arg(args, v)?;
                remove_point(v, &id, index)
            },
        )
        .hidden()
        .needs_slide()
        .requires(Permission::Annotate)
        .describe("Remove one point of a set of points; the others stay. The last one takes the set with it."),
    );
    r.add(
        Command::with_args(
            "objects.merge",
            "Merge selected",
            Menu::Annotate,
            json!({"type": "object"}),
            |v, _| {
                let id = need_annotations(v)?.merge_selected()?;
                Ok(json!({ "id": id }))
            },
        )
        .needs_slide()
        .requires(Permission::Annotate)
        .describe("Merge the selected area annotations into one."),
    );
    r.add(
        Command::with_args(
            "objects.subtract",
            "Subtract from first selected",
            Menu::Annotate,
            json!({"type": "object"}),
            |v, _| {
                let id = need_annotations(v)?.subtract_selected()?;
                Ok(json!({ "id": id }))
            },
        )
        .needs_slide()
        .requires(Permission::Annotate)
        .describe("Cut the other selected areas out of the first selected one."),
    );
    r.add(
        Command::with_args(
            "objects.fill-holes",
            "Fill holes",
            Menu::Annotate,
            json!({"type": "object"}),
            |v, _| {
                let set = need_annotations(v)?;
                let locked = selected_locked(set);
                let n = set.fill_holes_selected();
                locked_reply(set, "changed", n, locked, Vec::new())
            },
        )
        .needs_slide()
        .requires(Permission::Annotate)
        .describe("Remove the holes from the selected areas."),
    );
    r.add(
        Command::with_args(
            "objects.simplify",
            "Simplify shapes",
            Menu::Annotate,
            json!({"type": "object", "properties": {"tolerance": {"type": "number", "description": "Largest allowed shift in slide pixels (default: 1 screen point at the current zoom)."}}}),
            |v, args| {
                let zoom = v.viewport().map_or(1.0, |vp| vp.zoom);
                let tol = args["tolerance"].as_f64().unwrap_or(1.0 / zoom);
                let set = need_annotations(v)?;
                let locked = selected_locked(set);
                let n = set.simplify_selected(tol);
                let mut out = locked_reply(set, "changed", n, locked, Vec::new())?;
                out["tolerance"] = json!(tol);
                Ok(out)
            },
        )
        .needs_slide()
        .requires(Permission::Annotate)
        .describe("Reduce the vertices of the selected polygons and polylines."),
    );
    r.add(
        Command::with_args(
            "objects.full-image",
            "Create full image annotation",
            Menu::Annotate,
            json!({"type": "object"}),
            |v, _| {
                let info = v.slide_info().ok_or("no slide open")?;
                let (w, h) = (info.width() as f64, info.height() as f64);
                let (author, created) = (v.actor(), v.now());
                let set = need_annotations(v)?;
                let mut a = Annotation::new(
                    String::new(),
                    Shape::Rectangle {
                        x: 0.0,
                        y: 0.0,
                        w,
                        h,
                    },
                );
                a.author = Some(author);
                a.created = created;
                let id = set.add(a);
                set.select(std::slice::from_ref(&id));
                Ok(json!({ "id": id }))
            },
        )
        .needs_slide()
        .requires(Permission::Annotate)
        .describe("Add a rectangle covering the whole slide."),
    );
    r.add(
        Command::with_args(
            "objects.import",
            "Import GeoJSON",
            Menu::Annotate,
            json!({"type": "object", "properties": {"geojson": {"description": "A FeatureCollection, Feature, array of features or bare geometry (object or JSON text), in QuPath's layout."}}, "required": ["geojson"]}),
            |v, args| {
                let g = &args["geojson"];
                let text = match g.as_str() {
                    Some(s) => s.to_owned(),
                    None => g.to_string(),
                };
                import_text(v, &text, "Paste")
            },
        )
        .hidden()
        .needs_slide()
        .requires(Permission::Annotate)
        .describe("Add annotations from GeoJSON text or an object. Ids already present get new ids; unknown classes are added."),
    );
    r.add(
        Command::with_args(
            "objects.add-class",
            "Add class",
            Menu::Annotate,
            json!({"type": "object", "properties": {
                "name": {"type": "string"},
                "color": {"description": "\"#rrggbb\" or [r, g, b]."}
            }, "required": ["name", "color"]}),
            |v, args| {
                let name = args["name"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .ok_or("name is required")?;
                let color = color_arg(&args["color"])?.ok_or("color is required")?;
                need_annotations(v)?.set_class_color(name, color);
                Ok(Value::Null)
            },
        )
        .hidden()
        .needs_slide()
        .requires(Permission::Annotate)
        .describe("Add a classification, or recolour an existing one."),
    );

    // ---- Channels (multichannel slides) ----
    r.add(
        Command::with_args(
            "image.set-channel",
            "Set channel display",
            Menu::View,
            json!({"type": "object", "properties": {
                "index": {"type": "integer", "description": "Channel index, from 0 (see state.get channels)."},
                "visible": {"type": "boolean"},
                "color": {"description": "\"#rrggbb\" or [r, g, b]."},
                "min": {"type": "number", "description": "Display minimum, in the image's own units (0-65535 for 16-bit)."},
                "max": {"type": "number", "description": "Display maximum, in the image's own units."},
                "gamma": {"type": "number", "description": "Per-channel gamma (1 = linear)."},
                "range": {"type": "string", "enum": ["auto", "min-max", "full"], "description": "Set min and max from a preset instead: auto puts black at the background level and saturates the brightest 0.1%."}
            }, "required": ["index"]}),
            |v, args| {
                let i = args["index"].as_u64().ok_or("index is required")? as usize;
                if let Some(p) = args["range"].as_str() {
                    let preset = match p {
                        "auto" => patina_api::RangePreset::Auto,
                        "min-max" => patina_api::RangePreset::MinMax,
                        "full" => patina_api::RangePreset::Full,
                        o => return Err(format!("range {o}: use auto, min-max or full")),
                    };
                    v.apply_range_preset(preset, Some(i))?;
                }
                let mut d = v.channel_displays();
                if d.is_empty() {
                    return Err("this slide has no separate channels".into());
                }
                let n = d.len();
                let c = d.get_mut(i).ok_or_else(|| format!("no channel {i}; the slide has {n}"))?;
                if let Some(b) = args["visible"].as_bool() {
                    c.visible = b;
                }
                if let Some(col) = color_arg(&args["color"])? {
                    c.color = col;
                }
                if let Some(x) = args["min"].as_f64() {
                    c.min = x as f32;
                }
                if let Some(x) = args["max"].as_f64() {
                    c.max = x as f32;
                }
                if let Some(x) = args["gamma"].as_f64() {
                    c.gamma = x as f32;
                }
                v.set_channel_displays(d)?;
                let c = &v.channel_displays()[i];
                Ok(json!({ "index": i, "visible": c.visible, "color": c.color, "min": c.min, "max": c.max, "gamma": c.gamma }))
            },
        )
        .hidden()
        .needs_slide()
        .on_pane()
        .describe("Change one channel's visibility, colour, display range or gamma on a multichannel slide."),
    );
    r.add(
        Command::with_args(
            "image.pixel",
            "Pixel values",
            Menu::View,
            json!({"type": "object", "properties": {
                "x": {"type": "number", "description": "Level-0 slide pixel x."},
                "y": {"type": "number", "description": "Level-0 slide pixel y."}
            }, "required": ["x", "y"]}),
            |v, args| {
                let x = args["x"].as_f64().ok_or("x is required")?;
                let y = args["y"].as_f64().ok_or("y is required")?;
                Ok(json!(v.pixel_values(x, y)?))
            },
        )
        .hidden()
        .read_only()
        .needs_slide()
        .describe(
            "Raw values at a level-0 pixel: one per channel, or R, G, B for brightfield slides.",
        ),
    );

    // ---- Reads (never logged, never undone) ----
    r.add(
        Command::with_args("state.get", "Viewer state", Menu::View, json!({"type": "object"}), |v, _| {
            Ok(v.state_json())
        })
        .hidden()
        .read_only()
        .describe("The viewer state as JSON: slide, size, pixel size, viewport, visible region, channels, layers, tool, selection, undo labels."),
    );
    r.add(
        Command::with_args(
            "objects.get",
            "Get annotations",
            Menu::Annotate,
            json!({"type": "object", "properties": {
                "ids": {"type": "array", "items": {"type": "string"}, "description": "Only these ids."},
                "selected_only": {"type": "boolean", "description": "Only the selection."},
                "bbox": {"type": "array", "items": {"type": "number"}, "minItems": 4, "maxItems": 4, "description": "Only annotations touching [x0, y0, x1, y1] (slide pixels)."}
            }}),
            |v, args| Ok(features_json(v, args)),
        )
        .hidden()
        .read_only()
        .describe("Annotations as a QuPath-compatible GeoJSON FeatureCollection, with measurements (area, perimeter, length in px and µm) under properties.patina."),
    );
    r.add(
        Command::with_args(
            "tools.class",
            "Class for new shapes",
            Menu::Annotate,
            json!({"type": "object", "properties": {
                "class": {"type": "string", "description": "A class from objects.classes; empty or absent for none"}
            }}),
            |v, args| {
                let c = args["class"].as_str().filter(|c| !c.is_empty()).map(str::to_owned);
                if let Some(c) = &c {
                    let known = v
                        .annotations()
                        .map(|s| s.classes().to_vec())
                        .unwrap_or_else(PathClass::defaults);
                    if !known.iter().any(|k| &k.name == c) {
                        return Err(format!("no class {c:?}; add it with objects.add-class"));
                    }
                }
                v.set_drawing_class(c.clone());
                Ok(json!({ "class": c }))
            },
        )
        .hidden()
        .describe("Pick the class that new shapes get, as the toolbar's class picker does."),
    );
    r.add(
        Command::with_args(
            "objects.classes",
            "List classes",
            Menu::Annotate,
            json!({"type": "object"}),
            |v, _| {
                let classes = v
                    .annotations()
                    .map(|s| s.classes().to_vec())
                    .unwrap_or_else(PathClass::defaults);
                Ok(Value::Array(
                    classes
                        .iter()
                        .map(|c| json!({ "name": c.name, "color": c.color }))
                        .collect(),
                ))
            },
        )
        .hidden()
        .read_only()
        .describe("The classification list with colours."),
    );
    r.add(
        Command::with_args(
            "state.action-log",
            "Read the action log",
            Menu::View,
            json!({"type": "object", "properties": {"limit": {"type": "integer", "description": "Most recent entries to return (default 50)."}}}),
            |v, args| {
                let limit = args["limit"].as_u64().unwrap_or(50) as usize;
                let log = v.action_log();
                let all = log.as_array().cloned().unwrap_or_default();
                let start = all.len().saturating_sub(limit);
                Ok(Value::Array(all[start..].to_vec()))
            },
        )
        .hidden()
        .read_only()
        .describe("Recent commands with who ran them (user, script or agent), their arguments and results."),
    );
}

fn import_text(v: &mut dyn Viewer, text: &str, label: &str) -> CommandResult {
    let value: Value = serde_json::from_str(text).map_err(|e| format!("not JSON: {e}"))?;
    let (anns, classes) = geojson::parse(&value)?;
    let set = need_annotations(v)?;
    let ids = set.add_many(label, anns, classes);
    set.select(&ids);
    Ok(json!({ "ids": ids, "count": ids.len() }))
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn read_file(p: &str) -> Result<String, String> {
    std::fs::read_to_string(p).map_err(|e| format!("{p}: {e}"))
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn write_file(p: &str, text: &str) -> Result<(), String> {
    if let Some(dir) = std::path::Path::new(p)
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
    {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    std::fs::write(p, text).map_err(|e| format!("{p}: {e}"))
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn read_file(_: &str) -> Result<String, String> {
    Err("files are not available in the browser".into())
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn write_file(_: &str, _: &str) -> Result<(), String> {
    Err("files are not available in the browser".into())
}

/// Whose shapes are whose: `view.color-by`, `view.person` and
/// `objects.people`.
fn people_commands(r: &mut patina_api::Registry) {
    use crate::annotate::people_of;
    r.add(
        Command::with_args(
            "view.color-by",
            "Colour annotations by person",
            Menu::View,
            json!({"type": "object", "properties": {
                "by": {"type": "string", "enum": ["class", "person"], "description": "Without it, the other one."}
            }}),
            |v, args| {
                let mut view = v.people_view();
                view.by_person = match args["by"].as_str() {
                    None => !view.by_person,
                    Some("class") => false,
                    Some("person") => true,
                    Some(by) => return Err(format!("by is class or person, not {by}")),
                };
                let by = if view.by_person { "person" } else { "class" };
                v.set_people_view(view);
                Ok(json!({ "by": by }))
            },
        )
        .describe("Colour the shapes drawn on the slide by who drew them, or by class as usual. What a dataset, slide QC or Trident outlined keeps its colours. Only the view changes."),
    );
    r.add(
        Command::with_args(
            "view.person",
            "Show one person's annotations",
            Menu::View,
            json!({"type": "object", "properties": {
                "login": {"type": "string", "description": "Who, as objects.people names them."},
                "on": {"type": "boolean", "description": "Show or hide their shapes. Without it, the other way round."}
            }, "required": ["login"]}),
            |v, args| {
                let login = args["login"].as_str().ok_or("login is required")?;
                let mut view = v.people_view();
                let known = v
                    .annotations()
                    .is_some_and(|s| people_of(s).contains_key(login));
                if !known && !view.hidden.contains(login) {
                    return Err(format!("{login} has drawn nothing on this slide"));
                }
                // Someone shown or hidden by hand ends a comparison, which
                // shows just the two.
                let two = view.between.take().map(|b| [b.first, b.second]);
                if let Some(two) = two
                    && let Some(set) = v.annotations()
                    && two.iter().all(|p| people_of(set).contains_key(p.as_str()))
                {
                    let others = people_of(set).into_keys().map(str::to_owned);
                    view.hidden = others.filter(|p| !two.contains(p)).collect();
                }
                let on = args["on"].as_bool().unwrap_or(view.hidden.contains(login));
                if on {
                    view.hidden.remove(login);
                } else {
                    view.hidden.insert(login.to_owned());
                }
                v.set_people_view(view);
                Ok(json!({ "login": login, "on": on }))
            },
        )
        .hidden()
        .needs_slide()
        .describe("Show or hide the shapes one person drew. Stays so for the next slides."),
    );
    r.add(
        Command::with_args(
            "objects.people",
            "Who drew on this slide",
            Menu::Annotate,
            json!({"type": "object"}),
            |v, _| {
                let set = v.annotations().ok_or("no slide open")?;
                let (people, view) = (people_of(set), v.people_view());
                let colors = patina_core::people::colors(people.keys().copied());
                let list: Vec<Value> = people
                    .iter()
                    .map(|(p, n)| {
                        json!({ "login": p, "annotations": n, "color": colors[*p],
                                "shown": !view.hidden.contains(*p) })
                    })
                    .collect();
                Ok(json!({ "people": list, "by": if view.by_person { "person" } else { "class" } }))
            },
        )
        .hidden()
        .read_only()
        .needs_slide()
        .describe("Who drew shapes on the open slide: each person's login, how many, the colour they have when shapes are coloured by person, and whether theirs are shown. On a server an agent's shapes count as those of the person it worked for."),
    );
}

/// The two people in `args`, who must both have drawn on the open slide.
fn between(v: &dyn Viewer, args: &Value) -> Result<patina_core::people::Between, String> {
    let set = v.annotations().ok_or("no slide open")?;
    let people = crate::annotate::people_of(set);
    let one = |key: &str| {
        let p = args[key].as_str().ok_or(format!("{key} is required"))?;
        if people.contains_key(p) {
            Ok(p.to_owned())
        } else {
            Err(format!("{p} has drawn nothing on this slide"))
        }
    };
    let (first, second) = (one("first")?, one("second")?);
    if first == second {
        return Err("first and second are the same person".into());
    }
    let class = args["class"].as_str().filter(|c| !c.is_empty());
    Ok(patina_core::people::Between {
        first,
        second,
        class: class.map(str::to_owned),
    })
}

const BETWEEN: &str = r#"{
  "first": {"type": "string", "description": "A login from objects.people."},
  "second": {"type": "string", "description": "Another one."},
  "class": {"type": "string", "description": "Only their shapes of this class. Without it, all their areas."}
}"#;

/// The most areas `objects.differences` lists.
const MOST_AREAS: usize = 50;

/// Where two people's outlines differ: `view.differences` and
/// `objects.differences`.
fn differences_commands(r: &mut patina_api::Registry) {
    let two: Value = serde_json::from_str(BETWEEN).expect("valid JSON");
    let mut shown = two.clone();
    shown["off"] = json!({"type": "boolean", "description": "Stop showing them."});
    r.add(
        Command::with_args(
            "view.differences",
            "Show where two people differ",
            Menu::View,
            json!({"type": "object", "properties": shown}),
            |v, args| {
                let next = match args["off"].as_bool() {
                    Some(true) => None,
                    _ => Some(between(v, args)?),
                };
                let on = next.is_some();
                let mut view = v.people_view();
                view.between = next;
                v.set_people_view(view);
                Ok(json!({ "on": on }))
            },
        )
        .hidden()
        .needs_slide()
        .describe("Show two people's shapes alone, each in their own colour, with what only one of them outlined filled in. Stays on for the next slides both drew on. off: true ends it. Only the view changes."),
    );
    r.add(
        Command::with_args(
            "objects.differences",
            "Compare two people's outlines",
            Menu::Annotate,
            json!({"type": "object", "properties": two, "required": ["first", "second"]}),
            |v, args| {
                let b = between(v, args)?;
                let mpp = v.slide_info().and_then(|i| i.microns_per_pixel);
                let set = v.annotations().ok_or("no slide open")?;
                let d = patina_core::people::Differences::of(
                    set.all(),
                    &b,
                    crate::annotate::drawn_by,
                );
                let area = |px: f64| json!({ "area_px": px, "area_um2": mpp.map(|m| px * m * m) });
                let regions = d.regions();
                let list: Vec<Value> = regions
                    .iter()
                    .take(MOST_AREAS)
                    .map(|r| {
                        let mut a = area(r.area);
                        a["login"] = json!(if r.first { &b.first } else { &b.second });
                        a["rect"] = json!(r.bounds);
                        a
                    })
                    .collect();
                Ok(json!({
                    "dice": d.dice(),
                    "both": area(d.both),
                    "first_only": area((d.first - d.both).max(0.0)),
                    "second_only": area((d.second - d.both).max(0.0)),
                    "areas": list,
                    "more_areas": regions.len().saturating_sub(MOST_AREAS),
                    "without_area": d.left_out,
                }))
            },
        )
        .hidden()
        .read_only()
        .needs_slide()
        .describe("Compare what two people outlined on the open slide: the area both outlined, what only the first and only the second did, the Dice coefficient (1 is the same area, 0 is none in common), and the areas only one of them outlined, largest first, with where each is as [x0, y0, x1, y1] in slide pixels. Strips along an edge both drew are counted but not listed. Lines and points have no area and are left out (without_area). It says how far they agree, not who is right."),
    );
}

/// Refuse until slide QC has outlined tissue on the open slide.
fn needs_qc(v: &dyn patina_api::Viewer) -> Result<(), String> {
    let set = v.annotations().ok_or("no slide open")?;
    if crate::blackout::ready(set) {
        return Ok(());
    }
    Err(
        "Slide QC has not outlined tissue on this slide yet: run Slide QC first (Analyze menu)"
            .into(),
    )
}

/// Which layers commands toggle; used to show check marks in menus.
pub fn toggled_layer(id: &str) -> Option<Layer> {
    match id {
        "view.annotation-panel" => Some(Layer::AnnotationPanel),
        "view.annotations" => Some(Layer::Annotations),
        "view.fill-annotations" => Some(Layer::AnnotationFill),
        "view.annotation-names" => Some(Layer::AnnotationNames),
        "view.detections" => Some(Layer::Detections),
        "view.fill-detections" => Some(Layer::DetectionFill),
        "view.measurements" => Some(Layer::MeasurementPanel),
        "multiplex.panel" => Some(Layer::GatingPanel),
        "view.lens" => Some(Layer::Lens),
        "explore.panel" => Some(Layer::ExplorePanel),
        "view.density-maps" => Some(Layer::DensityMaps),
        "view.predictions" => Some(Layer::Predictions),
        "view.notes" => Some(Layer::Notes),
        "notes.panel" => Some(Layer::NotesPanel),
        "view.qc-outlines" => Some(Layer::QcOutlines),
        "view.qc-blackout" => Some(Layer::Blackout),
        "view.qc-blackout-flagged" => Some(Layer::BlackoutFlagged),
        _ => None,
    }
}

/// The tool a command selects; used to show the active tool in menus.
pub fn tool_of(id: &str) -> Option<Tool> {
    id.strip_prefix("tools.").and_then(Tool::from_name)
}
