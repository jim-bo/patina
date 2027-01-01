//! Radiology series for Patina.
//!
//! A CT or MR series arrives as a folder of DICOM files, one slice each.
//! [`scan`] finds the series in a file or folder and sorts each one's slices
//! along the slice normal in patient space (not by file name or instance
//! number, which scanners do not keep in order). [`decode_slice`] turns one
//! slice into modality values: stored values through Rescale Slope and
//! Intercept, so CT comes out in Hounsfield units. [`render`] maps those
//! to 8-bit grey with a window (width and centre) as DICOM's linear VOI
//! function defines it.
//!
//! Patient names, IDs and birth dates are never read into [`Series`], so
//! nothing here can show or log them.
//!
//! Decoding uses DICOM-rs, chosen in the R0 spike
//! (`spikes/r0-dicom-toolkits`). Its pure-Rust decoders cover uncompressed,
//! JPEG baseline and JPEG lossless; `patina-dicom-codecs` adds JPEG-LS and
//! 12-bit lossy JPEG. JPEG 2000 needs the `c-codecs` feature.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use dicom_dictionary_std::tags;
use dicom_object::{DefaultDicomObject, OpenFileOptions};
use serde::{Deserialize, Serialize};

pub mod anatomy;
pub mod contours;
pub mod idc;
pub mod label_map;
mod region;
pub mod seg;
pub mod source;
pub mod testing;

pub use contours::{Contours, Published};
pub use idc::IdcSource;
pub use patina_radiomics::Region;
pub use region::Measured;
pub use seg::Segmentation;
#[cfg(not(target_arch = "wasm32"))]
pub use source::DiskSource;
pub use source::{
    Early, Found, SeriesSource, Stored, header_from_json, headers_from_json, series_from_json,
};

/// What can go wrong reading a series.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}: {1}")]
    Io(PathBuf, std::io::Error),
    #[error("no radiology images found in {0}")]
    NoImages(PathBuf),
    #[error("{0}")]
    Unsupported(String),
    #[error("could not decode {0}: {1}")]
    Decode(PathBuf, String),
    /// A source could not list or fetch what was asked (a server's error).
    #[error("{0}")]
    Source(String),
}

pub type Result<T> = std::result::Result<T, Error>;

/// SOP classes that hold pixel data but are not slices of a series to
/// scroll: whole-slide microscopy (opened as slides), segmentations,
/// presentation states and reports.
const NOT_SLICES: &[&str] = &[
    "1.2.840.10008.5.1.4.1.1.77.1.6", // VL Whole Slide Microscopy
    "1.2.840.10008.5.1.4.1.1.11.1",   // Grayscale softcopy presentation state
];

/// SOP classes of outlines drawn on a scan, which [`Published`] reads.
const OUTLINES: &[&str] = &[
    "1.2.840.10008.5.1.4.1.1.66.4",  // Segmentation
    "1.2.840.10008.5.1.4.1.1.66.7",  // Label map segmentation
    "1.2.840.10008.5.1.4.1.1.481.3", // RT Structure Set
];

/// The most files [`scan`] reads, so pointing it at a home folder fails
/// quickly rather than reading every file on the disk.
pub const MAX_FILES: usize = 20_000;

/// How deep [`scan`] looks into sub-folders (patient/study/series is three).
const MAX_DEPTH: usize = 4;

/// A display window: values from `center - width/2` to `center + width/2`
/// map to black through white.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Window {
    pub width: f64,
    pub center: f64,
}

impl Window {
    pub const fn new(width: f64, center: f64) -> Self {
        Self { width, center }
    }
}

/// Named windows for a modality, as radiology viewers offer them. CT uses
/// the presets of the OHIF viewer that the Imaging Data Commons runs.
pub fn presets(modality: &str) -> &'static [(&'static str, Window)] {
    const CT: &[(&str, Window)] = &[
        ("Soft tissue", Window::new(400.0, 40.0)),
        ("Lung", Window::new(1500.0, -600.0)),
        ("Liver", Window::new(150.0, 90.0)),
        ("Bone", Window::new(2500.0, 480.0)),
        ("Brain", Window::new(80.0, 40.0)),
    ];
    match modality {
        "CT" => CT,
        _ => &[],
    }
}

/// Slices whose distances differ by more than this share are not even: a
/// slice is missing, or the scan was made in parts.
pub(crate) const UNEVEN: f64 = 0.1;

/// A distance in mm without needless zeros: 10, 2.5, 0.63.
fn mm(v: f64) -> String {
    let s = format!("{v:.2}");
    s.trim_end_matches('0').trim_end_matches('.').to_owned()
}

/// One slice of a [`Series`]: where its pixels are and where it sits.
#[derive(Debug, Clone, Serialize)]
pub struct Slice {
    /// Where its source finds the pixels: a file path on disk, the SOP
    /// Instance UID on a DICOMweb server, an object URL in a bucket.
    #[serde(skip)]
    pub key: String,
    pub sop_instance_uid: String,
    pub instance_number: Option<i32>,
    /// Image Position (Patient) of the first pixel, in mm. None if the file
    /// doesn't give it: nothing says where the slice is, then.
    pub position: Option<[f64; 3]>,
    /// Distance along the series normal, in mm: what slices sort by. None
    /// without a position, or where the files don't say which way the
    /// slices face.
    pub location: Option<f64>,
    pub slope: f64,
    pub intercept: f64,
    /// The file's own Window Center/Width, if it has one.
    pub window: Option<Window>,
}

