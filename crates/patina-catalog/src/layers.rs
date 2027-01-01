//! Annotation layers: labels a dataset's publisher (or someone else) made
//! for its slides, brought into Patina as annotations on those slides.
//!
//! An entry lists its layers in `[[layers]]`. Each takes the lock rows of
//! one role (`annotation` for CAMELYON16's contour files), matched to the
//! slides by slide name, reads them in their own format and turns them
//! into QuPath-style GeoJSON features: locked, credited to their maker,
//! with stable ids (`catalog-<entry>-<layer>-<n>`) so adding a layer again
//! replaces it rather than doubling it.
//!
//! A layer can also come from somewhere other than the dataset's own
//! files: a *layer table* (`table = "<name>.tsv"`, kept in
//! `catalog/tables/`) lists, per slide, the folder that holds its file. The
//! Imaging Data Commons nuclei outlines for TCGA slides come this way, as
//! DICOM bulk annotations (`format = "dicom-ann"`), and become detections
//! rather than annotations: there are hundreds of thousands per slide. A
//! layer of labels people placed by hand, a few hundred per slide, may ask
//! to become annotations instead: each annotation group's label is then the
//! published class of its shapes (the bone marrow cell types).
//!
//! A layer table can also name files on another site: `from` is what comes
//! before each `series`, such as `https://host/records/1/files/` for a file in
//! a zip archive there (`BLCA.zip#BLCA/<slide>.csv`). The tumour outlines drawn
//! on TCGA slides come this way, as QuPath's points in CSV
//! (`format = "outline-csv"`, see [`read_outline_csv`]).
//!
//! A per-cell table (`format = "cell-table"`, role `cells`) becomes
//! detections too: one row per cell in the layout MCMICRO's quantification
//! writes (`CellID`, a mean intensity column per marker, `X_centroid`,
//! `Y_centroid`, `Area`, `MajorAxisLength`, `MinorAxisLength`,
//! `Eccentricity`, `Solidity`, `Extent`, `Orientation`), as Orion CRC
//! publishes it. Each cell is drawn as the ellipse its axes describe, and
//! its markers become `Cell: <marker> mean` columns for gating.

use patina_core::labels;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{Entry, Lock, LockRow};

/// One layer of an entry.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Layer {
    /// Lower case, digits and `-`; unique within the entry.
    pub id: String,
    pub title: String,
    /// Who made the labels.
    pub maker: String,
    /// The lock rows that hold the layer: this role, matched to slides by
    /// slide name.
    pub role: String,
    /// Where the layer's files start, for an entry with several layers of one
    /// role (`annotations/tumor/`); empty when the role says enough.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub files: String,
    /// A layer table naming each slide's file instead of the lock (see the
    /// module notes); empty when the files are in the lock.
    #[serde(default)]
    pub table: String,
    /// What comes before a layer table's `series` to make a file's address;
    /// empty for a folder of the Imaging Data Commons.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub from: String,
    /// The files' format: `asap-xml` (ASAP / CAMELYON), `geojson`,
    /// `outline-csv` (points of outlines drawn in QuPath),
    /// `dicom-ann` (DICOM bulk annotations) or `cell-table` (an MCMICRO
    /// per-cell CSV).
    pub format: String,
    /// What they become in Patina: `annotations` or `detections`. A
    /// `cell-table` always becomes detections, the text formats always
    /// annotations, and a `dicom-ann` layer either.
    #[serde(default = "annotations")]
    pub becomes: String,
    /// Licence when it differs from the dataset's.
    #[serde(default)]
    pub licence: String,
    #[serde(default)]
    pub description: String,
    /// How the labels were made (drawn by hand, a model and its version),
    /// shown in the app's layer details.
    #[serde(default)]
    pub method: String,
    /// The paper to cite for the labels when it differs from the dataset's.
    #[serde(default)]
    pub citation: String,
    /// Left out unless asked for by id: set on a layer whose files are too
    /// big to come with every slide someone adds (TCGA-BRCA's nuclei are
    /// 238 GB).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub on_request: bool,
    /// Where the makers looked for the cells, for a density: in whole square
    /// tiles with sides of this many level-0 pixels, laid from the slide's
    /// upper left corner. The narrower tiles left at the right and lower
    /// edges don't count as searched. Only where the makers state it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub searched_tiles: Option<u32>,
}

fn annotations() -> String {
    "annotations".into()
}

/// The formats a layer may use.
pub const FORMATS: &[&str] = &[
    "asap-xml",
    "geojson",
    "outline-csv",
    "dicom-ann",
    "cell-table",
];

impl Layer {
    pub(crate) fn check(&self, entry: &str) -> Result<(), String> {
        if self.id.is_empty()
            || !self
                .id
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        {
            return Err(format!("{entry}: bad layer id {:?}", self.id));
        }
        if !FORMATS.contains(&self.format.as_str()) {
            return Err(format!(
                "{entry}/{}: unknown format {:?} (use {})",
                self.id,
                self.format,
                FORMATS.join(", ")
            ));
        }
        let may: &[&str] = match self.format.as_str() {
            "dicom-ann" => &["annotations", "detections"],
            "cell-table" => &["detections"],
            _ => &["annotations"],
        };
        if !may.contains(&self.becomes.as_str()) {
            return Err(format!(
                "{entry}/{}: a {} layer becomes {}, not {:?}",
                self.id,
                self.format,
                may.join(" or "),
                self.becomes
            ));
        }
        if !self.from.is_empty()
            && (self.table.is_empty()
                || self.format == "dicom-ann"
                || !(self.from.starts_with("https://") || self.from.starts_with("aspera://")))
        {
            return Err(format!(
                "{entry}/{}: from is an https or aspera address, for a layer table of files",
                self.id
            ));
        }
        if !self.table.is_empty() {
            crate::table::layer_table(&self.table)
                .map_err(|e| format!("{entry}/{}: {e}", self.id))?;
        }
        if self.searched_tiles.is_some()
            && (self.searched_tiles == Some(0) || !self.detections() || self.table.is_empty())
        {
            return Err(format!(
                "{entry}/{}: searched_tiles is a size in pixels, for detections with a layer table",
                self.id
            ));
        }
        Ok(())
    }

    /// True when the layer's shapes become detections.
    pub fn detections(&self) -> bool {
        self.becomes == "detections"
    }

    /// The tag written on every feature (`catalogLayer`) and the id prefix.
    pub fn tag(&self, entry: &str) -> String {
        format!("{entry}/{}", self.id)
    }

    /// Whether a row of the lock is one of the layer's files.
    pub fn has(&self, row: &LockRow) -> bool {
        self.table.is_empty() && row.role == self.role && row.key.starts_with(&self.files)
    }

