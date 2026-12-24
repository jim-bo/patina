//! Putting a dataset's annotation layers on project slides, in any
//! [`ProjectStore`]: the desktop's project or library, a server project
//! seen from the desktop, or a server's own project store. Annotation layers
//! (ASAP XML, GeoJSON, labels placed by hand in DICOM) are merged into each
//! slide's annotations; detection layers (nuclei in DICOM, cell tables)
//! replace that layer's detections. See [`crate::layers`] for what a layer
//! is.

use std::path::PathBuf;

use patina_core::mapping::Mapping;
use patina_core::project::ProjectStore;
use serde_json::{Value, json};

use crate::layers::LayerShape;
use crate::{Entry, Lock};

/// The shapes read from one layer file, or why they could not be.
type ReadShapes = Result<Vec<LayerShape>, String>;

/// Fetch small files (layer files), eight at a time, checked against the
/// lock; files already there and intact are read, not fetched again. Gives each file's shapes.
fn fetch_shapes(
    layer: &crate::Layer,
    rows: &[&crate::LockRow],
    dir: &std::path::Path,
    ctl: Ctl<'_>,
) -> Vec<ReadShapes> {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};
    let next = AtomicUsize::new(0);
    let out: Mutex<Vec<Option<ReadShapes>>> = Mutex::new(vec![None; rows.len()]);
    std::thread::scope(|s| {
        for _ in 0..rows.len().min(8) {
            s.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(row) = rows.get(i) else { break };
                    if ctl.stopped() {
                        break;
                    }
                    let r = ctl.fetch(row, dir).and_then(|p| {
                        if layer.format == "dicom-ann" {
                            return dicom_shapes(&p, row, ctl);
                        }
                        let text = std::fs::read_to_string(&p)
                            .map_err(|e| format!("{}: {e}", p.display()))?;
                        layer.read_text(&text)
                    });
                    if let Ok(mut v) = out.lock() {
                        v[i] = Some(r);
                    }
                }
            });
        }
    });
    out.into_inner()
        .unwrap_or_default()
        .into_iter()
        .map(|r| r.unwrap_or_else(|| Err("not fetched".into())))
        .collect()
}

/// How a layer run is watched: Stop, slides done so far, and bytes of layer
/// files as they land.
#[derive(Default, Clone, Copy)]
pub struct Ctl<'a> {
    /// Says to stop; asked between slides, while a file downloads and while
    /// a cell table is read. What was downloaded stays, to carry on from.
    pub cancel: Option<&'a (dyn Fn() -> bool + Sync)>,
    /// Hears how many more slides are done.
    pub progress: Option<&'a (dyn Fn(u64) + Sync)>,
    /// Hears how many more bytes of the layers' files are here (all of a
    /// file's at once when it was fetched before).
    pub bytes: Option<&'a (dyn Fn(u64) + Sync)>,
    /// The most bytes one slide's detections may take stored, where they
    /// have to be sent on: a server's go to every window that opens the
    /// slide ([`patina_core::MOST_SENT`]).
    pub most_detections: Option<u64>,
}

impl Ctl<'_> {
    fn stopped(&self) -> bool {
        self.cancel.is_some_and(|c| c())
    }

    fn step(&self, n: u64) {
        if let Some(p) = self.progress {
            p(n);
        }
    }

    fn fetch(&self, row: &crate::LockRow, dir: &std::path::Path) -> Result<PathBuf, String> {
        let bytes = |n: u64| {
            if let Some(b) = self.bytes {
                b(n);
            }
        };
        let w = crate::Watch {
            stop: &|| self.stopped(),
            bytes: &bytes,
        };
        crate::copies::fetch_or_held(row, dir, w)
    }
}

/// A reader that fails once told to stop, so a long read can be given up.
struct Stoppable<'a, R> {
    inner: R,
    ctl: Ctl<'a>,
}

impl<R: std::io::Seek> std::io::Seek for Stoppable<'_, R> {
    fn seek(&mut self, to: std::io::SeekFrom) -> std::io::Result<u64> {
        self.inner.seek(to)
    }
}

impl<R: std::io::Read> std::io::Read for Stoppable<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.ctl.stopped() {
            return Err(std::io::Error::other("stopped"));
        }
        self.inner.read(buf)
    }
}