/// One series, its slices sorted head to foot (or along whatever the
/// normal is), or by instance number if any of them gives no position.
#[derive(Debug, Clone, Serialize)]
pub struct Series {
    pub series_instance_uid: String,
    pub study_instance_uid: String,
    /// Frame of Reference UID: scans that share one give positions from the
    /// same point in the patient. Empty if the files don't say.
    #[serde(skip)]
    pub frame_of_reference: String,
    pub modality: String,
    pub description: String,
    pub body_part: String,
    pub rows: u32,
    pub cols: u32,
    /// Row spacing then column spacing, in mm (Pixel Spacing). None if the
    /// files don't give it: nothing on the scan can then be measured.
    pub pixel_spacing: Option<[f64; 2]>,
    /// Median distance between neighbouring slices, in mm.
    pub slice_spacing: Option<f64>,
    pub slice_thickness: Option<f64>,
    /// Image Orientation (Patient): row then column direction cosines.
    /// None if the files don't give it: nothing says which way the slices
    /// face, then.
    pub orientation: Option<[f64; 6]>,
    /// MONOCHROME1: low values are white.
    pub inverted: bool,
    /// 1 for greyscale. Colour series are found but do not decode yet.
    pub samples_per_pixel: u16,
    /// Bits Allocated, Bits Stored and Pixel Representation (signed),
    /// to read native frames a server has already decoded.
    pub bits_allocated: u16,
    pub bits_stored: u16,
    pub signed: bool,
    /// The files' code for what PET values are in (Units), such as `BQML`;
    /// empty if they don't say.
    pub units: String,
    /// Frames in the first file; above 1 is a multi-frame (enhanced)
    /// object, of which only the first frame decodes yet.
    pub frames: u32,
    pub slices: Vec<Slice>,
    /// Files of this series in no stack: a few images of another
    /// orientation or size, such as scouts. Counted on its largest stack.
    pub skipped: usize,
    /// The series holds other stacks too, so names say which way this
    /// one runs.
    pub several: bool,
}

impl Series {
    /// The window to start with: the file's own, else the first preset,
    /// else none (the caller works one out from the pixels).
    pub fn default_window(&self) -> Option<Window> {
        let mid = self.slices.get(self.slices.len() / 2);
        mid.and_then(|s| s.window)
            .or_else(|| presets(&self.modality).first().map(|p| p.1))
    }

    /// Size on screen of one pixel, width over height, from Pixel Spacing;
    /// square without it.
    pub fn pixel_aspect(&self) -> f64 {
        self.pixel_spacing.map_or(1.0, |[row, col]| col / row)
    }

    /// Neighbouring slices that are not as far apart as the others: the
    /// first of the two, from 0, and the distance in mm. Empty where the
    /// files don't say where the slices are.
    pub fn uneven(&self) -> Vec<(usize, f64)> {
        let Some(usual) = self.slice_spacing else {
            return Vec::new();
        };
        let pairs = self.slices.windows(2).enumerate();
        pairs
            .filter_map(|(k, s)| Some((k, s[1].location? - s[0].location?)))
            .filter(|(_, d)| (d - usual).abs() > usual * UNEVEN)
            .collect()
    }

    /// What a reader has to know about slices that are missing or unevenly
    /// spaced, naming them as they are counted on screen, from 1.
    pub fn spacing_note(&self) -> Option<String> {
        const NAMED: usize = 3;
        let uneven = self.uneven();
        let usual = self.slice_spacing?;
        let (first, _) = *uneven.first()?;
        let pair = |k: usize| format!("{} and {}", k + 1, k + 2);
        if uneven.iter().all(|(_, d)| *d < 0.01) {
            return Some(format!(
                "Some slices lie at the same place, the first of them {}. The series may hold \
                 more than one scan.",
                pair(first)
            ));
        }
        let wide = uneven.iter().all(|(_, d)| *d > usual);
        Some(match uneven.as_slice() {
            [(k, d)] => {
                let why = if wide { " A slice may be missing." } else { "" };
                let (d, usual) = (mm(*d), mm(usual));
                format!(
                    "Slices {} are {d} mm apart, the others {usual} mm.{why}",
                    pair(*k)
                )
            }
            some if wide && some.len() <= NAMED => {
                let all: Vec<String> = some
                    .iter()
                    .map(|(k, d)| format!("{} ({} mm)", pair(*k), mm(*d)))
                    .collect();
                format!(
                    "Slices {} are further apart than the others ({} mm). Slices may be missing.",
                    all.join(", "),
                    mm(usual)
                )
            }
            many => {
                let least = many.iter().map(|g| g.1).fold(usual, f64::min);
                let most = many.iter().map(|g| g.1).fold(usual, f64::max);
                format!(
                    "Slices are unevenly spaced, {} to {} mm apart. The first uneven ones are {}.",
                    mm(least),
                    mm(most),
                    pair(first)
                )
            }
        })
    }

    /// Whether values may lie between whole numbers, as PET's do.
    pub fn fractional(&self) -> bool {
        let part = |s: &Slice| s.slope.fract() != 0.0 || s.intercept.fract() != 0.0;
        self.slices.iter().any(part)
    }