    /// The layer's file for one slide: a row of the lock, or one made from
    /// the layer table.
    pub fn row_for(&self, lock: &Lock, slide: &str) -> Option<LockRow> {
        if self.table.is_empty() {
            return lock
                .rows
                .iter()
                .find(|r| self.has(r) && r.slide == slide)
                .cloned();
        }
        let t = crate::table::layer_table(&self.table).ok()?;
        let row = t.find("slide", slide)?;
        Some(self.table_row(&t, row))
    }

    fn table_row(&self, t: &crate::table::SlideTable, r: &[String]) -> LockRow {
        let series = t.get(r, "series");
        let (key, url) = if self.from.is_empty() {
            (
                format!("{series}/"),
                format!("s3://idc-open-data/{series}/"),
            )
        } else {
            (series.to_owned(), format!("{}{series}", self.from))
        };
        LockRow {
            key,
            url,
            size: t.get(r, "size").parse().unwrap_or(0),
            kept: 0,
            checksum: String::new(),
            case: t.get(r, "case").to_owned(),
            slide: t.get(r, "slide").to_owned(),
            role: self.role.clone(),
            dataset: String::new(),
            stain: String::new(),
            licence: self.licence.clone(),
            action: "fetch".into(),
        }
    }

    /// The layer table's rows as lock rows: each an IDC series folder or a
    /// file at `from`, fetched (not streamed) and checked by the size the
    /// table gives.
    pub fn table_rows(&self) -> Vec<LockRow> {
        let Ok(t) = crate::table::layer_table(&self.table) else {
            return Vec::new();
        };
        t.rows.iter().map(|r| self.table_row(&t, r)).collect()
    }

    /// The layer table's value of `column` for `slide` ("" when none), such
    /// as the size of the image the annotations were drawn on.
    pub fn table_value(&self, slide: &str, column: &str) -> String {
        crate::table::layer_table(&self.table)
            .ok()
            .and_then(|t| Some(t.get(t.find("slide", slide)?, column).to_owned()))
            .unwrap_or_default()
    }

    /// The part of a slide the makers searched, `[x0, y0, x1, y1]` in level-0
    /// pixels, where they state it.
    pub fn searched(&self, slide: &str) -> Option<[u32; 4]> {
        let tile = self.searched_tiles?;
        let whole = |column| {
            let size: u32 = self.table_value(slide, column).parse().ok()?;
            Some(size - size % tile)
        };
        Some([0, 0, whole("width")?, whole("height")?])
    }

    /// Whether the makers marked this slide's labels as not acceptable.
    pub fn rejected(&self, slide: &str) -> bool {
        self.table_value(slide, "check") == "failed"
    }

    /// Why a slide's outlines can't be kept, when they take more than `most`
    /// bytes, so nobody waits for a download that can't be used.
    pub fn too_many(&self, tag: &str, row: &LockRow, most: u64) -> Option<String> {
        let n: u64 = self.table_value(&row.slide, "annotations").parse().ok()?;
        // As stored: the file's coordinates and areas, and for each outline
        // its layer's name and 20 bytes more.
        let stored = row.size + n * (20 + tag.len() as u64);
        (stored > most).then(|| {
            format!(
                "its {:.1} million outlines are more than a slide on a server can have, so they were not downloaded. A project on your own computer can have them",
                n as f64 / 1e6
            )
        })
    }

    /// What the layer's makers found when they checked this slide's labels,
    /// as a sentence, from the layer table's `check` column; "" when the
    /// table does not say.
    pub fn check_note(&self, slide: &str) -> &'static str {
        match self.table_value(slide, "check").as_str() {
            "passed" => "The makers sampled this slide's outlines and accepted them",
            "failed" => {
                "The makers marked this slide's outlines as not acceptable: expect many missed or wrong ones"
            }
            "unchecked" => {
                "The makers did not check slides of this cancer one by one, and rate their outlines below those of the ten cancers they checked"
            }
            _ => "",
        }
    }

    /// What the app's layer details show about this layer: its own words,
    /// with the dataset's licence and citation where it gives none. Kept
    /// with the layer's detections (run record) and shapes (`catalogInfo`)
    /// so the details travel with the data.
    pub fn info(&self, entry: &Entry) -> Value {
        let or = |a: &str, b: &str| {
            if a.is_empty() {
                b.to_owned()
            } else {
                a.to_owned()
            }
        };
        json!({
            "title": self.title,
            "maker": self.maker,
            "description": self.description,
            "method": self.method,
            "licence": or(&self.licence, &entry.licence),
            "citation": or(&self.citation, &entry.citation),
            "homepage": entry.homepage,
            "dataset": format!("{} {}", entry.title, entry.version),
        })
    }

    /// How many of the lock's slides the layer covers.
    pub fn coverage(&self, lock: &Lock) -> usize {
        self.covers(lock).0
    }

    /// How many of the lock's slides the layer covers, and the size of the
    /// files it has for them.
    pub fn covers(&self, lock: &Lock) -> (usize, u64) {
        let files: Vec<LockRow> = if self.table.is_empty() {
            lock.rows.iter().filter(|r| self.has(r)).cloned().collect()
        } else {
            self.table_rows()
        };
        let have: std::collections::HashMap<&str, u64> =
            files.iter().map(|r| (r.slide.as_str(), r.size)).collect();
        lock.rows
            .iter()
            .filter(|r| r.role == "slide")
            .filter_map(|r| have.get(r.slide.as_str()))
            .fold((0, 0), |(n, bytes), size| (n + 1, bytes + size))
    }

    /// The layer's file for one slide, read, as a GeoJSON
    /// `FeatureCollection` ready to add to the slide's annotations.
    pub fn features(&self, entry: &Entry, slide: &str, text: &str) -> Result<Value, String> {
        Ok(self.features_of(entry, slide, self.read_text(text)?))
    }

    /// The shapes of a layer file in one of the text formats.
    pub(crate) fn read_text(&self, text: &str) -> Result<Vec<LayerShape>, String> {
        match self.format.as_str() {
            "asap-xml" => read_asap(text),
            "geojson" => read_geojson(text),
            "outline-csv" => read_outline_csv(text),
            f => Err(format!("{f} is not a text format")),
        }
    }

    /// Shapes read from the layer's file for one slide, as a GeoJSON
    /// `FeatureCollection`.
    pub(crate) fn features_of(&self, entry: &Entry, slide: &str, shapes: Vec<LayerShape>) -> Value {
        let tag = self.tag(&entry.id);
        let licence = if self.licence.is_empty() {
            &entry.licence
        } else {
            &self.licence
        };
        let info = self.info(entry);
        let mut seen: std::collections::BTreeMap<String, usize> = Default::default();
        let features: Vec<Value> = shapes
            .into_iter()
            .enumerate()
            .map(|(i, s)| {
                // The dataset's mapping names the class; a label it does
                // not list keeps its own name.
                let known = s.group.as_deref().and_then(|g| labels::shown(&tag, g));
                let class = known.map(|l| l.label.clone()).or_else(|| s.group.clone());
                let mut props = json!({
                    "objectType": "annotation",
                    "isLocked": true,
                    "catalogLayer": tag,
                    "catalogInfo": info,
                    "patina": {
                        "author": self.maker,
                        "description": format!(
                            "{} from {} {} ({licence}), slide {slide}",
                            self.title, entry.title, entry.version
                        ),
                    },
                });
                // ASAP numbers its shapes "Annotation 0", "Annotation 1":
                // name them by class instead ("Tumor 1"), counted per class
                // (N66). A name of the source's own stays.
                let generic = s.name.as_deref().is_none_or(|n| {
                    n.strip_prefix("Annotation ")
                        .is_some_and(|d| d.chars().all(|c| c.is_ascii_digit()))
                });
                // Hundreds of single cells need no numbers, which would
                // cover the slide with name tags: their class says it all.
                let numbered = known.is_none_or(|l| !l.is_spot());
                match (&s.name, &class) {
                    (_, Some(_)) if generic && !numbered => {}
                    (_, Some(c)) if generic => {
                        let k = seen.entry(c.clone()).or_insert(0);
                        *k += 1;
                        props["name"] = format!("{c} {k}").into();
                    }
                    (Some(n), _) => props["name"] = n.clone().into(),
                    _ => {}
                }
                if let Some(c) = class {
                    let color = known.map_or([255, 200, 0], |l| l.rgb());
                    props["classification"] = json!({"name": c, "color": color});
                }
                if let Some(g) = &s.group {
                    props["catalogLabel"] = labels::stamp(&tag, g);
                }
                json!({
                    "type": "Feature",
                    "id": format!("catalog-{}-{}-{i}", entry.id, self.id),
                    "geometry": s.geometry,
                    "properties": props,
                })
            })
            .collect();
        json!({"type": "FeatureCollection", "features": features})
    }
}

