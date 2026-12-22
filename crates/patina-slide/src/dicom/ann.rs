//! DICOM Microscopy Bulk Simple Annotations (modality `ANN`): the form in
//! which the Imaging Data Commons publishes nuclei outlines and other
//! machine-made labels for its slides.
//!
//! One file holds one or more *annotation groups*. A group has a label, a
//! graphic type and all its shapes' points in one flat list of floats
//! (`PointCoordinatesData`, or `DoublePointCoordinatesData`), with polygons
//! and polylines cut out of it by `LongPrimitivePointIndexList` (1-based
//! positions in the list of values). Measurements, such as each nucleus's
//! area, come per group as one value per annotation. With the `2D`
//! coordinate type the points are (column, row) in the referenced image's
//! total pixel matrix, that is level-0 pixels.

use super::{Elem, Reader, Short, Tag, Value, bad, find, is_dicom, items, text, unsupported};
use patina_core::Result;

/// A whole bulk annotations file.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct BulkAnnotations {
    /// `2D` (image pixels) or `3D` (slide coordinates; not read).
    pub coordinate_type: String,
    /// The slide's container id (barcode), if given.
    pub container: Option<String>,
    /// Series instance UID of the image the annotations were drawn on.
    pub referenced_series: Option<String>,
    /// Who made it (`Manufacturer`) and with what (`ManufacturerModelName`).
    pub manufacturer: Option<String>,
    pub model: Option<String>,
    pub groups: Vec<AnnotationGroup>,
}

/// One annotation group.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct AnnotationGroup {
    pub label: String,
    /// `POINT`, `POLYLINE`, `POLYGON`, `RECTANGLE` or `ELLIPSE`.
    pub graphic: String,
    /// `AUTOMATIC`, `SEMIAUTOMATIC` or `MANUAL`.
    pub generation: String,
    /// What the annotations are (the property type's code meaning, such as
    /// "Nucleus").
    pub property: Option<String>,
    pub algorithm: Option<String>,
    /// One point list per annotation, in pixels.
    pub shapes: Vec<Vec<[f32; 2]>>,
    pub measurements: Vec<Measurement>,
}

/// One measurement of a group: a value per annotation (NaN where the file
/// gives none).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Measurement {
    /// The concept's code meaning, such as "Area".
    pub name: String,
    /// The UCUM unit code, such as `um2`.
    pub unit: String,
    pub values: Vec<f32>,
}

const COORDINATE_TYPE: Tag = (0x006A, 0x0001);
const GROUPS: Tag = (0x006A, 0x0002);
const GROUP_LABEL: Tag = (0x006A, 0x0005);
const GENERATION: Tag = (0x006A, 0x0007);
const PROPERTY_TYPE: Tag = (0x006A, 0x000A);
const ALGORITHM_ID: Tag = (0x006A, 0x0008);
const ALGORITHM_NAME: Tag = (0x0066, 0x0036);
const COUNT: Tag = (0x006A, 0x000C);
const GRAPHIC: Tag = (0x0070, 0x0023);
const POINTS_F32: Tag = (0x0066, 0x0016);
const POINTS_F64: Tag = (0x0066, 0x0022);
const INDEX_LIST: Tag = (0x0066, 0x0040);
const MEASUREMENTS: Tag = (0x0066, 0x0121);
const CONCEPT_NAME: Tag = (0x0040, 0xA043);
const UNITS: Tag = (0x0040, 0x08EA);
const VALUES_SEQ: Tag = (0x0066, 0x0132);
const VALUES: Tag = (0x0066, 0x0125);
const ANNOTATION_INDEX: Tag = (0x0066, 0x0130);
const CODE_VALUE: Tag = (0x0008, 0x0100);
const CODE_MEANING: Tag = (0x0008, 0x0104);
const CONTAINER: Tag = (0x0040, 0x0512);
const REFERENCED_SERIES: Tag = (0x0008, 0x1115);
const SERIES_UID: Tag = (0x0020, 0x000E);
const MODALITY: Tag = (0x0008, 0x0060);
const MANUFACTURER: Tag = (0x0008, 0x0070);
const MODEL: Tag = (0x0008, 0x1090);

fn bytes(elems: &[Elem], tag: Tag) -> Option<&[u8]> {
    match find(elems, tag)? {
        Value::Bytes(b) => Some(b),
        Value::Items(_) => None,
    }
}

fn u32s(b: &[u8]) -> Vec<u32> {
    b.as_chunks::<4>()
        .0
        .iter()
        .map(|c| u32::from_le_bytes(*c))
        .collect()
}

