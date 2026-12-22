//! De-identified copies of OME-Zarr images: a new folder beside no old
//! file, in the same Zarr and NGFF version and the same layout.
//!
//! - **Chunks are copied byte for byte**, except those a blackout touches,
//!   which are decoded, blacked out in every channel, z-plane and time
//!   point and encoded again with the array's own codecs. Chunks are found
//!   from the array's shape, not by listing folders, so a stray file never
//!   comes along.
//! - **Metadata is rebuilt from an allowlist**: the arrays' layout, the
//!   axes and scales, and the channels' names, colours and display ranges.
//!   A bioformats2raw `METADATA.ome.xml` is written anew with the layout
//!   only.
//! - **Only the slide itself is copied**: no label, macro or thumbnail
//!   series, and no NGFF label images (segmentations).
//!
//! [`crate::deid::copy`] checks the finished copy; [`verify`] reads every
//! chunk of it back against the original.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use patina_core::review_sheet::CopyPlan;
use patina_core::{Channels, TileSource};
use patina_slide::OmeZarrSlide;
use serde_json::{Map, Value, json};
use zarrs::array::{Array, ArrayBytes};
use zarrs::filesystem::FilesystemStore;

use crate::deid::{CopyReport, Grid, PROFILE, blank, xml_attr};

type R<T> = Result<T, String>;

fn e(x: impl std::fmt::Display) -> String {
    x.to_string()
}

/// True for a folder that holds a Zarr group.
pub fn is_zarr(path: &Path) -> bool {
    path.is_dir() && (path.join("zarr.json").is_file() || path.join(".zattrs").is_file())
}

fn read_json(p: &Path) -> R<Value> {
    let s = std::fs::read_to_string(p).map_err(|x| format!("{}: {x}", p.display()))?;
    serde_json::from_str(&s).map_err(|x| format!("{}: {x}", p.display()))
}

/// Where the image is in the original, and how its metadata is stored.
struct Source {
    /// The image group's folder.
    image: PathBuf,
    /// The image is in `0/` of a bioformats2raw layout.
    nested: bool,
    v3: bool,
    /// The image group's attributes (NGFF 0.5's `ome` object, or v2's all).
    attrs: Map<String, Value>,
    /// The first (only) multiscales entry's dataset paths.
    paths: Vec<String>,
}

/// A group's attributes and whether it is Zarr v3.
fn attrs(dir: &Path) -> R<Option<(Map<String, Value>, bool)>> {
    let v3 = dir.join("zarr.json").is_file();
    let v = if v3 {
        read_json(&dir.join("zarr.json"))?["attributes"].clone()
    } else if dir.join(".zattrs").is_file() {
        read_json(&dir.join(".zattrs"))?
    } else {
        return Ok(None);
    };
    let v = match v {
        Value::Object(mut m) => match m.remove("ome") {
            Some(Value::Object(ome)) => ome,
            _ => m,
        },
        _ => Map::new(),
    };
    Ok(Some((v, v3)))
}

fn source(src: &Path) -> R<Source> {
    let (root, v3) = attrs(src)?.ok_or("no Zarr group here")?;
    let nested = !root.contains_key("multiscales");
    let (image, attrs, v3) = if nested {
        let dir = src.join("0");
        let (a, v3) = attrs(&dir)?.ok_or("no OME-Zarr image here")?;
        (dir, a, v3)
    } else {
        (src.to_owned(), root, v3)
    };
    let ms = attrs["multiscales"].as_array().cloned().unwrap_or_default();
    if ms.len() != 1 {
        return Err(format!(
            "this OME-Zarr holds {} images in one group; copying such a file is not built yet",
            ms.len()
        ));
    }
    let paths = ms[0]["datasets"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|d| d["path"].as_str())
        .map(|p| p.trim_matches('/').to_owned())
        .collect();
    Ok(Source {
        image,
        nested,
        v3,
        attrs,
        paths,
    })
}