    /// What a value on it is in: HU on CT, what the files say on PET. None
    /// if nothing says.
    pub fn unit(&self) -> Option<&str> {
        // The codes of DICOM PS3.3 C.8.9.1.1.3.
        Some(match (self.modality.as_str(), self.units.as_str()) {
            ("CT", _) => "HU",
            (_, "") => return None,
            (_, "BQML") => "Bq/mL",
            (_, "CNTS") => "counts",
            (_, "CPS") => "counts/s",
            (_, "PROPCNTS") => "proportional to counts",
            (_, "PROPCPS") => "proportional to counts/s",
            (_, "GML") => "g/mL",
            (_, "CM2ML") => "cm²/mL",
            (_, "CM2") => "cm²",
            (_, "PCNT") => "%",
            (_, "1CM") => "1/cm",
            (_, "MLG") => "mL/g",
            (_, "MLML") => "mL/mL",
            (_, "MLMING") => "mL/min/g",
            (_, "MLMINML") => "mL/min/mL",
            (_, "MGMINML") => "mg/min/mL",
            (_, "UMOLML") => "µmol/mL",
            (_, "UMOLMINML") => "µmol/min/mL",
            (_, "STDDEV") => "standard deviations",
            (_, "NONE") => "no unit",
            (_, other) => other,
        })
    }

    /// Said over a PET scan, whose values are easily taken for SUVs.
    pub fn unit_note(&self) -> Option<String> {
        if self.modality != "PT" {
            return None;
        }
        Some(match (self.units.as_str(), self.unit()) {
            // An SUV by body weight or by body surface.
            ("GML" | "CM2ML", Some(u)) => format!("Values: SUV, {u}"),
            (_, Some(u)) => format!("Values: {u}, not SUV"),
            (_, None) => "Values: unit not stated".to_owned(),
        })
    }

    /// A short name for lists and the window title.
    pub fn label(&self) -> String {
        let d = if self.description.is_empty() {
            "(no description)"
        } else {
            &self.description
        };
        let plane = self
            .plane()
            .filter(|_| self.several)
            .map_or_else(String::new, |p| format!(", {p}"));
        format!("{} {d}{plane}, {} slices", self.modality, self.slices.len())
    }

    /// Which way the slices run: axial, coronal or sagittal, whichever is
    /// nearest. None if the files don't say.
    pub fn plane(&self) -> Option<&'static str> {
        let n = normal(&self.orientation?).map(f64::abs);
        Some(if n[2] >= n[0] && n[2] >= n[1] {
            "axial"
        } else if n[1] >= n[0] {
            "coronal"
        } else {
            "sagittal"
        })
    }
}

/// Modality values of one slice, row by row.
#[derive(Debug, Clone)]
pub struct Plane {
    pub width: u32,
    pub height: u32,
    pub values: Values,
}

/// Values in the smallest type that holds them exactly: CT in Hounsfield
/// units fits `i16`; fractional rescales (PET, some MR) need `f32`.
#[derive(Debug, Clone)]
pub enum Values {
    I16(Vec<i16>),
    F32(Vec<f32>),
}

impl Plane {
    pub fn get(&self, x: u32, y: u32) -> Option<f32> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let i = (y * self.width + x) as usize;
        Some(match &self.values {
            Values::I16(v) => v[i] as f32,
            Values::F32(v) => v[i],
        })
    }

    /// About `most` of its values, spread over the slice; all if it has no
    /// more than that.
    pub fn sample(&self, most: usize) -> Vec<f32> {
        let n = self.width as usize * self.height as usize;
        let mut step = n.div_ceil(most.max(1)).max(1);
        // Not the same few columns on every row.
        while step > 1 && gcd(step, self.width as usize) > 1 {
            step += 1;
        }
        match &self.values {
            Values::I16(v) => v.iter().step_by(step).map(|&x| f32::from(x)).collect(),
            Values::F32(v) => v.iter().step_by(step).copied().collect(),
        }
    }

    /// Values at the `lo` and `hi` fractions of the sorted pixels (such as
    /// 0.01 and 0.99), for a window when the file has none.
    pub fn percentiles(&self, lo: f64, hi: f64) -> (f32, f32) {
        let mut v = self.sample(usize::MAX);
        if v.is_empty() {
            return (0.0, 1.0);
        }
        v.sort_by(f32::total_cmp);
        (at_share(&v, lo), at_share(&v, hi))
    }

    /// A window covering the 1st to 99th percentile.
    pub fn auto_window(&self) -> Window {
        auto_window(self.sample(usize::MAX))
    }
}

fn gcd(a: usize, b: usize) -> usize {
    if b == 0 { a } else { gcd(b, a % b) }
}

/// The value at a share of the way through `sorted`, which is not empty.
fn at_share(sorted: &[f32], share: f64) -> f32 {
    sorted[((sorted.len() - 1) as f64 * share.clamp(0.0, 1.0)).round() as usize]
}

/// A window covering the 1st to 99th percentile of `values`, or all of them
/// if those are the same. At least 1 wide for whole numbers; some PET has
/// values far below 1.
pub fn auto_window(mut values: Vec<f32>) -> Window {
    values.retain(|v| v.is_finite());
    if values.is_empty() {
        return Window::new(1.0, 0.5);
    }
    let whole = values.iter().all(|v| v.fract() == 0.0);
    values.sort_by(f32::total_cmp);
    let of = |lo, hi| (at_share(&values, lo), at_share(&values, hi));
    let (lo, hi) = match of(0.01, 0.99) {
        (lo, hi) if hi > lo => (lo, hi),
        _ => of(0.0, 1.0),
    };
    let width = match f64::from(hi) - f64::from(lo) {
        w if w <= 0.0 || (whole && w < 1.0) => 1.0,
        w => w,
    };
    Window::new(width, f64::from(lo) + width / 2.0)
}

