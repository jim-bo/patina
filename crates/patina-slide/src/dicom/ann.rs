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
//!
//! A slide can have six million nuclei, a file of 1.7 GB. So the points stay
//! in the file while the rest is read, and [`AnnotationGroup::shapes`] reads
//! them one annotation at a time.

use std::io::{BufReader, Read, Seek, SeekFrom};

use super::{
    Bytes, Elem, Reader, Short, Tag, Value, bad, find, is_dicom, items, text, unsupported,
};
use patina_types::Result;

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
    pub measurements: Vec<Measurement>,
    points: Points,
}

/// Where a group's points are in the file.
#[derive(Debug, Clone, PartialEq, Default)]
struct Points {
    at: u64,
    /// Doubles rather than floats.
    double: bool,
    /// Which point each annotation starts with, and the end of the last.
    starts: Vec<u32>,
}

impl AnnotationGroup {
    /// How many annotations there are.
    pub fn len(&self) -> usize {
        self.points.starts.len().saturating_sub(1)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Each annotation's points, in pixels, read as they are asked for from
    /// `file`, the one the group came from.
    pub fn shapes<R: Read + Seek>(
        &self,
        file: R,
    ) -> Result<impl Iterator<Item = Result<Vec<[f32; 2]>>>> {
        let size = if self.points.double { 16 } else { 8 };
        let first = self.points.starts.first().copied().unwrap_or(0);
        let mut file = BufReader::with_capacity(1 << 20, file);
        file.seek(SeekFrom::Start(self.points.at + u64::from(first) * size))?;
        // Each starts where the one before it ends.
        Ok(self.points.starts.windows(2).map(move |w| {
            let n = (w[1] - w[0]) as usize;
            let mut b = vec![0; n * size as usize];
            file.read_exact(&mut b)?;
            Ok(if self.points.double {
                pairs(b.as_chunks::<8>().0, |c| f64::from_le_bytes(*c) as f32)
            } else {
                pairs(b.as_chunks::<4>().0, |c| f32::from_le_bytes(*c))
            })
        }))
    }
}

fn pairs<const N: usize>(numbers: &[[u8; N]], of: impl Fn(&[u8; N]) -> f32) -> Vec<[f32; 2]> {
    let two = numbers.as_chunks::<2>().0.iter();
    two.map(|[x, y]| [of(x), of(y)]).collect()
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
        Value::Items(_) | Value::Far(..) => None,
    }
}

/// Reads a file through a small buffer, as headers are a few bytes each.
struct InFile<R> {
    file: BufReader<R>,
    at: u64,
    len: usize,
}

impl<R: Read + Seek> InFile<R> {
    fn new(mut file: R) -> Result<Self> {
        let len = file.seek(SeekFrom::End(0))?;
        file.seek(SeekFrom::Start(0))?;
        Ok(Self {
            file: BufReader::new(file),
            at: 0,
            len: usize::try_from(len).map_err(|_| bad("the file is too long"))?,
        })
    }
}

impl<R: Read + Seek> Bytes for InFile<R> {
    fn len(&self) -> usize {
        self.len
    }