/// The named keys of an object, those it has. A string that is not one
/// short word (`micrometer`, `<u2`, `FF0000`) is left out: nothing in these
/// fields should be longer, so it is not what the field is for.
fn pick(v: &Value, keys: &[&str]) -> Map<String, Value> {
    let word = |s: &str| {
        s.len() <= 24
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || "<>|=.#/-_".contains(c))
    };
    keys.iter()
        .filter_map(|k| Some(((*k).to_owned(), v.get(*k)?.clone())))
        .filter(|(_, v)| v.as_str().is_none_or(word))
        .collect()
}

/// Scale and translation transforms, numbers only.
fn transforms(v: &Value) -> Option<Value> {
    let list: Vec<Value> = v
        .as_array()?
        .iter()
        .filter_map(|t| {
            let kind = t["type"].as_str()?;
            let nums = t.get(kind)?.as_array()?;
            (matches!(kind, "scale" | "translation") && nums.iter().all(Value::is_number))
                .then(|| json!({ "type": kind, kind: nums }))
        })
        .collect();
    Some(Value::Array(list))
}

/// The image group's metadata, from the allowlist. `label` gives a
/// channel's name in the copy.
fn image_attrs(s: &Source, keep_labels: bool) -> Value {
    let ms = &s.attrs["multiscales"][0];
    let mut m = pick(ms, &["version"]);
    m.insert("name".into(), json!("image"));
    if let Some(axes) = ms.get("axes").and_then(Value::as_array) {
        let axes: Vec<Value> = axes
            .iter()
            .map(|a| match a {
                Value::Object(_) => Value::Object(pick(a, &["name", "type", "unit"])),
                a => a.clone(),
            })
            .collect();
        m.insert("axes".into(), Value::Array(axes));
    }
    let sets: Vec<Value> = ms["datasets"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
        .map(|(i, d)| {
            let mut o = Map::from_iter([("path".to_owned(), json!(i.to_string()))]);
            if let Some(t) = transforms(&d["coordinateTransformations"]) {
                o.insert("coordinateTransformations".into(), t);
            }
            Value::Object(o)
        })
        .collect();
    m.insert("datasets".into(), Value::Array(sets));
    if let Some(t) = transforms(&ms["coordinateTransformations"]) {
        m.insert("coordinateTransformations".into(), t);
    }
    let mut out = pick(&Value::Object(s.attrs.clone()), &["version"]);
    out.insert("multiscales".into(), json!([m]));
    if let Some(o) = s.attrs.get("omero").filter(|o| o.is_object()) {
        let mut om = pick(o, &["version"]);
        if let Some(r) = o.get("rdefs") {
            om.insert(
                "rdefs".into(),
                Value::Object(pick(r, &["defaultT", "defaultZ", "model"])),
            );
        }
        let channels: Vec<Value> = o["channels"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
            .map(|(i, c)| {
                let mut x = pick(c, &["active", "coefficient", "color", "family", "inverted"]);
                if let Some(w) = c.get("window") {
                    x.insert(
                        "window".into(),
                        Value::Object(pick(w, &["min", "max", "start", "end"])),
                    );
                }
                if let Some(l) = c.get("label") {
                    let l = if keep_labels {
                        l.clone()
                    } else {
                        json!(format!("Channel {}", i + 1))
                    };
                    x.insert("label".into(), l);
                }
                Value::Object(x)
            })
            .collect();
        om.insert("channels".into(), Value::Array(channels));
        out.insert("omero".into(), Value::Object(om));
    }
    Value::Object(out)
}

/// An array's metadata file, layout only.
fn array_meta(dir: &Path, axes: &BTreeSet<String>) -> R<(&'static str, Value)> {
    let v3 = dir.join("zarr.json");
    if !v3.is_file() {
        let v = read_json(&dir.join(".zarray"))?;
        let keys = [
            "zarr_format",
            "shape",
            "chunks",
            "dtype",
            "compressor",
            "fill_value",
            "order",
            "filters",
            "dimension_separator",
        ];
        return Ok((".zarray", Value::Object(pick(&v, &keys))));
    }
    let v = read_json(&v3)?;
    let mut m = pick(
        &v,
        &[
            "zarr_format",
            "node_type",
            "shape",
            "data_type",
            "chunk_grid",
            "chunk_key_encoding",
            "fill_value",
            "codecs",
        ],
    );
    // Dimension names are free text; the axes' own names are enough.
    if let Some(d) = v["dimension_names"].as_array()
        && d.iter()
            .all(|n| n.as_str().is_some_and(|n| axes.contains(n)))
    {
        m.insert("dimension_names".into(), json!(d));
    }
    Ok(("zarr.json", Value::Object(m)))
}

/// Writes files under the copy's folder and remembers each one.
struct Out {
    root: PathBuf,
    files: BTreeSet<String>,
}

impl Out {
    fn put(&mut self, rel: &str, bytes: &[u8]) -> R<()> {
        let p = self.root.join(rel);
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d).map_err(e)?;
        }
        std::fs::write(&p, bytes).map_err(e)?;
        self.files.insert(rel.to_owned());
        Ok(())
    }

    fn json(&mut self, rel: &str, v: &Value) -> R<()> {
        self.put(rel, &serde_json::to_vec_pretty(v).map_err(e)?)
    }

    /// A group's metadata at `dir` ("" or ending in `/`).
    /// `extra` attributes sit beside the format's own.
    fn group(&mut self, dir: &str, v3: bool, attrs: Value, extra: Map<String, Value>) -> R<()> {
        if v3 {
            let mut all = extra;
            all.insert("ome".into(), attrs);
            return self.json(
                &format!("{dir}zarr.json"),
                &json!({"zarr_format": 3, "node_type": "group", "attributes": all}),
            );
        }
        let mut attrs = attrs;
        if let Value::Object(m) = &mut attrs {
            m.extend(extra);
        }
        self.json(&format!("{dir}.zgroup"), &json!({"zarr_format": 2}))?;
        self.json(&format!("{dir}.zattrs"), &attrs)
    }
}