/// 8-bit grey for `plane` through `window`: for whole numbers DICOM's linear
/// VOI function (PS3.3 C.11.2.1.2.1), whose half steps are half a whole
/// number; for others its exact one (C.11.2.1.3.2), which works at any
/// scale. `invert` flips it for MONOCHROME1.
pub fn render(plane: &Plane, window: Window, invert: bool) -> Vec<u8> {
    let v = match &plane.values {
        Values::I16(v) => v,
        Values::F32(v) => {
            let w = window.width.max(f64::MIN_POSITIVE);
            let lo = window.center - w / 2.0;
            let grey = |&x: &f32| {
                let y = ((f64::from(x) - lo) / w * 255.0).round().clamp(0.0, 255.0) as u8;
                if invert { 255 - y } else { y }
            };
            return v.iter().map(grey).collect();
        }
    };
    let w = window.width.max(1.0);
    let c = window.center;
    let lo = c - 0.5 - (w - 1.0) / 2.0;
    let hi = c - 0.5 + (w - 1.0) / 2.0;
    let map = |x: f64| -> u8 {
        let y = if x <= lo {
            0.0
        } else if x > hi {
            255.0
        } else {
            ((x - (c - 0.5)) / (w - 1.0).max(1e-9) + 0.5) * 255.0
        };
        let y = y.round().clamp(0.0, 255.0) as u8;
        if invert { 255 - y } else { y }
    };
    // A table over every i16 is 64 KB; cheaper than a multiply per pixel once
    // the slice has more than ~64k pixels.
    if v.len() > 65_536 {
        let lut: Vec<u8> = (i16::MIN..=i16::MAX).map(|x| map(f64::from(x))).collect();
        v.iter()
            .map(|&x| lut[(i32::from(x) - i32::from(i16::MIN)) as usize])
            .collect()
    } else {
        v.iter().map(|&x| map(f64::from(x))).collect()
    }
}

// ---------------------------------------------------------------------------
// Finding series

/// Whether `path` is (or holds) radiology DICOM: a DICOM file that is not a
/// whole-slide image, or a folder whose first DICOM file is one, past any
/// outlines. Cheap: it reads one file's header, and those of outlines before
/// it.
pub fn is_radiology(path: &Path) -> bool {
    let first = if path.is_dir() {
        first_dicom(path, 0)
    } else {
        Some(path.to_path_buf())
    };
    first
        .and_then(|f| read_header(&f).ok())
        .is_some_and(|h| h.is_slice())
}

/// Whether the file at `path` is DICOM of a scan: a slice, or a mask, contours
/// or a report. Slides and other photographs through a microscope are not, nor
/// is the list of files on a disc. Reads only a header.
pub fn is_scan_file(path: &Path) -> bool {
    /// Visible light images, whole-slide images among them.
    const PHOTOGRAPHS: &str = "1.2.840.10008.5.1.4.1.1.77.1.";
    /// A DICOMDIR.
    const CONTENTS: &str = "1.2.840.10008.1.3.10";
    has_dicm(path)
        && read_header(path)
            .is_ok_and(|h| !h.sop_class.starts_with(PHOTOGRAPHS) && h.sop_class != CONTENTS)
}

fn has_dicm(path: &Path) -> bool {
    use std::io::Read;
    let mut head = [0u8; 132];
    std::fs::File::open(path)
        .and_then(|mut f| f.read_exact(&mut head))
        .is_ok()
        && &head[128..132] == b"DICM"
}

fn sorted_entries(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            !p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with('.'))
        })
        .collect();
    v.sort();
    v
}

fn first_dicom(dir: &Path, depth: usize) -> Option<PathBuf> {
    let entries = sorted_entries(dir);
    for p in entries.iter().filter(|p| p.is_file()) {
        if has_dicm(p) && !read_header(p).is_ok_and(|h| h.is_outline()) {
            return Some(p.clone());
        }
    }
    if depth >= MAX_DEPTH {
        return None;
    }
    entries
        .iter()
        .filter(|p| p.is_dir())
        .find_map(|d| first_dicom(d, depth + 1))
}

fn collect(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    for p in sorted_entries(dir) {
        if out.len() >= MAX_FILES {
            return;
        }
        if p.is_dir() {
            if depth < MAX_DEPTH {
                collect(&p, depth + 1, out);
            }
        } else if has_dicm(&p) {
            out.push(p);
        }
    }
}

/// The header fields Patina needs from one image, however they were
/// read: a file's header ([`header_from_object`]) or DICOM JSON from a
/// DICOMweb server ([`header_from_json`]). Never patient details.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SliceHeader {
    /// What the source needs to fetch this image's pixels again (see
    /// [`Slice::key`]).
    pub key: String,
    pub sop_class: String,
    pub sop_instance: String,
    pub series: String,
    pub study: String,
    pub modality: String,
    pub description: String,
    pub body_part: String,
    pub instance: Option<i32>,
    pub rows: u32,
    pub cols: u32,
    pub samples: u16,
    pub frames: u32,
    pub bits_allocated: u16,
    pub bits_stored: u16,
    pub signed: bool,
    /// See [`Series::units`]. Lists kept from before it was read have none.
    #[serde(default)]
    pub units: String,
    /// See [`Series::frame_of_reference`]. Lists kept from before it was read
    /// have none.
    #[serde(default)]
    pub frame_of_reference: String,
    pub photometric: String,
    pub position: Option<[f64; 3]>,
    pub orientation: Option<[f64; 6]>,
    pub pixel_spacing: Option<[f64; 2]>,
    pub thickness: Option<f64>,
    pub slope: f64,
    pub intercept: f64,
    pub window: Option<Window>,
}

type Header = SliceHeader;