/// One shape read from a layer file.
#[derive(Debug, Clone, PartialEq)]
pub struct LayerShape {
    pub name: Option<String>,
    pub group: Option<String>,
    /// GeoJSON geometry in level-0 pixels.
    pub geometry: Value,
}

/// ASAP XML (`<ASAP_Annotations>`), as CAMELYON and ASAP write it:
/// `Polygon`, `Spline` and `Rectangle` become polygons, `Dot` a point and
/// `PointSet` a multipoint. Coordinates are level-0 pixels.
pub fn read_asap(text: &str) -> Result<Vec<LayerShape>, String> {
    let doc = roxmltree::Document::parse(text).map_err(|e| format!("not XML: {e}"))?;
    let root = doc.root_element();
    if root.tag_name().name() != "ASAP_Annotations" {
        return Err(format!(
            "not ASAP XML: the root is <{}>",
            root.tag_name().name()
        ));
    }
    let mut out = Vec::new();
    for a in root.descendants().filter(|n| n.has_tag_name("Annotation")) {
        let mut pts: Vec<(u32, [f64; 2])> = Vec::new();
        for c in a.descendants().filter(|n| n.has_tag_name("Coordinate")) {
            let num = |k: &str| -> Result<f64, String> {
                c.attribute(k)
                    .ok_or_else(|| format!("a coordinate has no {k}"))?
                    .trim()
                    .parse::<f64>()
                    .map_err(|e| format!("coordinate {k}: {e}"))
            };
            let order = c
                .attribute("Order")
                .and_then(|o| o.parse().ok())
                .unwrap_or(pts.len() as u32);
            pts.push((order, [num("X")?, num("Y")?]));
        }
        pts.sort_by_key(|p| p.0);
        let pts: Vec<[f64; 2]> = pts.into_iter().map(|p| p.1).collect();
        if pts.is_empty() {
            continue;
        }
        let kind = a.attribute("Type").unwrap_or("Polygon");
        let geometry = match kind {
            "Dot" => json!({"type": "Point", "coordinates": pts[0]}),
            "PointSet" => json!({"type": "MultiPoint", "coordinates": pts}),
            _ => {
                if pts.len() < 3 {
                    continue;
                }
                let mut ring = pts;
                if ring.first() != ring.last() {
                    ring.push(ring[0]);
                }
                json!({"type": "Polygon", "coordinates": [ring]})
            }
        };
        let group = a
            .attribute("PartOfGroup")
            .filter(|g| !g.is_empty() && *g != "None")
            .map(str::to_owned);
        out.push(LayerShape {
            name: a.attribute("Name").map(str::to_owned),
            group,
            geometry,
        });
    }
    Ok(out)
}

/// GeoJSON features: geometry kept, the class as the group. QuPath writes it
/// as `classification.name`, others as plain text in `class`.
fn read_geojson(text: &str) -> Result<Vec<LayerShape>, String> {
    let v: Value = serde_json::from_str(text).map_err(|e| format!("not JSON: {e}"))?;
    let features = match v["type"].as_str() {
        Some("FeatureCollection") => v["features"].as_array().cloned().unwrap_or_default(),
        Some("Feature") => vec![v],
        _ => v.as_array().cloned().ok_or("not GeoJSON")?,
    };
    Ok(features
        .into_iter()
        .filter(|f| f["geometry"].is_object())
        .map(|f| LayerShape {
            name: f["properties"]["name"].as_str().map(str::to_owned),
            group: patina_core::geojson::class_name(&f["properties"]["classification"])
                .or_else(|| f["properties"]["class"].as_str().map(str::to_owned)),
            geometry: f["geometry"].clone(),
        })
        .collect())
}