/// One pyramid level, open in the original and (once written) the copy.
struct Level {
    a: Array<FilesystemStore>,
    a_dir: PathBuf,
    b: Array<FilesystemStore>,
    /// The copy's image folder, and the same as a prefix in the copy.
    b_dir: PathBuf,
    prefix: String,
}

fn open(image: &Path, path: &str) -> R<Array<FilesystemStore>> {
    let store = Arc::new(FilesystemStore::new(image).map_err(e)?);
    Array::open(store, &format!("/{path}")).map_err(|x| format!("array {path}: {x}"))
}

impl Level {
    fn new(s: &Source, dst: &Path, i: usize) -> R<Self> {
        let prefix = if s.nested { "0/" } else { "" };
        let b_dir = dst.join(prefix);
        Ok(Self {
            a: open(&s.image, &s.paths[i])?,
            a_dir: s.image.clone(),
            b: open(&b_dir, &i.to_string())?,
            b_dir,
            prefix: prefix.to_owned(),
        })
    }

    /// Every chunk's place in the grid.
    fn chunks(&self) -> impl Iterator<Item = Vec<u64>> + use<> {
        let shape = self.a.chunk_grid_shape().to_vec();
        let n: u64 = shape.iter().product();
        (0..n).map(move |mut i| {
            let mut at = vec![0; shape.len()];
            for d in (0..shape.len()).rev() {
                at[d] = i % shape[d];
                i /= shape[d];
            }
            at
        })
    }

    fn files(&self, at: &[u64]) -> (PathBuf, PathBuf, String) {
        let kb = self.b.chunk_key(at).to_string();
        (
            self.a_dir.join(self.a.chunk_key(at).as_str()),
            self.b_dir.join(&kb),
            format!("{}{kb}", self.prefix),
        )
    }