impl SliceHeader {
    /// An image of a series to scroll through, not a slide, mask, report
    /// or presentation state.
    pub fn is_slice(&self) -> bool {
        self.rows > 0
            && self.cols > 0
            && !self.is_outline()
            && !NOT_SLICES.contains(&self.sop_class.as_str())
    }

    /// Outlines drawn on a scan: a mask or radiotherapy contours.
    pub fn is_outline(&self) -> bool {
        OUTLINES.contains(&self.sop_class.as_str())
    }
}

fn text(obj: &DefaultDicomObject, tag: dicom_core::Tag) -> String {
    obj.element_opt(tag)
        .ok()
        .flatten()
        .and_then(|e| e.to_str().ok())
        .map(|s| s.trim_end_matches(['\0', ' ']).trim().to_owned())
        .unwrap_or_default()
}

fn floats(obj: &DefaultDicomObject, tag: dicom_core::Tag) -> Option<Vec<f64>> {
    obj.element_opt(tag)
        .ok()
        .flatten()
        .and_then(|e| e.to_multi_float64().ok())
}

fn float(obj: &DefaultDicomObject, tag: dicom_core::Tag) -> Option<f64> {
    floats(obj, tag).and_then(|v| v.first().copied())
}

fn int(obj: &DefaultDicomObject, tag: dicom_core::Tag) -> Option<i64> {
    obj.element_opt(tag)
        .ok()
        .flatten()
        .and_then(|e| e.to_int::<i64>().ok())
}

fn read_header(path: &Path) -> Result<Header> {
    let obj = OpenFileOptions::new()
        .read_until(tags::PIXEL_DATA)
        .open_file(path)
        .map_err(|e| Error::Decode(path.to_path_buf(), e.to_string()))?;
    Ok(header_from_object(
        &obj,
        path.to_string_lossy().into_owned(),
    ))
}

/// The header of a Part 10 file held in memory (pixels need not be there).
pub fn header_from_part10(bytes: &[u8], key: impl Into<String>) -> Result<SliceHeader> {
    let key = key.into();
    let obj = open_bytes(bytes, true).map_err(|e| Error::Decode(PathBuf::from(&key), e))?;
    Ok(header_from_object(&obj, key))
}

fn open_bytes(bytes: &[u8], header_only: bool) -> std::result::Result<DefaultDicomObject, String> {
    use dicom_object::file::ReadPreamble;
    let preamble = if bytes.len() >= 132 && &bytes[128..132] == b"DICM" {
        ReadPreamble::Always
    } else {
        ReadPreamble::Never
    };
    let o = OpenFileOptions::new().read_preamble(preamble);
    let o = if header_only {
        o.read_until(tags::PIXEL_DATA)
    } else {
        o
    };
    o.from_reader(bytes).map_err(|e| e.to_string())
}

/// The header fields of an opened file.
pub fn header_from_object(obj: &DefaultDicomObject, key: String) -> SliceHeader {
    let arr = |tag, n: usize| floats(obj, tag).filter(|v| v.len() >= n);
    let window = match (
        float(obj, tags::WINDOW_WIDTH),
        float(obj, tags::WINDOW_CENTER),
    ) {
        (Some(w), Some(c)) if w > 0.0 => Some(Window::new(w, c)),
        _ => None,
    };
    Header {
        key,
        sop_class: obj
            .meta()
            .media_storage_sop_class_uid()
            .trim_end_matches('\0')
            .to_owned(),
        sop_instance: text(obj, tags::SOP_INSTANCE_UID),
        series: text(obj, tags::SERIES_INSTANCE_UID),
        study: text(obj, tags::STUDY_INSTANCE_UID),
        modality: text(obj, tags::MODALITY),
        description: text(obj, tags::SERIES_DESCRIPTION),
        body_part: text(obj, tags::BODY_PART_EXAMINED),
        instance: int(obj, tags::INSTANCE_NUMBER).map(|v| v as i32),
        rows: int(obj, tags::ROWS).unwrap_or(0) as u32,
        cols: int(obj, tags::COLUMNS).unwrap_or(0) as u32,
        samples: int(obj, tags::SAMPLES_PER_PIXEL).unwrap_or(1) as u16,
        bits_allocated: int(obj, tags::BITS_ALLOCATED).unwrap_or(16) as u16,
        bits_stored: int(obj, tags::BITS_STORED)
            .or_else(|| int(obj, tags::BITS_ALLOCATED))
            .unwrap_or(16) as u16,
        signed: int(obj, tags::PIXEL_REPRESENTATION) == Some(1),
        units: text(obj, tags::UNITS),
        frame_of_reference: text(obj, tags::FRAME_OF_REFERENCE_UID),
        frames: int(obj, tags::NUMBER_OF_FRAMES).unwrap_or(1).max(1) as u32,
        photometric: text(obj, tags::PHOTOMETRIC_INTERPRETATION),
        position: arr(tags::IMAGE_POSITION_PATIENT, 3).map(|v| [v[0], v[1], v[2]]),
        orientation: arr(tags::IMAGE_ORIENTATION_PATIENT, 6)
            .map(|v| [v[0], v[1], v[2], v[3], v[4], v[5]]),
        pixel_spacing: arr(tags::PIXEL_SPACING, 2).map(|v| [v[0], v[1]]),
        thickness: float(obj, tags::SLICE_THICKNESS),
        slope: float(obj, tags::RESCALE_SLOPE)
            .filter(|s| *s != 0.0)
            .unwrap_or(1.0),
        intercept: float(obj, tags::RESCALE_INTERCEPT).unwrap_or(0.0),
        window,
    }
}