fn f32s(b: &[u8]) -> Vec<f32> {
    b.as_chunks::<4>()
        .0
        .iter()
        .map(|c| f32::from_le_bytes(*c))
        .collect()
}

fn f64s(b: &[u8]) -> Vec<f32> {
    b.as_chunks::<8>()
        .0
        .iter()
        .map(|c| f64::from_le_bytes(*c) as f32)
        .collect()
}

/// The code meaning (or value) of the first item of a code sequence.
fn code(elems: &[Elem], tag: Tag, field: Tag) -> Option<String> {
    items(elems, tag).first().and_then(|i| text(i, field))
}

/// Read a bulk annotations file held in memory.
pub fn read_annotations(buf: &[u8]) -> Result<BulkAnnotations> {
    if !is_dicom(buf) {
        return Err(bad("not a DICOM file (no DICM at byte 128)"));
    }
    let mut r = Reader {
        b: buf,
        pos: 132,
        explicit: true,
        brief: false,
    };
    let mut meta = Vec::new();
    let short = |_: Short| bad("the file ends early");
    loop {
        let save = r.pos;
        let g = r.u16().map_err(short)?;
        r.pos = save;
        if g != 0x0002 {
            break;
        }
        let (tag, _, len) = r.header().map_err(short)?;
        let v = r.take(len as usize).map_err(short)?.to_vec();
        meta.push(Elem {
            tag,
            value: Value::Bytes(v),
        });
    }
    let ts = text(&meta, (0x0002, 0x0010)).ok_or_else(|| bad("no transfer syntax"))?;
    match ts.as_str() {
        super::TS_EXPLICIT => {}
        super::TS_IMPLICIT => r.explicit = false,
        _ => return Err(unsupported(format!("annotations in transfer syntax {ts}"))),
    }
    let (ds, _) = r.elements(Some(buf.len()), false).map_err(short)?;
    if let Some(m) = text(&ds, MODALITY)
        && m != "ANN"
    {
        return Err(bad(format!("modality {m}, not ANN (bulk annotations)")));
    }
    let coordinate_type = text(&ds, COORDINATE_TYPE).unwrap_or_default();
    if coordinate_type == "3D" {
        return Err(unsupported(
            "3D (slide coordinate) annotations; only 2D image annotations are read",
        ));
    }
    let mut groups = Vec::new();
    for g in items(&ds, GROUPS) {
        groups.push(group(g)?);
    }
    Ok(BulkAnnotations {
        coordinate_type,
        container: text(&ds, CONTAINER),
        referenced_series: items(&ds, REFERENCED_SERIES)
            .first()
            .and_then(|i| text(i, SERIES_UID)),
        manufacturer: text(&ds, MANUFACTURER),
        model: text(&ds, MODEL),
        groups,
    })
}

