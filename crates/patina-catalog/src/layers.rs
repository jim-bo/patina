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
//! rather than annotations: there are hundreds of thousands per slide.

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
    /// A layer table naming each slide's file instead of the lock (see the
    /// module notes); empty when the files are in the lock.
    #[serde(default)]
    pub table: String,
    /// The files' format: `asap-xml` (ASAP / CAMELYON), `geojson`, or
    /// `dicom-ann` (DICOM bulk annotations).
    pub format: String,
    /// What they become in Patina: `annotations`, or `detections` for
    /// `dicom-ann` layers.
    #[serde(default = "annotations")]
    pub becomes: String,
    /// The source's group or class names mapped to Patina classes; names
    /// not listed keep their own name.
    #[serde(default)]
    pub classes: std::collections::BTreeMap<String, String>,
    /// Licence when it differs from the dataset's.
    #[serde(default)]
    pub licence: String,
    #[serde(default)]
    pub description: String,
}

fn annotations() -> String {
    "annotations".into()
}

/// The formats a layer may use.
pub const FORMATS: &[&str] = &["asap-xml", "geojson", "dicom-ann"];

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
        let want = if self.format == "dicom-ann" {
            "detections"
        } else {
            "annotations"
        };
        if self.becomes != want {
            return Err(format!(
                "{entry}/{}: a {} layer becomes {want}, not {:?}",
                self.id, self.format, self.becomes
            ));
        }
        if !self.table.is_empty() {
            crate::table::layer_table(&self.table)
                .map_err(|e| format!("{entry}/{}: {e}", self.id))?;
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

    /// The layer's file for one slide: a row of the lock, or one made from
    /// the layer table.
    pub fn row_for(&self, lock: &Lock, slide: &str) -> Option<LockRow> {
        if self.table.is_empty() {
            return lock
                .rows
                .iter()
                .find(|r| r.role == self.role && r.slide == slide)
                .cloned();
        }
        self.table_rows().into_iter().find(|r| r.slide == slide)
    }

    /// The layer table's rows as lock rows: each an IDC series folder,
    /// fetched (not streamed) and checked by the size the table gives.
    pub fn table_rows(&self) -> Vec<LockRow> {
        let Ok(t) = crate::table::layer_table(&self.table) else {
            return Vec::new();
        };
        t.rows
            .iter()
            .map(|r| {
                let series = t.get(r, "series");
                LockRow {
                    key: format!("{series}/"),
                    url: format!("s3://idc-open-data/{series}/"),
                    size: t.get(r, "size").parse().unwrap_or(0),
                    checksum: String::new(),
                    case: t.get(r, "case").to_owned(),
                    slide: t.get(r, "slide").to_owned(),
                    role: self.role.clone(),
                    dataset: String::new(),
                    stain: String::new(),
                    licence: self.licence.clone(),
                    action: "fetch".into(),
                }
            })
            .collect()
    }

    /// The layer table's value of `column` for `slide` ("" when none), such
    /// as the size of the image the annotations were drawn on.
    pub fn table_value(&self, slide: &str, column: &str) -> String {
        crate::table::layer_table(&self.table)
            .ok()
            .and_then(|t| {
                t.rows
                    .iter()
                    .find(|r| t.get(r, "slide") == slide)
                    .map(|r| t.get(r, column).to_owned())
            })
            .unwrap_or_default()
    }

    /// How many of the lock's slides the layer covers.
    pub fn coverage(&self, lock: &Lock) -> usize {
        let have: std::collections::BTreeSet<String> = if self.table.is_empty() {
            lock.rows
                .iter()
                .filter(|r| r.role == self.role)
                .map(|r| r.slide.clone())
                .collect()
        } else {
            self.table_rows().into_iter().map(|r| r.slide).collect()
        };
        lock.rows
            .iter()
            .filter(|r| r.role == "slide" && have.contains(&r.slide))
            .count()
    }

    /// The layer's file for one slide, read, as a GeoJSON
    /// `FeatureCollection` ready to add to the slide's annotations.
    pub fn features(&self, entry: &Entry, slide: &str, text: &str) -> Result<Value, String> {
        let shapes = match self.format.as_str() {
            "asap-xml" => read_asap(text)?,
            "geojson" => read_geojson(text)?,
            f => return Err(format!("unknown format {f}")),
        };
        let tag = self.tag(&entry.id);
        let licence = if self.licence.is_empty() {
            &entry.licence
        } else {
            &self.licence
        };
        let features: Vec<Value> = shapes
            .into_iter()
            .enumerate()
            .map(|(i, s)| {
                let class = s
                    .group
                    .as_deref()
                    .map(|g| self.classes.get(g).cloned().unwrap_or_else(|| g.to_owned()));
                let mut props = json!({
                    "objectType": "annotation",
                    "isLocked": true,
                    "catalogLayer": tag,
                    "patina": {
                        "author": self.maker,
                        "description": format!(
                            "{} from {} {} ({licence}), slide {slide}",
                            self.title, entry.title, entry.version
                        ),
                    },
                });
                if let Some(n) = &s.name {
                    props["name"] = n.clone().into();
                }
                if let Some(c) = class {
                    props["classification"] = json!({"name": c, "color": class_color(&c)});
                }
                json!({
                    "type": "Feature",
                    "id": format!("catalog-{}-{}-{i}", entry.id, self.id),
                    "geometry": s.geometry,
                    "properties": props,
                })
            })
            .collect();
        Ok(json!({"type": "FeatureCollection", "features": features}))
    }
}

/// Patina's colour for the classes layers use, so they match the defaults.
fn class_color(name: &str) -> [u8; 3] {
    match name {
        "Tumor" => [200, 0, 0],
        "Stroma" => [150, 200, 150],
        "Necrosis" => [50, 50, 50],
        "Exclusion" => [0, 120, 200],
        _ => [255, 200, 0],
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

/// GeoJSON features: geometry kept, the class (`classification.name`) as
/// the group.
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
            group: f["properties"]["classification"]["name"]
                .as_str()
                .map(str::to_owned),
            geometry: f["geometry"].clone(),
        })
        .collect())
}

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
    <Annotation Name="Annotation 1" Type="Polygon" PartOfGroup="_2" Color="#64FE2E">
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
        assert_eq!(f[0]["properties"]["isLocked"], true);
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
        // A layer table must exist, and dicom-ann layers become detections.
        let mut bad = layer.clone();
        bad.table = "nope.tsv".into();
        assert!(
            bad.check("x")
                .unwrap_err()
                .contains("no built-in layer table")
        );
        let mut bad = layer.clone();
        bad.becomes = "annotations".into();
        assert!(bad.check("x").unwrap_err().contains("becomes detections"));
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
}