fn normal(o: &[f64; 6]) -> [f64; 3] {
    let (r, c) = ([o[0], o[1], o[2]], [o[3], o[4], o[5]]);
    [
        r[1] * c[2] - r[2] * c[1],
        r[2] * c[0] - r[0] * c[2],
        r[0] * c[1] - r[1] * c[0],
    ]
}

fn same_orientation(a: &[f64; 6], b: &[f64; 6]) -> bool {
    a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-3)
}

/// Find the series in a DICOM file or folder (searched up to four levels
/// deep, at most [`MAX_FILES`] files). For a single file, the series of
/// every DICOM file in its folder are returned, the file's own first.
/// Series come largest first.
pub fn scan(path: &Path) -> Result<Vec<Series>> {
    Ok(find(path)?.series)
}

/// As [`scan`], with the outlines that lie among the same files.
pub fn find(path: &Path) -> Result<Found> {
    let (dir, picked) = if path.is_dir() {
        (path.to_path_buf(), None)
    } else if path.is_file() {
        let dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
        (dir, Some(path.to_path_buf()))
    } else {
        return Err(Error::Io(
            path.to_path_buf(),
            std::io::Error::new(std::io::ErrorKind::NotFound, "not found"),
        ));
    };
    let mut files = Vec::new();
    if picked.is_some() {
        // A file's own folder only: its neighbours, not the whole tree.
        for p in sorted_entries(&dir) {
            if p.is_file() && has_dicm(&p) && files.len() < MAX_FILES {
                files.push(p);
            }
        }
    } else {
        collect(&dir, 0, &mut files);
    }
    let mut groups: BTreeMap<String, Vec<Header>> = BTreeMap::new();
    let mut picked_series = None;
    let mut outlines = Vec::new();
    for f in &files {
        match read_header(f) {
            Ok(h) if h.is_slice() => {
                if picked.as_deref() == Some(f.as_path()) {
                    picked_series = Some(h.series.clone());
                }
                groups.entry(h.series.clone()).or_default().push(h);
            }
            Ok(h) if h.is_outline() => outlines.push(Stored {
                key: h.key,
                title: h.description,
            }),
            Ok(_) => {}
            Err(e) => log::debug!("radiology scan: {e}"),
        }
    }
    let mut series: Vec<Series> = groups.into_values().flat_map(build_series).collect();
    if series.is_empty() {
        return Err(Error::NoImages(path.to_path_buf()));
    }
    let picked = picked.map(|p| p.to_string_lossy().into_owned());
    series.sort_by(|a, b| {
        // The stack the picked file is in, then the rest of its series.
        let first = |s: &Series| {
            let same = Some(&s.series_instance_uid) == picked_series.as_ref();
            let holds = same && s.slices.iter().any(|x| Some(&x.key) == picked.as_ref());
            (holds, same)
        };
        first(b)
            .cmp(&first(a))
            .then(b.slices.len().cmp(&a.slices.len()))
    });
    Ok(Found { series, outlines })
}

/// The series in a set of image headers from any source, largest first:
/// grouped by Series Instance UID, split into stacks and sorted along the
/// slice normal as [`scan`] does for files.
pub fn series_from_headers(headers: Vec<SliceHeader>) -> Vec<Series> {
    let mut groups: BTreeMap<String, Vec<Header>> = BTreeMap::new();
    for h in headers.into_iter().filter(SliceHeader::is_slice) {
        groups.entry(h.series.clone()).or_default().push(h);
    }
    let mut series: Vec<Series> = groups.into_values().flat_map(build_series).collect();
    series.sort_by_key(|s| std::cmp::Reverse(s.slices.len()));
    series
}

/// Fewest images of one orientation and size, beside the largest stack of
/// their series, that are a stack of their own rather than scouts.
const MIN_STACK: usize = 4;

/// The stacks of one series: its images by orientation and size, largest
/// first. Reformats often share one series UID (axial, coronal and
/// sagittal), and so do scouts and localizers; a handful of images is
/// taken for the latter and only counted, in the largest stack's
/// `skipped`.
fn build_series(headers: Vec<Header>) -> Vec<Series> {
    let key = |h: &Header| {
        (
            h.rows,
            h.cols,
            h.orientation
                .map(|o| o.map(|x| (x * 1000.0).round() as i64)),
        )
    };
    let mut by_key: BTreeMap<_, Vec<Header>> = BTreeMap::new();
    for h in headers {
        by_key.entry(key(&h)).or_default().push(h);
    }
    let mut stacks: Vec<Vec<Header>> = by_key.into_values().collect();
    stacks.sort_by_key(|s| std::cmp::Reverse(s.len()));
    let mut skipped = 0;
    let mut out = Vec::new();
    for (i, s) in stacks.into_iter().enumerate() {
        if i > 0 && s.len() < MIN_STACK {
            skipped += s.len();
        } else {
            out.extend(build_stack(s));
        }
    }
    let several = out.len() > 1;
    for s in &mut out {
        s.several = several;
    }
    if let Some(s) = out.first_mut() {
        s.skipped = skipped;
    }
    out
}