    /// This level's place on the slide, for one chunk: the grid, and the
    /// chunk's column and row in it.
    fn grid(&self, at: &[u64], base: (u64, u64)) -> R<(Grid, u64, u64)> {
        let shape = self.a.shape();
        let chunk = self.a.chunk_shape(at).map_err(e)?;
        let n = shape.len();
        Ok((
            Grid {
                width: shape[n - 1],
                height: shape[n - 2],
                chunk_width: chunk[n - 1].get(),
                chunk_height: chunk[n - 2].get(),
                rows: chunk[n - 2].get(),
                block: 1,
                base,
            },
            at[n - 1],
            at[n - 2],
        ))
    }
}

fn decoded(a: &Array<FilesystemStore>, at: &[u64]) -> R<Vec<u8>> {
    let b: ArrayBytes = a.retrieve_chunk(at).map_err(e)?;
    Ok(b.into_fixed().map_err(e)?.into_owned())
}

/// Fresh OME-XML for a bioformats2raw layout: one image with its size,
/// pixel size and channel names.
fn ome_xml(src: &OmeZarrSlide, s: &Source, dtype: &str, shape: &[u64], labels: bool) -> String {
    let info = src.info();
    let axes: Vec<String> = s.attrs["multiscales"][0]["axes"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|a| a.as_str().or(a["name"].as_str()))
                .map(str::to_lowercase)
                .collect()
        })
        .unwrap_or_else(|| ["t", "c", "z", "y", "x"].map(String::from).to_vec());
    let size = |n: &str| {
        axes.iter()
            .position(|a| a == n)
            .and_then(|i| shape.get(i))
            .copied()
            .unwrap_or(1)
    };
    let mpp = info.microns_per_pixel.map_or(String::new(), |m| {
        format!(
            " PhysicalSizeX=\"{m}\" PhysicalSizeXUnit=\"µm\" PhysicalSizeY=\"{m}\" PhysicalSizeYUnit=\"µm\""
        )
    });
    let channels: String = match &info.channels {
        Channels::Rgb => "<Channel ID=\"Channel:0:0\" SamplesPerPixel=\"3\"/>".into(),
        Channels::Multi { channels, .. } => channels
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let name = if labels {
                    xml_attr(&c.name)
                } else {
                    format!("Channel {}", i + 1)
                };
                format!("<Channel ID=\"Channel:0:{i}\" Name=\"{name}\" SamplesPerPixel=\"1\"/>")
            })
            .collect(),
    };
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\
         <OME xmlns=\"http://www.openmicroscopy.org/Schemas/OME/2016-06\" Creator=\"Patina de-identified copy\">\
         <Image ID=\"Image:0\" Name=\"image\"><Pixels ID=\"Pixels:0\" DimensionOrder=\"XYZCT\" Type=\"{dtype}\" \
         SizeX=\"{}\" SizeY=\"{}\" SizeZ=\"{}\" SizeC=\"{}\" SizeT=\"{}\"{mpp}>{channels}<MetadataOnly/></Pixels></Image></OME>",
        size("x"),
        size("y"),
        size("z"),
        size("c"),
        size("t"),
    )
}

/// The OME name of a Zarr data type.
fn ome_type(t: &str) -> &str {
    match t.trim_start_matches(['<', '>', '|', '=']) {
        "u1" => "uint8",
        "u2" => "uint16",
        "u4" => "uint32",
        "i1" => "int8",
        "i2" => "int16",
        "i4" => "int32",
        "f4" | "float32" => "float",
        "f8" | "float64" => "double",
        t => t,
    }
}