fn group(g: &[Elem]) -> Result<AnnotationGroup> {
    let label = text(g, GROUP_LABEL).unwrap_or_default();
    let graphic = text(g, GRAPHIC).unwrap_or_default();
    let count = bytes(g, COUNT)
        .map(u32s)
        .and_then(|v| v.first().copied())
        .ok_or_else(|| bad(format!("group {label:?}: no NumberOfAnnotations")))?
        as usize;
    let values = if let Some(b) = bytes(g, POINTS_F32) {
        f32s(b)
    } else if let Some(b) = bytes(g, POINTS_F64) {
        f64s(b)
    } else {
        return Err(bad(format!("group {label:?}: no point coordinates")));
    };
    let pts: Vec<[f32; 2]> = values.as_chunks::<2>().0.to_vec();
    let shapes = match graphic.as_str() {
        "POINT" | "RECTANGLE" | "ELLIPSE" => {
            let per = if graphic == "POINT" { 1 } else { 4 };
            if pts.len() != count * per {
                return Err(bad(format!(
                    "group {label:?}: {} points for {count} {graphic} annotations",
                    pts.len()
                )));
            }
            pts.chunks_exact(per).map(<[_]>::to_vec).collect()
        }
        "POLYGON" | "POLYLINE" => {
            let idx = bytes(g, INDEX_LIST)
                .map(u32s)
                .ok_or_else(|| bad(format!("group {label:?}: no point index list")))?;
            if idx.len() != count {
                return Err(bad(format!(
                    "group {label:?}: {} index entries for {count} annotations",
                    idx.len()
                )));
            }
            let mut out = Vec::with_capacity(count);
            for (k, &start) in idx.iter().enumerate() {
                // 1-based positions in the list of values (two per point).
                let s = (start as usize).saturating_sub(1);
                let e = idx.get(k + 1).map_or(values.len(), |&n| n as usize - 1);
                if !s.is_multiple_of(2) || e < s || e > values.len() {
                    return Err(bad(format!(
                        "group {label:?}: annotation {k} has a bad point index {start}"
                    )));
                }
                out.push(pts[s / 2..e / 2].to_vec());
            }
            out
        }
        other => return Err(unsupported(format!("graphic type {other:?}"))),
    };
    let mut measurements = Vec::new();
    for m in items(g, MEASUREMENTS) {
        let name = code(m, CONCEPT_NAME, CODE_MEANING).unwrap_or_default();
        let unit = code(m, UNITS, CODE_VALUE).unwrap_or_default();
        let Some(v) = items(m, VALUES_SEQ).first() else {
            continue;
        };
        let vals = bytes(v, VALUES).map(f32s).unwrap_or_default();
        let values = match bytes(v, ANNOTATION_INDEX).map(u32s) {
            Some(at) => {
                let mut out = vec![f32::NAN; count];
                for (i, x) in at.iter().zip(vals) {
                    if let Some(slot) = (*i as usize).checked_sub(1).and_then(|i| out.get_mut(i)) {
                        *slot = x;
                    }
                }
                out
            }
            None if vals.len() == count => vals,
            None => {
                return Err(bad(format!(
                    "group {label:?}: measurement {name:?} has {} values for {count} annotations",
                    vals.len()
                )));
            }
        };
        measurements.push(Measurement { name, unit, values });
    }
    Ok(AnnotationGroup {
        label,
        graphic,
        generation: text(g, GENERATION).unwrap_or_default(),
        property: code(g, PROPERTY_TYPE, CODE_MEANING),
        algorithm: items(g, ALGORITHM_ID)
            .first()
            .and_then(|i| text(i, ALGORITHM_NAME)),
        shapes,
        measurements,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn el(out: &mut Vec<u8>, g: u16, e: u16, vr: &[u8; 2], v: &[u8]) {
        out.extend_from_slice(&g.to_le_bytes());
        out.extend_from_slice(&e.to_le_bytes());
        out.extend_from_slice(vr);
        if matches!(vr, b"OB" | b"OF" | b"OD" | b"OL" | b"SQ" | b"UN" | b"UT") {
            out.extend_from_slice(&[0, 0]);
            out.extend_from_slice(&(v.len() as u32).to_le_bytes());
        } else {
            out.extend_from_slice(&(v.len() as u16).to_le_bytes());
        }
        out.extend_from_slice(v);
    }

    fn s(v: &str) -> Vec<u8> {
        let mut b = v.as_bytes().to_vec();
        if b.len() % 2 == 1 {
            b.push(b' ');
        }
        b
    }

    /// A sequence of defined-length items.
    fn seq(items: &[Vec<u8>]) -> Vec<u8> {
        let mut out = Vec::new();
        for i in items {
            out.extend_from_slice(&0xFFFEu16.to_le_bytes());
            out.extend_from_slice(&0xE000u16.to_le_bytes());
            out.extend_from_slice(&(i.len() as u32).to_le_bytes());
            out.extend_from_slice(i);
        }
        out
    }

    fn code_item(value: &str, meaning: &str) -> Vec<u8> {
        let mut i = Vec::new();
        el(&mut i, 0x0008, 0x0100, b"SH", &s(value));
        el(&mut i, 0x0008, 0x0104, b"LO", &s(meaning));
        i
    }

    /// Two polygons (a triangle and a square) and their areas, as the IDC
    /// nuclei files are laid out.
    fn file(indices: &[u32]) -> Vec<u8> {
        let mut out = vec![0u8; 128];
        out.extend_from_slice(b"DICM");
        let mut meta = Vec::new();
        el(&mut meta, 0x0002, 0x0010, b"UI", b"1.2.840.10008.1.2.1\0");
        el(
            &mut out,
            0x0002,
            0x0000,
            b"UL",
            &(meta.len() as u32).to_le_bytes(),
        );
        out.extend_from_slice(&meta);
        el(&mut out, 0x0008, 0x0060, b"CS", &s("ANN"));
        el(
            &mut out,
            0x0008,
            0x0070,
            b"LO",
            &s("Stony Brook University"),
        );
        let mut r = Vec::new();
        el(&mut r, 0x0020, 0x000E, b"UI", &s("1.2.3"));
        el(&mut out, 0x0008, 0x1115, b"SQ", &seq(&[r]));
        el(
            &mut out,
            0x0040,
            0x0512,
            b"LO",
            &s("TCGA-XX-0000-01Z-00-DX1"),
        );
        el(&mut out, 0x006A, 0x0001, b"CS", &s("2D"));
        let mut g = Vec::new();
        let pts: Vec<f32> = vec![
            10.0, 10.0, 20.0, 10.0, 15.0, 20.0, // triangle
            30.0, 30.0, 40.0, 30.0, 40.0, 40.0, 30.0, 40.0, // square
        ];
        let pb: Vec<u8> = pts.iter().flat_map(|x| x.to_le_bytes()).collect();
        el(&mut g, 0x0066, 0x0016, b"OF", &pb);
        let ib: Vec<u8> = indices.iter().flat_map(|x| x.to_le_bytes()).collect();
        el(&mut g, 0x0066, 0x0040, b"OL", &ib);
        let mut vals = Vec::new();
        let vb: Vec<u8> = [12.5f32, 25.0]
            .iter()
            .flat_map(|x| x.to_le_bytes())
            .collect();
        el(&mut vals, 0x0066, 0x0125, b"OF", &vb);
        let mut m = Vec::new();
        el(
            &mut m,
            0x0040,
            0x08EA,
            b"SQ",
            &seq(&[code_item("um2", "square micrometer")]),
        );
        el(
            &mut m,
            0x0040,
            0xA043,
            b"SQ",
            &seq(&[code_item("42798000", "Area")]),
        );
        el(&mut m, 0x0066, 0x0132, b"SQ", &seq(&[vals]));
        el(&mut g, 0x0066, 0x0121, b"SQ", &seq(&[m]));
        el(&mut g, 0x006A, 0x0005, b"LO", &s("Nuclei"));
        el(&mut g, 0x006A, 0x0007, b"CS", &s("AUTOMATIC"));
        let mut alg = Vec::new();
        el(&mut alg, 0x0066, 0x0036, b"LO", &s("Pan-Cancer-Nuclei-Seg"));
        el(&mut g, 0x006A, 0x0008, b"SQ", &seq(&[alg]));
        el(
            &mut g,
            0x006A,
            0x000A,
            b"SQ",
            &seq(&[code_item("84640000", "Nucleus")]),
        );
        el(&mut g, 0x006A, 0x000C, b"UL", &2u32.to_le_bytes());
        el(&mut g, 0x0070, 0x0023, b"CS", &s("POLYGON"));
        el(&mut out, 0x006A, 0x0002, b"SQ", &seq(&[g]));
        out
    }

    #[test]
    fn reads_polygons_and_their_measurements() {
        let a = read_annotations(&file(&[1, 7])).unwrap();
        assert_eq!(a.coordinate_type, "2D");
        assert_eq!(a.container.as_deref(), Some("TCGA-XX-0000-01Z-00-DX1"));
        assert_eq!(a.referenced_series.as_deref(), Some("1.2.3"));
        assert_eq!(a.manufacturer.as_deref(), Some("Stony Brook University"));
        let g = &a.groups[0];
        assert_eq!(
            (g.label.as_str(), g.graphic.as_str(), g.generation.as_str()),
            ("Nuclei", "POLYGON", "AUTOMATIC")
        );
        assert_eq!(g.property.as_deref(), Some("Nucleus"));
        assert_eq!(g.algorithm.as_deref(), Some("Pan-Cancer-Nuclei-Seg"));
        assert_eq!(g.shapes.len(), 2);
        assert_eq!(g.shapes[0], vec![[10.0, 10.0], [20.0, 10.0], [15.0, 20.0]]);
        assert_eq!(g.shapes[1].len(), 4);
        assert_eq!(g.measurements[0].name, "Area");
        assert_eq!(g.measurements[0].unit, "um2");
        assert_eq!(g.measurements[0].values, vec![12.5, 25.0]);
    }

    #[test]
    fn refuses_bad_annotation_files() {
        assert!(read_annotations(b"nope").is_err());
        // An index that is not at the start of a point.
        let e = read_annotations(&file(&[1, 6])).unwrap_err().to_string();
        assert!(e.contains("bad point index"), "{e}");
        // Fewer index entries than annotations.
        let e = read_annotations(&file(&[1])).unwrap_err().to_string();
        assert!(e.contains("index entries"), "{e}");
    }
}