    fn read_at(&mut self, at: usize, to: &mut [u8]) -> std::result::Result<(), Short> {
        let step = at as i64 - self.at as i64;
        self.file.seek_relative(step).map_err(|_| Short)?;
        self.at = at as u64;
        self.file.read_exact(to).map_err(|_| Short)?;
        self.at += to.len() as u64;
        Ok(())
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

/// Where a value left in the file is, and how long.
fn place(elems: &[Elem], tag: Tag) -> Option<(u64, u64)> {
    match find(elems, tag)? {
        Value::Far(at, len) => Some((*at, *len)),
        _ => None,
    }
}

/// The code meaning (or value) of the first item of a code sequence.
fn code(elems: &[Elem], tag: Tag, field: Tag) -> Option<String> {
    items(elems, tag).first().and_then(|i| text(i, field))
}

/// Read a bulk annotations file: everything but the points, which
/// [`AnnotationGroup::shapes`] reads.
pub fn read_annotations(file: impl Read + Seek) -> Result<BulkAnnotations> {
    let mut b = InFile::new(file)?;
    let mut head = [0; 132];
    if b.len < head.len() || b.read_at(0, &mut head).is_err() || !is_dicom(&head) {
        return Err(bad("not a DICOM file (no DICM at byte 128)"));
    }
    let len = b.len;
    let mut r = Reader {
        b,
        pos: head.len(),
        explicit: true,
        brief: false,
        leave: &[POINTS_F32, POINTS_F64],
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
        let v = r.take(len as usize).map_err(short)?;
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
    let (ds, _) = r.elements(Some(len), false).map_err(short)?;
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
    let (double, (at, len)) = if let Some(p) = place(g, POINTS_F32) {
        (false, p)
    } else if let Some(p) = place(g, POINTS_F64) {
        (true, p)
    } else {
        return Err(bad(format!("group {label:?}: no point coordinates")));
    };
    let values = len as usize / if double { 8 } else { 4 };
    let starts = match graphic.as_str() {
        "POINT" | "RECTANGLE" | "ELLIPSE" => {
            let per = if graphic == "POINT" { 1 } else { 4 };
            if Some(values / 2) != count.checked_mul(per) {
                return Err(bad(format!(
                    "group {label:?}: {} points for {count} {graphic} annotations",
                    values / 2
                )));
            }
            (0..=count).map(|i| (i * per) as u32).collect()
        }
        "POLYGON" | "POLYLINE" => {
            let mut idx = bytes(g, INDEX_LIST)
                .map(u32s)
                .ok_or_else(|| bad(format!("group {label:?}: no point index list")))?;
            if idx.len() != count {
                return Err(bad(format!(
                    "group {label:?}: {} index entries for {count} annotations",
                    idx.len()
                )));
            }
            // 1-based positions in the list of values (two per point).
            for k in 0..count {
                let s = (idx[k] as usize).saturating_sub(1);
                let e = idx
                    .get(k + 1)
                    .map_or(values, |&n| (n as usize).saturating_sub(1));
                if !s.is_multiple_of(2) || e < s || e > values {
                    return Err(bad(format!(
                        "group {label:?}: annotation {k} has a bad point index {}",
                        idx[k]
                    )));
                }
            }
            for i in &mut idx {
                *i = i.saturating_sub(1) / 2;
            }
            idx.push((values / 2) as u32);
            idx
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
        measurements,
        points: Points { at, double, starts },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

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
        let bytes = file(&[1, 7]);
        let a = read_annotations(Cursor::new(&bytes)).unwrap();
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
        assert_eq!(g.len(), 2);
        let shapes = g.shapes(Cursor::new(&bytes)).unwrap();
        let shapes: Vec<_> = shapes.map(Result::unwrap).collect();
        assert_eq!(shapes[0], vec![[10.0, 10.0], [20.0, 10.0], [15.0, 20.0]]);
        assert_eq!(
            shapes[1],
            vec![[30.0, 30.0], [40.0, 30.0], [40.0, 40.0], [30.0, 40.0]]
        );
        assert_eq!(g.measurements[0].name, "Area");
        assert_eq!(g.measurements[0].unit, "um2");
        assert_eq!(g.measurements[0].values, vec![12.5, 25.0]);
    }

    #[test]
    fn refuses_bad_annotation_files() {
        assert!(read_annotations(Cursor::new(b"nope")).is_err());
        // An index that is not at the start of a point.
        let e = read_annotations(Cursor::new(file(&[1, 6])))
            .unwrap_err()
            .to_string();
        assert!(e.contains("bad point index"), "{e}");
        // Fewer index entries than annotations.
        let e = read_annotations(Cursor::new(file(&[1])))
            .unwrap_err()
            .to_string();
        assert!(e.contains("index entries"), "{e}");
    }
}