/// One stack: images of one series with the same orientation and size.
fn build_stack(kept: Vec<Header>) -> Option<Series> {
    let first = kept.first()?.clone();
    let orientation = first.orientation;
    let n = orientation.map(|o| normal(&o));
    let mut slices: Vec<Slice> = kept
        .iter()
        .filter(|h| match (h.orientation, orientation) {
            (Some(a), Some(b)) => same_orientation(&a, &b),
            _ => true,
        })
        .map(|h| Slice {
            key: h.key.clone(),
            sop_instance_uid: h.sop_instance.clone(),
            instance_number: h.instance,
            position: h.position,
            location: h
                .position
                .zip(n)
                .map(|(p, n)| p[0] * n[0] + p[1] * n[1] + p[2] * n[2]),
            slope: h.slope,
            intercept: h.intercept,
            window: h.window,
        })
        .collect();
    let locations: Option<Vec<f64>> = slices.iter().map(|s| s.location).collect();
    let slice_spacing = if let Some(mut at) = locations {
        slices.sort_by(|a, b| {
            let at = |s: &Slice| s.location.unwrap_or_default();
            at(a).total_cmp(&at(b))
        });
        at.sort_by(f64::total_cmp);
        let mut gaps: Vec<f64> = at
            .windows(2)
            .map(|w| w[1] - w[0])
            .filter(|d| *d > 1e-6)
            .collect();
        gaps.sort_by(f64::total_cmp);
        gaps.get(gaps.len() / 2).copied()
    } else {
        slices.sort_by_key(|s| s.instance_number.unwrap_or(0));
        None
    };
    Some(Series {
        series_instance_uid: first.series.clone(),
        study_instance_uid: first.study.clone(),
        frame_of_reference: first.frame_of_reference.clone(),
        modality: first.modality.clone(),
        description: first.description.clone(),
        body_part: first.body_part.clone(),
        rows: first.rows,
        cols: first.cols,
        pixel_spacing: first
            .pixel_spacing
            .filter(|s| s.iter().all(|mm| mm.is_finite() && *mm > 0.0)),
        slice_spacing,
        slice_thickness: first.thickness,
        orientation,
        inverted: first.photometric == "MONOCHROME1",
        samples_per_pixel: first.samples,
        bits_allocated: first.bits_allocated,
        bits_stored: first.bits_stored,
        signed: first.signed,
        units: first.units.clone(),
        frames: first.frames,
        skipped: 0,
        several: false,
        slices,
    })
}

// ---------------------------------------------------------------------------
// Decoding

/// Native little-endian frame bytes as stored values, masked and
/// sign-extended to Bits Stored (the R0 spike checked this against pydicom).
fn stored_values(
    bytes: &[u8],
    bits_alloc: u16,
    bits_stored: u16,
    signed: bool,
) -> Option<Vec<i64>> {
    let raw: Vec<u32> = match bits_alloc {
        8 => bytes.iter().map(|&b| u32::from(b)).collect(),
        16 => bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u32::from(u16::from_le_bytes(*c)))
            .collect(),
        32 => bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| u32::from_le_bytes(*c))
            .collect(),
        _ => return None,
    };
    let bits = bits_stored.clamp(1, 32);
    let mask: u32 = if bits >= 32 {
        u32::MAX
    } else {
        (1u32 << bits) - 1
    };
    Some(
        raw.into_iter()
            .map(|v| {
                let v = v & mask;
                if signed && bits < 32 && v & (1 << (bits - 1)) != 0 {
                    i64::from(v) - (1i64 << bits)
                } else if signed && bits == 32 {
                    i64::from(v as i32)
                } else {
                    i64::from(v)
                }
            })
            .collect(),
    )
}

fn decode_error(path: &Path, e: &dicom_pixeldata::Error) -> Error {
    let why = std::error::Error::source(e)
        .map(|s| format!(" ({s})"))
        .unwrap_or_default();
    Error::Decode(path.to_owned(), format!("{e}{why}"))
}

/// The pixels of one slice, as a source delivers them.
pub enum SlicePixels {
    /// A whole Part 10 file (any transfer syntax this build decodes).
    Part10(Vec<u8>),
    /// The first frame already decoded to native little-endian stored
    /// values, as WADO-RS gives frames when asked for Explicit VR Little
    /// Endian: read with the series' bits and sign.
    Native(Vec<u8>),
}

/// Decode slice `index` of `series` from its file on disk.
pub fn decode_slice(series: &Series, index: usize) -> Result<Plane> {
    let slice = series
        .slices
        .get(index)
        .ok_or_else(|| Error::Unsupported(format!("no slice {index}")))?;
    let path = PathBuf::from(&slice.key);
    let bytes = std::fs::read(&path).map_err(|e| Error::Io(path.clone(), e))?;
    decode_pixels(series, index, SlicePixels::Part10(bytes))
}

/// Turn slice `index`'s pixels, however they arrived, into modality
/// values: stored values through its Rescale Slope and Intercept.
pub fn decode_pixels(series: &Series, index: usize, pixels: SlicePixels) -> Result<Plane> {
    let slice = series
        .slices
        .get(index)
        .ok_or_else(|| Error::Unsupported(format!("no slice {index}")))?;
    let (w, h) = (series.cols, series.rows);
    let n = (w as usize) * (h as usize);
    let mut stored = match pixels {
        SlicePixels::Part10(bytes) => {
            let (pw, ph, stored) = part10_stored(&slice.key, &bytes)?;
            if (pw, ph) != (w, h) {
                return Err(Error::Decode(
                    PathBuf::from(&slice.key),
                    format!("{pw} x {ph} where the series is {w} x {h}"),
                ));
            }
            stored
        }
        SlicePixels::Native(bytes) => {
            if series.samples_per_pixel != 1 {
                return Err(colour());
            }
            stored_values(
                &bytes,
                series.bits_allocated,
                series.bits_stored,
                series.signed,
            )
            .ok_or_else(|| {
                Error::Unsupported(format!("{} bits allocated", series.bits_allocated))
            })?
        }
    };
    // Multi-frame files: the first frame only, for now.
    stored.truncate(n);
    if stored.len() < n {
        return Err(Error::Decode(
            PathBuf::from(&slice.key),
            "pixel data is shorter than rows × columns".into(),
        ));
    }
    Ok(to_plane(w, h, &stored, slice.slope, slice.intercept))
}