/// Outlines of tumour as points in CSV, exported from QuPath (Loeffler and
/// Kather's of TCGA slides): each shape starts with the line `X_base, Y_base`,
/// and each line after it is a point in level-0 pixels.
///
/// The files say neither where one ring of a shape ends and the next begins,
/// nor which shapes are the square tiles QuPath cut from an outline and saved
/// beside it. So a ring ends where the next point is far off while the ring is
/// nearly back at its start, and tiles, all squares of one size with cut ones
/// at the edge, are left out, and so are slivers. scripts/make-tumour-outline-tables.py reads
/// every file the same way and lists only those whose rings cover what their
/// tiles do.
pub fn read_outline_csv(text: &str) -> Result<Vec<LayerShape>, String> {
    let mut shapes: Vec<Vec<[f64; 2]>> = Vec::new();
    for (k, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.starts_with("X_base") {
            shapes.push(Vec::new());
            continue;
        }
        if line.is_empty() {
            continue;
        }
        let point = line
            .split_once(',')
            .and_then(|(x, y)| Some([x.trim().parse().ok()?, y.trim().parse().ok()?]))
            .filter(|p: &[f64; 2]| p.iter().all(|v| v.is_finite()));
        match (shapes.last_mut(), point) {
            (Some(s), Some(p)) => s.push(p),
            (None, _) => return Err("not outlines in CSV: no X_base, Y_base line".into()),
            (_, None) => return Err(format!("line {}: not a point", k + 1)),
        }
    }
    let size = |s: &[[f64; 2]]| {
        let side = |i: usize| {
            let (lo, hi) = s
                .iter()
                .fold((f64::MAX, f64::MIN), |(a, b), p| (a.min(p[i]), b.max(p[i])));
            hi - lo
        };
        [side(0), side(1)]
    };
    let mut squares: std::collections::BTreeMap<i64, usize> = Default::default();
    for s in &shapes {
        let [w, h] = size(s);
        if distinct(s) == 4 && (w - h).abs() < 2.0 {
            *squares.entry(w.round() as i64).or_default() += 1;
        }
    }
    // The size most tiles have, if there are any.
    let tile = squares
        .into_iter()
        .filter(|(_, n)| *n >= 5)
        .max_by_key(|(_, n)| *n)
        .map(|(w, _)| w as f64 + 2.0);
    let mut out = Vec::new();
    for s in &shapes {
        let [w, h] = size(s);
        if tile.is_some_and(|t| w.max(h) <= t) {
            continue;
        }
        for polygon in nested(rings(s)) {
            if area(&polygon[0]) < SPECK {
                continue;
            }
            out.push(LayerShape {
                name: None,
                group: Some("Tumor".into()),
                geometry: json!({"type": "Polygon", "coordinates": polygon}),
            });
        }
    }
    Ok(out)
}

/// Pieces of an outline smaller than this many level-0 pixels, a few cells, are
/// left over from cutting it: they are left out.
const SPECK: f64 = 16_000.0;

/// So are those smaller than this part of the largest ring of their shape.
const LEFTOVER: f64 = 0.01;

/// The area of a ring, closed or not.
fn area(ring: &[[f64; 2]]) -> f64 {
    let closing: f64 = match (ring.last(), ring.first()) {
        (Some(a), Some(b)) => a[0] * b[1] - b[0] * a[1],
        _ => 0.0,
    };
    let twice: f64 = ring
        .windows(2)
        .map(|w| w[0][0] * w[1][1] - w[1][0] * w[0][1])
        .sum();
    (twice + closing).abs() / 2.0
}

/// How many different points there are, up to five.
fn distinct(s: &[[f64; 2]]) -> usize {
    let mut seen: Vec<[f64; 2]> = Vec::new();
    for p in s {
        if !seen.contains(p) {
            seen.push(*p);
            if seen.len() == 5 {
                break;
            }
        }
    }
    seen.len()
}

/// The rings of one shape of an outline file (see [`read_outline_csv`]).
fn rings(s: &[[f64; 2]]) -> Vec<Vec<[f64; 2]>> {
    let far = |a: [f64; 2], b: [f64; 2]| (a[0] - b[0]).hypot(a[1] - b[1]);
    let steps: Vec<f64> = s.windows(2).map(|w| far(w[0], w[1])).collect();
    let mut sorted = steps.clone();
    sorted.sort_by(f64::total_cmp);
    let usual = sorted.get(sorted.len() / 2).copied().unwrap_or(0.0);
    let mut out = Vec::new();
    let mut from = 0;
    for (k, step) in steps.iter().enumerate() {
        let back = far(s[k], s[from]).max(1.0);
        if *step > 4.0 * back && *step > 2.0 * usual && distinct(&s[from..=k]) >= 3 {
            out.push(s[from..=k].to_vec());
            from = k + 1;
        }
    }
    out.push(s[from..].to_vec());
    // Cutting an outline leaves slivers, which would be listed as tumours.
    let most = out.iter().map(|r| area(r)).fold(0.0, f64::max);
    out.retain(|r| distinct(r) >= 3 && area(r) >= LEFTOVER * most);
    for r in &mut out {
        r.dedup();
        if r.first() != r.last() {
            r.push(r[0]);
        }
    }
    out
}

/// Rings as polygons: one inside another is a hole in it, and one inside that
/// hole a polygon again.
fn nested(rings: Vec<Vec<[f64; 2]>>) -> Vec<Vec<Vec<[f64; 2]>>> {
    let holds = |ring: &[[f64; 2]], [x, y]: [f64; 2]| {
        ring.windows(2).fold(false, |inside, w| {
            let ([x1, y1], [x2, y2]) = (w[0], w[1]);
            inside ^ ((y1 > y) != (y2 > y) && x < (x2 - x1) * (y - y1) / (y2 - y1) + x1)
        })
    };
    let around: Vec<Vec<usize>> = rings
        .iter()
        .enumerate()
        .map(|(i, r)| {
            (0..rings.len())
                .filter(|&j| j != i && holds(&rings[j], r[0]))
                .collect()
        })
        .collect();
    let outer = |i: usize| around[i].len().is_multiple_of(2);
    (0..rings.len())
        .filter(|&i| outer(i))
        .map(|i| {
            let holes = (0..rings.len()).filter(|&j| {
                !outer(j) && around[j].contains(&i) && around[j].len() == around[i].len() + 1
            });
            std::iter::once(i)
                .chain(holes)
                .map(|j| rings[j].clone())
                .collect()
        })
        .collect()
}

/// Detections read from a layer file: the measurement columns, and each
/// detection with its values in that order.
pub type DetectionRows = (Vec<String>, Vec<(patina_core::Detection, Vec<f32>)>);