/// Write the copy of the OME-Zarr folder `src` at `dst`, which must not
/// exist yet. Returns the report and the files written.
pub(crate) fn write(
    src: &Path,
    dst: &Path,
    plan: &CopyPlan,
    flagged: &BTreeSet<String>,
) -> R<(CopyReport, BTreeSet<String>)> {
    let s = source(src)?;
    let slide = OmeZarrSlide::open(src).map_err(e)?;
    let mut report = CopyReport {
        path: dst.display().to_string(),
        profile: PROFILE.into(),
        ..Default::default()
    };
    for name in &slide.info().associated {
        let kept = plan.keep_images.contains(name);
        if name.starts_with("series-") {
            // Not a label or an overview: perhaps a second piece of tissue.
            return Err(format!(
                "this OME-Zarr holds another image ({name}) that was not shown for review; copying such a file is not built yet"
            ));
        }
        report.images_dropped.push(name.clone());
        if kept {
            report.notes.push(format!(
                "The {name} image was left out although it was answered keep: a copy of an OME-Zarr image holds only the slide itself."
            ));
        }
    }
    if s.image.join("labels").is_dir() {
        report.images_dropped.push("labels".into());
        report.notes.push(
            "Segmentations stored in the file (labels) were left out: make them again from the copy."
                .into(),
        );
    }
    // Channel names are the one free text that comes across: as the check
    // passed them, or as the reviewer kept them.
    let labels = !crate::inventory::scan(src).1.iter().any(|it| {
        it.location.ends_with("/omero/channels/*/label")
            && (plan.strip.contains(&it.location)
                || (flagged.contains(&it.location) && !plan.keep.contains(&it.location)))
    });

    std::fs::create_dir_all(dst).map_err(e)?;
    let mut out = Out {
        root: dst.to_owned(),
        files: BTreeSet::new(),
    };
    let prefix = if s.nested { "0/" } else { "" };
    let meta = image_attrs(&s, labels);
    let version = meta.get("version").cloned();
    if s.nested {
        let mut root = Map::from_iter([("bioformats2raw.layout".to_owned(), json!(3))]);
        if let Some(v) = version.clone().filter(|_| s.v3) {
            root.insert("version".into(), v);
        }
        out.group("", s.v3, Value::Object(root), Map::new())?;
    }
    // That pixels were zeroed, and where; never what was there.
    let mut record = Map::new();
    if !plan.redact.is_empty() {
        record.insert(
            "patina".into(),
            json!({"blackout": {
                "fill": "zero",
                "margin": crate::deid::MARGIN,
                "boxes": crate::deid::boxes(plan),
            }}),
        );
    }
    out.group(prefix, s.v3, meta, record)?;
    let axes: BTreeSet<String> = s.attrs["multiscales"][0]["axes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|a| a["name"].as_str().or(a.as_str()))
        .map(str::to_owned)
        .collect();
    let base = (slide.info().width(), slide.info().height());
    for (i, path) in s.paths.iter().enumerate() {
        let (name, m) = array_meta(&s.image.join(path), &axes)?;
        out.json(&format!("{prefix}{i}/{name}"), &m)?;
        let l = Level::new(&s, dst, i)?;
        if i == 0 && s.nested && src.join("OME").join("METADATA.ome.xml").is_file() {
            let dtype = m["dtype"].as_str().or(m["data_type"].as_str());
            let xml = ome_xml(
                &slide,
                &s,
                ome_type(dtype.unwrap_or("uint8")),
                l.a.shape(),
                labels,
            );
            let mut series = Map::from_iter([("series".to_owned(), json!(["0"]))]);
            if let Some(v) = version.clone().filter(|_| s.v3) {
                series.insert("version".into(), v);
            }
            out.group("OME/", s.v3, Value::Object(series), Map::new())?;
            out.put("OME/METADATA.ome.xml", xml.as_bytes())?;
        }
        for at in l.chunks() {
            let (from, to, rel) = l.files(&at);
            if !from.is_file() {
                // Never written: reads as the array's fill value.
                continue;
            }
            let (grid, cx, cy) = l.grid(&at, base)?;
            let hits = grid.hits(&plan.redact, cx, cy);
            if hits.is_empty() {
                std::fs::create_dir_all(to.parent().unwrap_or(dst)).map_err(e)?;
                // A new file with the same bytes; no times or attributes.
                std::fs::write(&to, std::fs::read(&from).map_err(e)?).map_err(e)?;
                report.tiles_copied += 1;
            } else {
                let mut px = decoded(&l.a, &at)?;
                let plane = (grid.chunk_width * grid.chunk_height) as usize;
                let size =
                    l.a.data_type()
                        .fixed_size()
                        .ok_or("unsupported data type")?;
                for p in px.chunks_exact_mut(plane * size) {
                    for h in &hits {
                        blank(p, grid.chunk_width as usize * size, size, *h);
                    }
                }
                l.b.store_chunk(&at, ArrayBytes::new_flen(px)).map_err(e)?;
                report.tiles_redacted += 1;
            }
            // A chunk that is all fill value now is not stored.
            if to.is_file() {
                out.files.insert(rel);
            }
        }
        report.images_kept += 1;
    }
    for f in &out.files {
        report.bytes += std::fs::metadata(dst.join(f)).map_err(e)?.len();
    }
    // What did not come across, by its place in the original.
    let texts = |p: &Path| -> BTreeMap<String, usize> {
        let mut m = BTreeMap::new();
        for it in crate::inventory::scan(p).1 {
            if it.location.starts_with("zarr/")
                && !matches!(it.value, crate::inventory::ItemValue::Number(_))
            {
                *m.entry(it.location).or_default() += 1;
            }
        }
        m
    };
    let there = texts(dst);
    report.fields_dropped = texts(src)
        .into_keys()
        .filter(|k| !there.contains_key(k))
        .collect();
    report.notes.push("Written as OME-Zarr in the same version and layout: the chunks as they were, and new metadata with the axes, scales and channels only.".into());
    Ok((report, out.files))
}

/// Every file under a folder, by its path in it.
fn walk(root: &Path) -> R<BTreeSet<String>> {
    let mut out = BTreeSet::new();
    let mut stack = vec![root.to_owned()];
    while let Some(d) = stack.pop() {
        for f in std::fs::read_dir(&d).map_err(e)? {
            let p = f.map_err(e)?.path();
            if p.is_dir() {
                stack.push(p);
            } else {
                let rel = p.strip_prefix(root).map_err(e)?;
                out.insert(rel.to_string_lossy().replace('\\', "/"));
            }
        }
    }
    Ok(out)
}

/// Read the copy back: the folder holds the files that were written and no
/// other; chunks no blackout touches have the original's bytes; blacked-out
/// areas are zero, and what surrounds them in a chunk is unchanged.
pub(crate) fn verify(src: &Path, dst: &Path, plan: &CopyPlan, files: &BTreeSet<String>) -> R<()> {
    if walk(dst)? != *files {
        return Err("the copy does not hold the files it should".into());
    }
    let s = source(src)?;
    let slide = OmeZarrSlide::open(src).map_err(e)?;
    let base = (slide.info().width(), slide.info().height());
    for i in 0..s.paths.len() {
        let l = Level::new(&s, dst, i)?;
        if l.a.shape() != l.b.shape() {
            return Err("an image in the copy has a different size".into());
        }
        for at in l.chunks() {
            let (from, to, rel) = l.files(&at);
            let (grid, cx, cy) = l.grid(&at, base)?;
            let hits = grid.hits(&plan.redact, cx, cy);
            if !from.is_file() {
                if to.is_file() {
                    return Err(format!("chunk {rel} is not in the original"));
                }
                continue;
            }
            if hits.is_empty() {
                if std::fs::read(&from).map_err(e)? != std::fs::read(&to).map_err(e)? {
                    return Err(format!("chunk {rel} differs in the copy"));
                }
                continue;
            }
            let (a, b) = (decoded(&l.a, &at)?, decoded(&l.b, &at)?);
            let size =
                l.a.data_type()
                    .fixed_size()
                    .ok_or("unsupported data type")?;
            let plane = (grid.chunk_width * grid.chunk_height) as usize * size;
            if a.len() != b.len() {
                return Err(format!("chunk {rel} has a different size in the copy"));
            }
            for (pa, pb) in a.chunks_exact(plane).zip(b.chunks_exact(plane)) {
                grid.same_outside(pa, pb, size, &hits, false)
                    .and_then(|()| grid.empty_inside(pb, size, &plan.redact, cx, cy, 0))
                    .map_err(|why| format!("chunk {rel} of the copy {why}"))?;
            }
        }
    }
    Ok(())
}