/// Put `layers` on project slides, given as (project slide id, slide name
/// in the lock). Each layer's file for a slide is fetched into `dir`
/// (checked against the lock), read, and merged into the slide's stored
/// annotations, replacing that layer's earlier shapes and keeping
/// everything else. One summary per layer, and the slides changed.
#[allow(clippy::too_many_arguments)]
pub fn layers_onto(
    store: &dyn ProjectStore,
    p: &patina_core::project::ProjectId,
    entry: &Entry,
    lock: &Lock,
    layers: &[crate::Layer],
    slides: &[(String, String)],
    dir: &std::path::Path,
    ctl: Ctl<'_>,
) -> (Vec<Value>, std::collections::BTreeSet<String>) {
    let mut out = Vec::new();
    let mut touched = std::collections::BTreeSet::new();
    for layer in layers {
        if ctl.stopped() {
            break;
        }
        if layer.detections() {
            let (summary, t) = detection_layer_onto(store, p, entry, lock, layer, slides, dir, ctl);
            out.push(summary);
            touched.extend(t);
            continue;
        }
        let todo: Vec<(&String, crate::LockRow)> = slides
            .iter()
            .filter_map(|(sid, name)| layer.row_for(lock, name).map(|r| (sid, r)))
            .collect();
        let rows: Vec<&crate::LockRow> = todo.iter().map(|(_, r)| r).collect();
        let read = fetch_shapes(layer, &rows, dir, ctl);
        ctl.step(rows.len() as u64);
        let tag = layer.tag(&entry.id);
        let (mut done, mut shapes) = (0usize, 0usize);
        let mut failed = Vec::new();
        let mut stopped = false;
        for ((sid, row), got) in todo.iter().zip(read) {
            // Files a stop cut short did not fail: adding again fetches them.
            if got.is_err() && ctl.stopped() {
                stopped = true;
                continue;
            }
            let saved = got
                .map(|shapes| layer.features_of(entry, &row.slide, shapes))
                .and_then(|fc| {
                    let n = fc["features"].as_array().map_or(0, Vec::len);
                    let stored = pollster::block_on(store.load_annotations(p, sid))
                        .map_err(|e| e.to_string())?;
                    let merged = crate::merge_layer(&stored.features, &tag, &fc);
                    pollster::block_on(store.save_annotations(p, sid, merged, stored.revision))
                        .map_err(|e| e.to_string())?;
                    Ok(n)
                });
            match saved {
                Ok(n) => {
                    done += 1;
                    shapes += n;
                    touched.insert((*sid).clone());
                }
                Err(e) => failed.push(json!({"slide": row.slide, "error": e})),
            }
        }
        out.push(json!({
            "layer": layer.id,
            "title": layer.title,
            "maker": layer.maker,
            "stopped": stopped,
            "slides": done,
            "shapes": shapes,
            "without": slides.len() - todo.len(),
            "failed": failed,
        }));
    }
    (out, touched)
}

/// A detection layer (DICOM bulk annotations, such as IDC's nuclei) on
/// project slides: each slide's annotation series is fetched into `dir`
/// (checked by size and MD5), read, and its shapes replace the layer's
/// earlier detections on the slide; the slide's other detections stay. The
/// layer's detections carry its tag as their parent, so they can be told
/// apart, and the slide's detection runs record where they came from.
#[allow(clippy::too_many_arguments)]
fn detection_layer_onto(
    store: &dyn ProjectStore,
    p: &patina_core::project::ProjectId,
    entry: &Entry,
    lock: &Lock,
    layer: &crate::Layer,
    slides: &[(String, String)],
    dir: &std::path::Path,
    ctl: Ctl<'_>,
) -> (Value, std::collections::BTreeSet<String>) {
    let todo: Vec<(&String, crate::LockRow)> = slides
        .iter()
        .filter_map(|(sid, name)| layer.row_for(lock, name).map(|r| (sid, r)))
        .collect();
    let tag = layer.tag(&entry.id);
    let (mut done, mut shapes) = (0usize, 0usize);
    let mut failed = Vec::new();
    let mut touched = std::collections::BTreeSet::new();
    let mut stopped = false;
    for (sid, row) in &todo {
        if ctl.stopped() {
            stopped = true;
            break;
        }
        let r = detection_layer_slide(store, p, entry, layer, &tag, sid, row, dir, ctl);
        if r.is_err() && ctl.stopped() {
            stopped = true;
            break;
        }
        ctl.step(1);
        match r {
            Ok(n) => {
                done += 1;
                shapes += n;
                touched.insert((*sid).clone());
            }
            Err(e) => failed.push(json!({"slide": row.slide, "error": e})),
        }
    }
    (
        json!({
            "layer": layer.id,
            "title": layer.title,
            "maker": layer.maker,
            "becomes": "detections",
            "stopped": stopped,
            "slides": done,
            "shapes": shapes,
            "without": slides.len() - todo.len(),
            "failed": failed,
        }),
        touched,
    )
}