fn colour() -> Error {
    Error::Unsupported("colour images (ultrasound, screenshots) are not supported yet".into())
}

/// Columns, rows and stored values of a Part 10 file's first frame.
fn part10_stored(key: &str, bytes: &[u8]) -> Result<(u32, u32, Vec<i64>)> {
    use dicom_pixeldata::PixelDecoder;
    let path = PathBuf::from(key);
    let obj = open_bytes(bytes, false).map_err(|e| Error::Decode(path.clone(), e))?;
    #[cfg(not(target_arch = "wasm32"))]
    let native;
    let px = match obj.decode_pixel_data() {
        Ok(px) => px,
        #[cfg(target_arch = "wasm32")]
        Err(e) => return Err(decode_error(&path, &e)),
        // JPEG-LS and 12-bit JPEG, which DICOM-rs's Rust codecs do not read.
        #[cfg(not(target_arch = "wasm32"))]
        Err(e) => {
            let frame = patina_dicom_codecs::decode_frame(&obj, 1)
                .map_err(|e| Error::Decode(path.clone(), e.to_string()))?
                .ok_or_else(|| decode_error(&path, &e))?;
            native = frame.into_object(&obj);
            native
                .decode_pixel_data()
                .map_err(|e| decode_error(&path, &e))?
        }
    };
    if px.samples_per_pixel() != 1 {
        return Err(colour());
    }
    let signed = matches!(
        px.pixel_representation(),
        dicom_pixeldata::PixelRepresentation::Signed
    );
    let stored = stored_values(px.data(), px.bits_allocated(), px.bits_stored(), signed)
        .ok_or_else(|| Error::Unsupported(format!("{} bits allocated", px.bits_allocated())))?;
    Ok((px.columns(), px.rows(), stored))
}

fn to_plane(width: u32, height: u32, stored: &[i64], m: f64, b: f64) -> Plane {
    let integral = m.fract() == 0.0 && b.fract() == 0.0;
    let values = if integral {
        let out: Vec<i64> = stored.iter().map(|&v| v * m as i64 + b as i64).collect();
        if out
            .iter()
            .all(|&v| (i64::from(i16::MIN)..=i64::from(i16::MAX)).contains(&v))
        {
            Values::I16(out.into_iter().map(|v| v as i16).collect())
        } else {
            Values::F32(out.into_iter().map(|v| v as f32).collect())
        }
    } else {
        Values::F32(stored.iter().map(|&v| (v as f64 * m + b) as f32).collect())
    };
    Plane {
        width,
        height,
        values,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slide_kept_as_dicom_is_no_scan_file() {
        let tmp = tempfile::tempdir().unwrap();
        let p = testing::Phantom {
            slices: 1,
            size: 16,
            ..Default::default()
        };
        let ct = testing::write_phantom(tmp.path(), &p).unwrap().remove(0);
        let class = |uid: &str| {
            let mut obj = dicom_object::open_file(&ct).unwrap();
            obj.update_meta(|m| m.media_storage_sop_class_uid = uid.into());
            let to = tmp.path().join("other.dcm");
            obj.write_to_file(&to).unwrap();
            is_scan_file(&to)
        };
        assert!(is_scan_file(&ct));
        assert!(class("1.2.840.10008.5.1.4.1.1.66.4"), "a mask");
        assert!(!class("1.2.840.10008.5.1.4.1.1.77.1.6"), "a slide");
        let text = tmp.path().join("notes.dcm");
        std::fs::write(&text, "not DICOM").unwrap();
        assert!(!is_scan_file(&text));
    }

    #[test]
    fn linear_voi_matches_the_standard() {
        let plane = Plane {
            width: 5,
            height: 1,
            values: Values::I16(vec![-1000, -160, 40, 240, 1000]),
        };
        let g = render(&plane, Window::new(400.0, 40.0), false);
        assert_eq!(g[0], 0);
        assert_eq!(g[1], 0);
        assert_eq!(g[2], 128);
        assert_eq!(g[3], 255);
        assert_eq!(g[4], 255);
        assert_eq!(render(&plane, Window::new(400.0, 40.0), true)[0], 255);
    }

    #[test]
    fn lut_and_direct_paths_agree() {
        let v: Vec<i16> = (0..70_000).map(|i| (i % 4000 - 2000) as i16).collect();
        let big = Plane {
            width: 70_000,
            height: 1,
            values: Values::I16(v.clone()),
        };
        let small: Vec<u8> = v
            .chunks(1000)
            .flat_map(|c| {
                render(
                    &Plane {
                        width: c.len() as u32,
                        height: 1,
                        values: Values::I16(c.to_vec()),
                    },
                    Window::new(350.0, 50.0),
                    false,
                )
            })
            .collect();
        assert_eq!(render(&big, Window::new(350.0, 50.0), false), small);
    }

    #[test]
    fn sign_extension() {
        // 12 bits stored, signed: 0xFFF is -1, 0x800 is -2048.
        let bytes = [0xFF, 0x0F, 0x00, 0x08, 0x01, 0x00];
        assert_eq!(
            stored_values(&bytes, 16, 12, true).unwrap(),
            vec![-1, -2048, 1]
        );
        assert_eq!(
            stored_values(&bytes, 16, 12, false).unwrap(),
            vec![4095, 2048, 1]
        );
    }
}