/// A per-cell table as MCMICRO writes it (see the module notes), read as
/// detections: each cell the ellipse its centroid, axes and orientation
/// describe (`Orientation` is scikit-image's: radians between the row axis
/// and the major axis), with `parent` as its parent. Marker columns (those
/// between `CellID` and `X_centroid`) become `Cell: <marker> mean`; `Area`,
/// `Eccentricity` and `Solidity` are kept. Returns the columns and rows.
pub fn read_cell_table(text: impl std::io::BufRead, parent: &str) -> Result<DetectionRows, String> {
    let mut lines = text.lines();
    let header = lines
        .next()
        .ok_or("the cell table is empty")?
        .map_err(|e| e.to_string())?;
    let names: Vec<&str> = header.trim_end_matches('\r').split(',').collect();
    let at = |n: &str| names.iter().position(|h| *h == n);
    let need = |n: &str| at(n).ok_or_else(|| format!("the cell table has no {n} column"));
    let (x, y) = (need("X_centroid")?, need("Y_centroid")?);
    let (major, minor, angle) = (
        need("MajorAxisLength")?,
        need("MinorAxisLength")?,
        need("Orientation")?,
    );
    let first = at("CellID").map_or(0, |i| i + 1);
    let mut columns: Vec<String> = Vec::new();
    let mut take: Vec<usize> = Vec::new();
    for (i, n) in names.iter().enumerate().take(x).skip(first) {
        columns.push(format!("Cell: {n} mean"));
        take.push(i);
    }
    for (n, col) in [
        ("Area", "Cell: Area px^2"),
        ("Eccentricity", "Cell: Eccentricity"),
        ("Solidity", "Cell: Solidity"),
    ] {
        if let Some(i) = at(n) {
            columns.push(col.to_owned());
            take.push(i);
        }
    }
    let mut rows = Vec::new();
    let mut cells: Vec<f64> = Vec::with_capacity(names.len());
    for (k, line) in lines.enumerate() {
        let line = line.map_err(|e| e.to_string())?;
        let line = line.trim_end_matches('\r');
        if line.is_empty() {
            continue;
        }
        cells.clear();
        for v in line.split(',') {
            cells.push(v.trim().parse::<f64>().unwrap_or(f64::NAN));
        }
        if cells.len() != names.len() {
            return Err(format!(
                "cell table line {}: {} values, not {}",
                k + 2,
                cells.len(),
                names.len()
            ));
        }
        let (cx, cy) = (cells[x], cells[y]);
        if !cx.is_finite() || !cy.is_finite() {
            continue;
        }
        let a = (cells[major] / 2.0).max(0.5);
        let b = (cells[minor] / 2.0).max(0.5);
        let t = if cells[angle].is_finite() {
            cells[angle]
        } else {
            0.0
        };
        // The major axis runs along (sin t, cos t) in (x, y); the minor
        // across it.
        let (s, c) = t.sin_cos();
        let ring: patina_core::Ring = (0..ELLIPSE_POINTS)
            .map(|i| {
                let u = std::f64::consts::TAU * i as f64 / ELLIPSE_POINTS as f64;
                let (su, cu) = u.sin_cos();
                [
                    (cx + a * cu * s + b * su * c) as f32,
                    (cy + a * cu * c - b * su * s) as f32,
                ]
            })
            .collect();
        let vals = take.iter().map(|&i| cells[i] as f32).collect();
        rows.push((
            patina_core::Detection {
                nucleus: ring,
                parent: Some(parent.to_owned()),
                ..Default::default()
            },
            vals,
        ));
    }
    Ok((columns, rows))
}

/// Points on each cell's ellipse: round at any zoom, small to keep.
const ELLIPSE_POINTS: usize = 12;