#[allow(clippy::too_many_arguments)]
fn detection_layer_slide(
    store: &dyn ProjectStore,
    p: &patina_core::project::ProjectId,
    entry: &Entry,
    layer: &crate::Layer,
    tag: &str,
    sid: &str,
    row: &crate::LockRow,
    dir: &std::path::Path,
    ctl: Ctl<'_>,
) -> Result<usize, String> {
    let limits = [ctl.most_detections, store.detections_limit()];
    if let Some(most) = limits.into_iter().flatten().min()
        && let Some(why) = layer.too_many(tag, row, most)
    {
        return Err(why);
    }
    let got = ctl.fetch(row, dir)?;
    // The slide's detections change in memory here, and on file only once
    // the whole layer has been read.
    let mut dets = pollster::block_on(store.read_detections(p, &sid.to_owned()))
        .map_err(|e| e.to_string())?
        .unwrap_or_default();
    dets.remove_where(|d, _| d.parent.as_deref() == Some(tag));
    dets.runs
        .retain(|r| r["catalogLayer"].as_str() != Some(tag));
    let before = dets.len();
    if layer.format == "cell-table" {
        let f = std::fs::File::open(&got).map_err(|e| format!("{}: {e}", got.display()))?;
        let f = Stoppable { inner: f, ctl };
        let (columns, rows) =
            crate::layers::read_cell_table(std::io::BufReader::with_capacity(1 << 20, f), tag)?;
        dets.append(&columns, rows);
    } else {
        dicom_detections(&got, row, tag, ctl, &mut dets)?;
    }
    // Last chance to stop: from here the slide's detections change.
    if ctl.stopped() {
        return Err("stopped".into());
    }
    let n = dets.len() - before;
    let licence = if layer.licence.is_empty() {
        &entry.licence
    } else {
        &layer.licence
    };
    let mut run = layer.info(entry);
    run["catalogLayer"] = json!(tag);
    run["model"] = json!(layer.title);
    run["licence"] = json!(licence);
    run["source"] = json!(row.url);
    let check = layer.check_note(&row.slide);
    if !check.is_empty() {
        run["check"] = json!(check);
    }
    run["detections"] = json!(n);
    run["time"] = json!(crate::resolve::now_rfc3339());
    dets.runs.push(run);
    pollster::block_on(store.write_detections(p, &sid.to_owned(), &dets))
        .map_err(|e| e.to_string())?;
    Ok(n)
}

/// A fetched file, read until a stop.
fn open_file<'a>(
    f: &std::path::Path,
    ctl: Ctl<'a>,
) -> Result<Stoppable<'a, std::fs::File>, String> {
    std::fs::File::open(f)
        .map(|inner| Stoppable { inner, ctl })
        .map_err(|e| format!("{}: {e}", f.display()))
}

/// The annotation groups of a fetched DICOM bulk annotation series, checked
/// to be about the row's slide, each with the file its shapes are read from.
fn dicom_groups(
    path: &std::path::Path,
    row: &crate::LockRow,
    ctl: Ctl<'_>,
) -> Result<Vec<(PathBuf, patina_slide::AnnotationGroup)>, String> {
    let mut files = Vec::new();
    dicom_files(path, &mut files);
    if files.is_empty() {
        return Err(format!("{}: no DICOM files", path.display()));
    }
    let mut out = Vec::new();
    for f in files {
        let ann = patina_slide::read_annotations(open_file(&f, ctl)?).map_err(|e| e.to_string())?;
        if let Some(c) = &ann.container
            && c != &row.slide
        {
            return Err(format!(
                "{} was drawn on slide {c}, not {}",
                f.display(),
                row.slide
            ));
        }
        out.extend(ann.groups.into_iter().map(|g| (f.clone(), g)));
    }
    Ok(out)
}

/// The shapes of a fetched DICOM bulk annotation series, as annotations:
/// the label of a shape's group is its published class.
fn dicom_shapes(
    path: &std::path::Path,
    row: &crate::LockRow,
    ctl: Ctl<'_>,
) -> Result<Vec<LayerShape>, String> {
    let mut out = Vec::new();
    for (f, g) in dicom_groups(path, row, ctl)? {
        let group = (!g.label.is_empty()).then(|| g.label.clone());
        for pts in g.shapes(open_file(&f, ctl)?).map_err(|e| e.to_string())? {
            let mut pts = pts.map_err(|e| e.to_string())?;
            let geometry = match g.graphic.as_str() {
                "POINT" => json!({"type": "Point", "coordinates": pts[0]}),
                "POLYLINE" => json!({"type": "LineString", "coordinates": pts}),
                // Four points that end its axes, not an outline.
                "ELLIPSE" => return Err("ellipses can't become annotations yet".into()),
                _ => {
                    if pts.len() < 3 {
                        continue;
                    }
                    if pts.first() != pts.last() {
                        pts.push(pts[0]);
                    }
                    json!({"type": "Polygon", "coordinates": [pts]})
                }
            };
            out.push(LayerShape {
                name: None,
                group: group.clone(),
                geometry,
            });
        }
    }
    Ok(out)
}

/// Add the shapes of a fetched DICOM bulk annotation series to `dets`, one
/// at a time: a slide can have millions.
fn dicom_detections(
    path: &std::path::Path,
    row: &crate::LockRow,
    tag: &str,
    ctl: Ctl<'_>,
    dets: &mut patina_core::Detections,
) -> Result<(), String> {
    for (f, g) in dicom_groups(path, row, ctl)? {
        let prefix = match g.property.as_deref() {
            Some(p) if !p.is_empty() => format!("{p}: "),
            _ => String::new(),
        };
        let columns: Vec<String> = g
            .measurements
            .iter()
            .map(|m| {
                let name = format!("{prefix}{} {}", m.name, ucum(&m.unit));
                name.trim_end().to_owned()
            })
            .collect();
        let shapes = g.shapes(open_file(&f, ctl)?).map_err(|e| e.to_string())?;
        let mut failed = None;
        let rows = shapes
            .map_while(|ring| ring.map_err(|e| failed = Some(e.to_string())).ok())
            .enumerate()
            .filter_map(|(i, mut ring)| {
                if ring.len() > 1 && ring.first() == ring.last() {
                    ring.pop();
                }
                if ring.len() < 3 {
                    return None;
                }
                let value = |m: &patina_slide::Measurement| m.values.get(i).copied();
                let vals = g.measurements.iter();
                let vals = vals.map(|m| value(m).unwrap_or(f32::NAN)).collect();
                let d = patina_core::Detection {
                    nucleus: ring,
                    parent: Some(tag.to_owned()),
                    ..Default::default()
                };
                Some((d, vals))
            });
        dets.reserve(g.len());
        dets.append_each(&columns, rows);
        if let Some(e) = failed {
            return Err(e);
        }
    }
    Ok(())
}

/// The `.dcm` files in a fetched series folder (and its subfolders).
fn dicom_files(dir: &std::path::Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<PathBuf> = rd.filter_map(|e| e.ok().map(|e| e.path())).collect();
    entries.sort();
    for p in entries {
        if p.is_dir() {
            dicom_files(&p, out);
        } else if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("dcm")) {
            out.push(p);
        }
    }
}

/// A UCUM unit as Patina's measurement names write it (`um2` is `µm^2`).
fn ucum(unit: &str) -> String {
    match unit {
        "um2" => "µm^2".into(),
        "um" => "µm".into(),
        "mm2" => "mm^2".into(),
        "1" | "{ratio}" => String::new(),
        u => u.to_owned(),
    }
}