/// Replace a layer's features in a slide's stored annotations: those with
/// the layer's tag go, the new ones are appended. Other annotations stay.
pub fn merge(stored: &Value, tag: &str, new: &Value) -> Value {
    let mut features: Vec<Value> = stored["features"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter(|f| f["properties"]["catalogLayer"].as_str() != Some(tag))
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    if let Some(a) = new["features"].as_array() {
        features.extend(a.iter().cloned());
    }
    json!({"type": "FeatureCollection", "features": features})
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The details the app shows: the layer's own citation where it has
    /// one (TCGA nuclei), else the dataset's; licence likewise.
    /// A shape of two rings, one with a hole, and the tiles cut from it.
    #[test]
    fn outlines_in_csv_drop_tiles_and_split_rings() {
        let square = |x: f64, y: f64, s: f64, n: usize| {
            let side = |a: [f64; 2], b: [f64; 2]| {
                (0..n).map(move |i| {
                    let t = i as f64 / n as f64;
                    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
                })
            };
            let c = [[x, y], [x + s, y], [x + s, y + s], [x, y + s]];
            (0..4)
                .flat_map(|i| side(c[i], c[(i + 1) % 4]))
                .collect::<Vec<_>>()
        };
        let mut shapes = vec![
            [
                square(0.0, 0.0, 1000.0, 20),
                square(400.0, 400.0, 200.0, 5),
                square(9000.0, 9000.0, 600.0, 20),
            ]
            .concat(),
        ];
        shapes.extend((0..6).map(|i| square(100.0 * f64::from(i), 0.0, 100.0, 1)));
        let text: String = shapes
            .iter()
            .flat_map(|s| {
                let points = s.iter().map(|p| format!("{}, {}\n", p[0], p[1]));
                std::iter::once("X_base, Y_base\n".to_owned()).chain(points)
            })
            .collect();
        let got = read_outline_csv(&text).unwrap();
        let rings: Vec<usize> = got
            .iter()
            .map(|s| s.geometry["coordinates"].as_array().unwrap().len())
            .collect();
        assert_eq!(rings, [2, 1], "the hole goes with its outline: {got:?}");
        assert_eq!(got[0].group.as_deref(), Some("Tumor"));
        assert_eq!(
            got[1].geometry["coordinates"][0][0],
            json!([9000.0, 9000.0])
        );
        assert!(read_outline_csv("1, 2\n").is_err());
        assert!(read_outline_csv("X_base, Y_base\n1; 2\n").is_err());
        assert!(read_outline_csv("X_base, Y_base\n").unwrap().is_empty());
    }

    #[test]
    fn info_takes_the_dataset_s_licence_and_citation_where_the_layer_has_none() {
        let all = crate::builtin();
        let info = |e: &str, l: &str| {
            let entry = all.iter().find(|x| x.id == e).unwrap();
            entry.layers.iter().find(|x| x.id == l).unwrap().info(entry)
        };
        let c16 = info("camelyon16", "tumour-contours");
        assert_eq!(c16["licence"], "CC0-1.0");
        assert_eq!(c16["citation"], "doi:10.1001/jama.2017.14585");
        let uvm = info("tcga-uvm", "nuclei");
        assert_eq!(uvm["licence"], "CC-BY-4.0");
        assert!(
            uvm["citation"].as_str().unwrap().starts_with("Hou et al."),
            "{uvm}"
        );
        assert!(
            !info("orion-crc", "cells")["method"]
                .as_str()
                .unwrap()
                .is_empty()
        );
    }

    const XML: &str = r##"<?xml version="1.0"?>
<ASAP_Annotations>
  <Annotations>
    <Annotation Name="Annotation 0" Type="Polygon" PartOfGroup="Tumor" Color="#F4FA58">
      <Coordinates>
        <Coordinate Order="1" X="200" Y="100" />
        <Coordinate Order="0" X="100" Y="100" />
        <Coordinate Order="2" X="200" Y="200.5" />
      </Coordinates>
    </Annotation>
    <Annotation Name="Annotation 1" Type="Polygon" PartOfGroup="Exclusion" Color="#64FE2E">
      <Coordinates>
        <Coordinate Order="0" X="120" Y="120" />
        <Coordinate Order="1" X="150" Y="120" />
        <Coordinate Order="2" X="150" Y="150" />
      </Coordinates>
    </Annotation>
    <Annotation Name="Dot" Type="Dot" PartOfGroup="None">
      <Coordinates><Coordinate Order="0" X="5" Y="6" /></Coordinates>
    </Annotation>
  </Annotations>
  <AnnotationGroups>
    <Group Name="Tumor" PartOfGroup="None" Color="#FF0000"><Attributes /></Group>
  </AnnotationGroups>
</ASAP_Annotations>"##;

    #[test]
    fn reads_asap_xml_in_order_and_closed() {
        let s = read_asap(XML).unwrap();
        assert_eq!(s.len(), 3);
        assert_eq!(s[0].group.as_deref(), Some("Tumor"));
        assert_eq!(
            s[0].geometry["coordinates"][0],
            json!([
                [100.0, 100.0],
                [200.0, 100.0],
                [200.0, 200.5],
                [100.0, 100.0]
            ])
        );
        assert_eq!(
            s[2].geometry,
            json!({"type": "Point", "coordinates": [5.0, 6.0]})
        );
        assert_eq!(s[2].group, None, "PartOfGroup None is no group");
        assert!(read_asap("<Other/>").unwrap_err().contains("not ASAP"));
    }

    /// COBRA keeps two kinds of outline for a slide in two files, and its
    /// GeoJSON names the class in plain `class`.
    #[test]
    fn two_layers_of_one_role_keep_to_their_own_files() {
        let e = crate::find(&crate::builtin(), "cobra-resections")
            .unwrap()
            .clone();
        let o = |k: &str, size| crate::Object {
            key: format!("packages/resections/{k}"),
            size,
            etag: String::new(),
        };
        let lock = crate::resolve_listing(
            &e,
            &crate::Listing {
                objects: vec![
                    o("images/ab12.tif", 1000),
                    o("images/cd34.tif", 1000),
                    o("annotations/epidermis/polygons/ab12.geojson", 30),
                    o("annotations/tumor/masks/ab12.tif", 40),
                    o("annotations/tumor/polygons/ab12.geojson", 20),
                ],
                ..Default::default()
            },
        );
        for (layer, size, class) in [(0, 20, "tumor"), (1, 30, "epidermis")] {
            let l = &e.layers[layer];
            assert_eq!(l.row_for(&lock, "ab12").unwrap().size, size, "{}", l.id);
            assert!(l.row_for(&lock, "cd34").is_none());
            assert_eq!(l.covers(&lock), (1, size));
            let text = json!({"type": "FeatureCollection", "features": [{
                "type": "Feature", "properties": {"class": class},
                "geometry": {"type": "Polygon", "coordinates": [[[0, 0], [4, 0], [4, 4], [0, 0]]]}
            }]});
            let fc = l.features(&e, "ab12", &text.to_string()).unwrap();
            let p = &fc["features"][0]["properties"];
            assert_eq!(p["catalogLabel"]["published"], class, "{p}");
            let shown = p["classification"]["name"].as_str().unwrap();
            assert_eq!(shown.to_lowercase(), class);
        }
    }

    #[test]
    fn camelyon16_layer_becomes_locked_classed_features() {
        let c16 = crate::builtin()
            .into_iter()
            .find(|e| e.id == "camelyon16")
            .unwrap();
        let layer = &c16.layers[0];
        let fc = layer.features(&c16, "tumor_001", XML).unwrap();
        let f = fc["features"].as_array().unwrap();
        assert_eq!(f.len(), 3);
        assert_eq!(f[0]["id"], "catalog-camelyon16-tumour-contours-0");
        assert_eq!(f[0]["properties"]["classification"]["name"], "Tumor");
        assert_eq!(f[1]["properties"]["classification"]["name"], "Exclusion");
        // Named by class, not "Annotation 0" (N66).
        assert_eq!(f[0]["properties"]["name"], "Tumor 1");
        assert_eq!(f[1]["properties"]["name"], "Exclusion 1");
        assert_eq!(f[0]["properties"]["isLocked"], true);
        // The published label stays on the shape, with its standard term.
        assert_eq!(f[0]["properties"]["catalogLabel"]["published"], "Tumor");
        assert_eq!(f[0]["properties"]["catalogLabel"]["code"], "C9305");
        assert_eq!(f[1]["properties"]["catalogLabel"]["kind"], "cut-out");
        assert!(f[2]["properties"]["catalogLabel"].is_null());
        assert_eq!(
            f[0]["properties"]["catalogLayer"],
            "camelyon16/tumour-contours"
        );
        // Patina reads them as annotations.
        let lock = crate::Lock::parse(include_str!(
            "../../../catalog/locks/camelyon16@2016.1.lock.tsv"
        ))
        .unwrap();
        assert!(layer.row_for(&lock, "tumor_001").is_some());
        assert!(layer.row_for(&lock, "normal_001").is_none());
        let n = layer.coverage(&lock);
        assert!(n > 100 && n < 399, "{n}");
    }

    /// The view-only site makes the same features in its Worker
    /// (deploy/cloudflare/src/outlines.js); its tests read this file too.
    /// After a change here, change it there and run this with
    /// `PATINA_UPDATE_DOCS=1`.
    #[test]
    fn the_view_only_site_makes_the_same_features() {
        let dir = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../deploy/cloudflare/test/fixtures"
        );
        let xml = std::fs::read_to_string(format!("{dir}/outlines.xml")).unwrap();
        let c16 = crate::builtin()
            .into_iter()
            .find(|e| e.id == "camelyon16")
            .unwrap();
        let made = c16.layers[0].features(&c16, "tumor_001", &xml).unwrap();
        let path = format!("{dir}/outlines.json");
        if std::env::var_os("PATINA_UPDATE_DOCS").is_some() {
            let text = serde_json::to_string_pretty(&made).unwrap();
            std::fs::write(&path, text + "\n").unwrap();
        }
        let want: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(made, want);
    }

    /// Labels that look alike keep apart, and one nobody mapped keeps its
    /// name.
    #[test]
    fn tiger_labels_get_clean_classes() {
        let e = crate::builtin()
            .into_iter()
            .find(|e| e.id == "tiger")
            .unwrap();
        let of = |g: &str| {
            let xml = XML.replace("PartOfGroup=\"Tumor\"", &format!("PartOfGroup=\"{g}\""));
            let fc = e.layers[0].features(&e, "s", &xml).unwrap();
            fc["features"][0]["properties"]["classification"]["name"]
                .as_str()
                .unwrap()
                .to_owned()
        };
        assert_eq!(of("invasive tumor"), "Invasive tumor");
        assert_eq!(of("tumor-bulk"), "Tumor bulk");
        assert_eq!(of("tumor-associated stroma"), "Stroma");
        assert_eq!(of("inflamed stroma"), "Inflamed stroma");
        assert_eq!(of("something new"), "something new");
        // Single cells get no number.
        let xml = XML.replace("=\"Tumor\"", "=\"lymphocytes and plasma cells\"");
        let fc = e.layers[0].features(&e, "s", &xml).unwrap();
        assert!(fc["features"][0]["properties"]["name"].is_null(), "{fc}");
    }

    /// Every label row is about a layer the catalog has, at its version.
    #[test]
    fn label_rows_name_real_layers() {
        let all = crate::builtin();
        for m in patina_core::mapping::builtin() {
            let (id, version) = m.dataset.split_once('@').unwrap();
            let e = all.iter().find(|e| e.id == id).unwrap();
            assert_eq!(e.version, version, "{id}");
            for r in &m.labels {
                let l = e.layers.iter().find(|l| l.id == r.layer);
                let l = l.unwrap_or_else(|| panic!("{id}: no layer {}", r.layer));
                assert_eq!(l.detections(), r.source == labels::EVERY, "{id}/{}", l.id);
            }
        }
        for e in &all {
            for l in &e.layers {
                let tag = l.tag(&e.id);
                let mapped = patina_core::mapping::builtin().iter().any(|m| {
                    m.dataset.split('@').next() == Some(&e.id)
                        && m.labels.iter().any(|r| r.layer == l.id)
                });
                assert!(mapped, "{tag}: no labels in catalog/mappings/");
            }
        }
    }

    /// Every nuclei layer's table is about the slides its entry lists: IDC
    /// drew the outlines on those very images, so size and series agree.
    #[test]
    fn nuclei_layers_are_about_their_entry_s_own_slides() {
        let (mut entries, mut slides) = (0, 0);
        for e in crate::builtin() {
            let Some(l) = e.layers.iter().find(|l| l.id == "nuclei") else {
                continue;
            };
            let Some(images) = crate::table::table(&e).unwrap() else {
                assert_eq!(e.id, "tcga-uvm");
                continue;
            };
            assert!(l.on_request, "{}: hundreds of GB must be asked for", e.id);
            assert!(!e.usual_layers().iter().any(|l| l.id == "nuclei"));
            let nuclei = crate::table::layer_table(&l.table).unwrap();
            let by_series: std::collections::HashMap<&str, &Vec<String>> = images
                .rows
                .iter()
                .map(|r| (images.get(r, "series"), r))
                .collect();
            let mut seen = std::collections::BTreeSet::new();
            for r in &nuclei.rows {
                let image = by_series[nuclei.get(r, "image_series")];
                for c in ["case", "slide", "width", "height"] {
                    assert_eq!(nuclei.get(r, c), images.get(image, c), "{} {c}", e.id);
                }
                let slide = nuclei.get(r, "slide");
                assert!(seen.insert(slide), "{}: two layers for {slide}", e.id);
                assert_ne!(l.check_note(slide), "", "{} {slide}", e.id);
            }
            let lock = crate::resolve_table(&e).unwrap();
            let bytes = nuclei.rows.iter().map(|r| nuclei.get(r, "size"));
            let bytes: u64 = bytes.map(|s| s.parse::<u64>().unwrap()).sum();
            assert_eq!(l.covers(&lock), (nuclei.rows.len(), bytes), "{}", e.id);
            entries += 1;
            slides += nuclei.rows.len();
        }
        assert_eq!((entries, slides), (13, 6_003));
    }

    #[test]
    fn a_slide_with_too_many_nuclei_is_refused_before_the_download() {
        let all = crate::builtin();
        let e = all.iter().find(|e| e.id == "tcga-skcm").unwrap();
        let (l, lock) = (&e.layers[0], crate::resolve_table(e).unwrap());
        let ask = |slide: &str| {
            let row = l.row_for(&lock, slide).unwrap();
            l.too_many(&l.tag(&e.id), &row, patina_core::MOST_SENT)
        };
        let why = ask("TCGA-ER-A19M-01Z-00-DX1").unwrap();
        assert!(why.contains("6.2 million"), "{why}");
        assert_eq!(ask("TCGA-RP-A694-01Z-00-DX1"), None);
    }

    /// Whole tiles only: the makers left out some of the narrow ones at the
    /// right and lower edge. A maker who doesn't say where they looked, as
    /// ORION's, gives nothing.
    #[test]
    fn searched_is_whole_tiles_where_the_makers_state_them() {
        let all = crate::builtin();
        let layer = |e: &str, l: &str| {
            let entry = all.iter().find(|x| x.id == e).unwrap();
            entry.layers.iter().find(|x| x.id == l).unwrap().clone()
        };
        let uvm = layer("tcga-uvm", "nuclei");
        // 50,791 by 40,154 pixels.
        let slide = "TCGA-VD-AA8P-01Z-00-DX1";
        assert_eq!(uvm.searched(slide), Some([0, 0, 48_000, 40_000]));
        assert_eq!(uvm.searched("another"), None);
        assert!(!uvm.rejected(slide));
        assert!(layer("tcga-brca", "nuclei").rejected("TCGA-OL-A66H-01Z-00-DX1"));
        assert_eq!(layer("orion-crc", "cells").searched_tiles, None);

        let mut bad = layer("camelyon16", "tumour-contours");
        bad.searched_tiles = Some(4000);
        assert!(
            bad.check("camelyon16")
                .unwrap_err()
                .contains("searched_tiles")
        );
    }

    #[test]
    fn a_slide_s_check_is_the_makers_own() {
        let all = crate::builtin();
        let note = |id: &str, slide: &str| {
            let e = all.iter().find(|e| e.id == id).unwrap();
            e.layers[0].check_note(slide)
        };
        assert!(note("tcga-uvm", "TCGA-WC-A885-01Z-00-DX1").contains("did not check"));
        assert!(note("tcga-blca", "TCGA-2F-A9KO-01Z-00-DX1").contains("accepted"));
        assert!(note("tcga-blca", "TCGA-2F-A9KR-01Z-00-DX1").contains("not acceptable"));
        assert_eq!(note("tcga-uvm", "TCGA-WC-A885-01A-01-TS1"), "");
    }

    #[test]
    fn tcga_uvm_nuclei_come_from_their_layer_table() {
        let uvm = crate::builtin()
            .into_iter()
            .find(|e| e.id == "tcga-uvm")
            .unwrap();
        let layer = &uvm.layers[0];
        assert!(layer.detections());
        let lock = crate::Lock::parse(include_str!(
            "../../../catalog/locks/tcga-uvm@2026-12-13.lock.tsv"
        ))
        .unwrap();
        assert_eq!(layer.coverage(&lock), 62);
        let row = layer.row_for(&lock, "TCGA-WC-A885-01Z-00-DX1").unwrap();
        assert_eq!(
            row.url,
            "s3://idc-open-data/8990f561-69de-45a9-9229-2f0540213361/"
        );
        assert_eq!((row.size, row.action.as_str()), (49_723_062, "fetch"));
        assert_eq!(row.licence, "CC-BY-4.0");
        assert_eq!(layer.table_value(&row.slide, "width"), "83663");
        // Frozen sections have no nuclei layer.
        assert!(layer.row_for(&lock, "TCGA-WC-A885-01A-01-TS1").is_none());
        // A layer table must exist, and only
        // dicom-ann layers have a choice.
        let mut bad = layer.clone();
        bad.table = "nope.tsv".into();
        assert!(
            bad.check("x")
                .unwrap_err()
                .contains("no built-in layer table")
        );
        let mut bad = layer.clone();
        bad.becomes = "annotations".into();
        bad.searched_tiles = None;
        assert!(bad.check("x").is_ok());
        bad.format = "cell-table".into();
        assert!(bad.check("x").unwrap_err().contains("becomes detections"));
    }

    /// The bone marrow labels are about the slides the entry lists, and every
    /// slide has marked regions and at most one kind of cell boxes.
    #[test]
    fn bone_marrow_layers_are_about_their_entry_s_own_slides() {
        let all = crate::builtin();
        let e = all.iter().find(|e| e.id.starts_with("bonemarrow")).unwrap();
        let images = crate::table::table(e).unwrap().unwrap();
        let lock = crate::resolve_table(e).unwrap();
        let mut slides: std::collections::BTreeMap<&str, Vec<String>> = Default::default();
        for (id, covered, shapes) in [
            ("labelled-cells", 114, 28_459),
            ("unlabelled-cells", 97, 16_346),
            ("regions", 246, 815),
        ] {
            let l = e.layers.iter().find(|l| l.id == id).unwrap();
            assert!(!l.detections() && !l.on_request, "{id}");
            assert_eq!(l.coverage(&lock), covered, "{id}");
            let t = crate::table::layer_table(&l.table).unwrap();
            let mut n = 0;
            for r in &t.rows {
                let image = images.find("slide", t.get(r, "slide")).unwrap();
                assert_eq!(t.get(r, "image_series"), images.get(image, "series"));
                for c in ["case", "width", "height"] {
                    assert_eq!(t.get(r, c), images.get(image, c), "{id} {c}");
                }
                n += t.get(r, "annotations").parse::<usize>().unwrap();
                slides
                    .entry(id)
                    .or_default()
                    .push(t.get(r, "slide").to_owned());
            }
            assert_eq!(n, shapes, "{id}");
        }
        let unlabelled = &slides["unlabelled-cells"];
        assert!(
            slides["labelled-cells"]
                .iter()
                .all(|s| !unlabelled.contains(s))
        );
    }

    /// Labels put on single cells and spots carry a readable class and the
    /// published label, and no number that would cover the slide with names.
    #[test]
    fn hand_labelled_cells_are_named_by_class_alone() {
        let all = crate::builtin();
        let e = all.iter().find(|e| e.id.starts_with("bonemarrow")).unwrap();
        let shape = |g: &str| LayerShape {
            name: None,
            group: Some(g.into()),
            geometry: json!({"type": "Point", "coordinates": [1, 2]}),
        };
        let of = |id: &str, g: &str| {
            let l = e.layers.iter().find(|l| l.id == id).unwrap();
            l.features_of(e, "s", vec![shape(g)])["features"][0]["properties"].clone()
        };
        let p = of("labelled-cells", "lymphocytic_blast");
        assert_eq!(p["classification"]["name"], "Lymphoblast");
        assert_eq!(p["catalogLabel"]["published"], "lymphocytic_blast");
        assert_eq!(p["catalogLabel"]["code"], "15433008");
        assert!(p["name"].is_null());
        let p = of("labelled-cells", "technically_unfit");
        assert_eq!(p["classification"]["name"], "Picture not usable");
        assert!(p["name"].is_null() && p["catalogLabel"]["code"].is_null());
        assert_eq!(
            of("regions", "region_of_interest")["name"],
            "Region of interest 1"
        );
    }

    #[test]
    fn merge_replaces_only_the_layer() {
        let stored = json!({"type": "FeatureCollection", "features": [
            {"type": "Feature", "id": "mine", "properties": {}},
            {"type": "Feature", "id": "old", "properties": {"catalogLayer": "c/l"}},
        ]});
        let new = json!({"features": [{"type": "Feature", "id": "new", "properties": {"catalogLayer": "c/l"}}]});
        let m = merge(&stored, "c/l", &new);
        let ids: Vec<&str> = m["features"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, ["mine", "new"]);
    }

    #[test]
    fn reads_an_mcmicro_cell_table_as_ellipses() {
        let csv = "CellID,DAPI,CD3,X_centroid,Y_centroid,Area,MajorAxisLength,MinorAxisLength,Eccentricity,Solidity,Extent,Orientation\r\n\
                   1,100.5,7,50,60,30,20,10,0.86,0.9,0.7,0\r\n\
                   2,90,8,10,10,12,8,8,0,1,0.8,1.5707963267948966\n";
        let (cols, rows) = read_cell_table(csv.as_bytes(), "orion-crc/cells").unwrap();
        assert_eq!(
            cols,
            [
                "Cell: DAPI mean",
                "Cell: CD3 mean",
                "Cell: Area px^2",
                "Cell: Eccentricity",
                "Cell: Solidity"
            ]
        );
        assert_eq!(rows.len(), 2);
        let (d, v) = &rows[0];
        assert_eq!(v, &vec![100.5, 7.0, 30.0, 0.86, 0.9]);
        assert_eq!(d.parent.as_deref(), Some("orion-crc/cells"));
        assert_eq!(d.nucleus.len(), ELLIPSE_POINTS);
        // Orientation 0: the major axis (20 long) runs along the rows (y).
        let ys: Vec<f32> = d.nucleus.iter().map(|p| p[1]).collect();
        let xs: Vec<f32> = d.nucleus.iter().map(|p| p[0]).collect();
        let span = |v: &[f32]| {
            v.iter().cloned().fold(f32::MIN, f32::max) - v.iter().cloned().fold(f32::MAX, f32::min)
        };
        assert!((span(&ys) - 20.0).abs() < 0.01, "{ys:?}");
        assert!((span(&xs) - 10.0).abs() < 0.5, "{xs:?}");
    }

    #[test]
    fn a_cell_table_needs_its_centroids() {
        let e = read_cell_table("CellID,DAPI\n1,2\n".as_bytes(), "t").unwrap_err();
        assert!(e.contains("X_centroid"), "{e}");
    }
}