/// Put a dataset's mapping (clean channel names and groups, see
/// [`patina_core::mapping`]) on slides just added. A slide that already has
/// published views was loaded before the mapping, or its mapping was taken
/// off: it stays as it is until someone takes the clean names.
fn mapping_onto(
    store: &dyn ProjectStore,
    p: &patina_core::project::ProjectId,
    m: &Mapping,
    slides: &[(&String, Mapping)],
) -> Value {
    let (mut done, mut kept) = (0usize, 0usize);
    let mut failed = Vec::new();
    for (sid, own) in slides {
        let r = pollster::block_on(async {
            let has = store
                .load_display(p, sid)
                .await?
                .is_some_and(|d| !d.views.is_empty());
            if !has {
                own.put_on(store, p, std::slice::from_ref(*sid)).await?;
            }
            Ok::<bool, patina_core::PatinaError>(has)
        });
        match r {
            Ok(true) => kept += 1,
            Ok(false) => done += 1,
            Err(e) => failed.push(json!({"slide": sid, "error": e.to_string()})),
        }
    }
    json!({
        "from": format!("mapping:{}", m.dataset),
        "views": m.groups.iter().map(|g| g.name.clone()).collect::<Vec<_>>(),
        "channels": m.channels.len(),
        "slides": done,
        "unchanged": kept,
        "failed": failed,
    })
}

/// Whether [`views_onto`] has anything to put on the dataset's slides.
pub fn has_views(entry: &Entry) -> bool {
    entry.views.is_some()
        || patina_core::mapping::for_dataset(&entry.id, &entry.version)
            .is_some_and(|m| !m.panels.is_empty())
}

/// Put the dataset's channel views (see [`crate::Views`]) on project
/// slides, given as (project slide id, slide name in the lock). A dataset
/// with a mapping gets its clean channel names and groups; for others the
/// Minerva story is read once and its groups saved with each matching
/// slide's display settings, replacing views from the same story and
/// keeping the rest of the display. None when the dataset has no views or
/// none of the slides takes them.
pub fn views_onto(
    store: &dyn ProjectStore,
    p: &patina_core::project::ProjectId,
    entry: &Entry,
    lock: &Lock,
    slides: &[(String, String)],
) -> Option<Value> {
    // The dataset's own mapping knows the channels and has better group
    // names, checked by a person; nothing needs fetching then.
    let mapping = patina_core::mapping::for_dataset(&entry.id, &entry.version);
    if let Some(m) = mapping.filter(|m| !m.panels.is_empty()) {
        // Each slide gets its own panel's channels.
        let todo: Vec<(&String, Mapping)> = slides
            .iter()
            .filter_map(|(sid, name)| Some((sid, m.for_panel(Some(m.panel_for_slide(name)?)))))
            .collect();
        return (!todo.is_empty()).then(|| mapping_onto(store, p, m, &todo));
    }
    let spec = entry.views.as_ref()?;
    let todo: Vec<&String> = slides
        .iter()
        .filter(|(_, name)| {
            lock.rows.iter().any(|r| {
                r.role == "slide"
                    && &r.slide == name
                    && (spec.stain.is_empty() || r.stain == spec.stain)
            })
        })
        .map(|(sid, _)| sid)
        .collect();
    if todo.is_empty() {
        return None;
    }
    if let Some(m) = mapping {
        let todo: Vec<(&String, Mapping)> = todo.into_iter().map(|s| (s, m.clone())).collect();
        return Some(mapping_onto(store, p, m, &todo));
    }
    let views = crate::resolve::get_text(&crate::resolve::agent(), &spec.minerva, 8 << 20)
        .and_then(|t| patina_core::minerva_views(&t, &spec.minerva));
    let views = match views {
        Ok(v) => v,
        Err(e) => return Some(json!({"from": spec.minerva, "views": [], "slides": 0, "error": e})),
    };
    let mut done = 0usize;
    let mut failed = Vec::new();
    for sid in todo {
        let r = pollster::block_on(store.load_display(p, sid)).and_then(|d| {
            let mut d = d.unwrap_or_default();
            d.views.retain(|v| v.source != spec.minerva);
            d.views.extend(views.iter().cloned());
            pollster::block_on(store.save_display(p, std::slice::from_ref(sid), Some(&d)))
        });
        match r {
            Ok(()) => done += 1,
            Err(e) => failed.push(json!({"slide": sid, "error": e.to_string()})),
        }
    }
    Some(json!({
        "from": spec.minerva,
        "views": views.iter().map(|v| v.name.clone()).collect::<Vec<_>>(),
        "slides": done,
        "failed": failed,
    }))
}
