//! Where a series comes from. The slice viewer reads every series through
//! [`SeriesSource`], so the same view shows files on disk (desktop), a
//! study in a Patina server's DICOM archive (browser and phone, over
//! DICOMweb) or files read straight from a public bucket such as the
//! Imaging Data Commons' (patina.bio).
//!
//! A source lists the series it offers, built from their images' headers
//! with [`series_from_headers`], and the outlines kept beside them
//! ([`Stored`]). It fetches one slice's pixels, as a whole Part 10 file or as
//! a frame the server has already decoded ([`SlicePixels`]), or one file of
//! outlines. [`decode_pixels`] turns pixels into modality values; [`render`]
//! draws them.
//!
//! The trait is async so the browser build can fetch without blocking the
//! page. Native builds may block inside (disk reads), and callers there
//! drive it with a simple executor on a worker thread.
//!
//! [`render`]: crate::render

use async_trait::async_trait;
use serde_json::Value;

use crate::{Error, Plane, Result, Series, SliceHeader, SlicePixels, Window, series_from_headers};

/// A file of outlines kept with the scans: a mask (DICOM Segmentation) or
/// radiotherapy contours (RT Structure Set).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stored {
    /// How its source fetches it ([`SeriesSource::outline`]).
    pub key: String,
    /// Its series' description, which may be empty.
    pub title: String,
}

/// What a source holds.
#[derive(Debug, Clone, Default)]
pub struct Found {
    /// Largest first (see [`series_from_headers`]).
    pub series: Vec<Series>,
    pub outlines: Vec<Stored>,
}

/// One slice, read before the rest of its series is known.
#[derive(Debug, Clone)]
pub struct Early {
    /// Its series, of the few slices read so far: how it is drawn, not how
    /// many slices there are or which of them this is.
    pub series: Series,
    /// Which of those slices it is.
    pub index: usize,
    pub plane: Plane,
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
pub trait SeriesSource {
    /// What to call this source in titles and errors: a folder, a study.
    fn name(&self) -> String;

    /// Whether [`Self::pixels`] gives each slice's whole file, which new
    /// outlines on the series are made from.
    fn whole_files(&self) -> bool {
        true
    }

    /// The series it offers, and the outlines stored with them.
    async fn find(&self) -> Result<Found>;

    /// The same, giving `early` a slice from near the middle to show in the
    /// meantime, if listing takes long enough for that to help.
    async fn find_showing(&self, _early: &(dyn Fn(Early) + Send + Sync)) -> Result<Found> {
        self.find().await
    }

    /// The series alone.
    async fn series(&self) -> Result<Vec<Series>> {
        Ok(self.find().await?.series)
    }

    /// The file of one of the outlines found, by its key.
    async fn outline(&self, key: &str) -> Result<Vec<u8>> {
        Err(Error::Unsupported(format!(
            "{} keeps no outlines, so not {key}",
            self.name()
        )))
    }

    /// The pixels of slice `index` of `series` (one of those listed); the
    /// slice's [`key`](crate::Slice::key) says which image.
    async fn pixels(&self, series: &Series, index: usize) -> Result<SlicePixels>;
}

/// Series in a DICOM file or folder on disk.
#[cfg(not(target_arch = "wasm32"))]
pub struct DiskSource {
    pub path: std::path::PathBuf,
}

#[cfg(not(target_arch = "wasm32"))]
#[async_trait]
impl SeriesSource for DiskSource {
    fn name(&self) -> String {
        self.path.display().to_string()
    }

    async fn find(&self) -> Result<Found> {
        crate::find(&self.path)
    }

    async fn outline(&self, key: &str) -> Result<Vec<u8>> {
        std::fs::read(key).map_err(|e| Error::Io(key.into(), e))
    }

    async fn pixels(&self, series: &Series, index: usize) -> Result<SlicePixels> {
        let slice = series
            .slices
            .get(index)
            .ok_or_else(|| Error::Unsupported(format!("no slice {index}")))?;
        let path = std::path::PathBuf::from(&slice.key);
        std::fs::read(&path)
            .map(SlicePixels::Part10)
            .map_err(|e| Error::Io(path, e))
    }
}

// ---- DICOM JSON ----

fn attr<'a>(v: &'a Value, tag: &str) -> Option<&'a Value> {
    v.get(tag)?.get("Value")?.as_array()?.first()
}

fn text(v: &Value, tag: &str) -> String {
    match attr(v, tag) {
        Some(Value::String(s)) => s.trim().to_owned(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

/// A number, whether written as a JSON number (PS3.18) or a string (as
/// some servers write DS and IS).
fn number(x: &Value) -> Option<f64> {
    match x {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

fn numbers(v: &Value, tag: &str) -> Option<Vec<f64>> {
    v.get(tag)?
        .get("Value")?
        .as_array()?
        .iter()
        .map(number)
        .collect()
}

fn num(v: &Value, tag: &str) -> Option<f64> {
    attr(v, tag).and_then(number)
}

/// One image's header from its DICOM JSON (a WADO-RS metadata item), with
/// `key` saying how its source fetches the pixels.
pub fn header_from_json(v: &Value, key: impl Into<String>) -> SliceHeader {
    let arr = |tag, n: usize| numbers(v, tag).filter(|x| x.len() >= n);
    let int = |tag| num(v, tag).map(|x| x as i64);
    let window = match (num(v, "00281051"), num(v, "00281050")) {
        (Some(w), Some(c)) if w > 0.0 => Some(Window::new(w, c)),
        _ => None,
    };
    SliceHeader {
        key: key.into(),
        sop_class: text(v, "00080016"),
        sop_instance: text(v, "00080018"),
        series: text(v, "0020000E"),
        study: text(v, "0020000D"),
        modality: text(v, "00080060"),
        description: text(v, "0008103E"),
        body_part: text(v, "00180015"),
        instance: int("00200013").map(|x| x as i32),
        rows: int("00280010").unwrap_or(0) as u32,
        cols: int("00280011").unwrap_or(0) as u32,
        samples: int("00280002").unwrap_or(1) as u16,
        frames: int("00280008").unwrap_or(1).max(1) as u32,
        bits_allocated: int("00280100").unwrap_or(16) as u16,
        bits_stored: int("00280101").or_else(|| int("00280100")).unwrap_or(16) as u16,
        signed: int("00280103") == Some(1),
        units: text(v, "00541001"),
        frame_of_reference: text(v, "00200052"),
        photometric: text(v, "00280004"),
        position: arr("00200032", 3).map(|x| [x[0], x[1], x[2]]),
        orientation: arr("00200037", 6).map(|x| [x[0], x[1], x[2], x[3], x[4], x[5]]),
        pixel_spacing: arr("00280030", 2).map(|x| [x[0], x[1]]),
        thickness: num(v, "00180050"),
        slope: num(v, "00281053").filter(|s| *s != 0.0).unwrap_or(1.0),
        intercept: num(v, "00281052").unwrap_or(0.0),
        window,
    }
}

/// The headers in a WADO-RS metadata answer (an array of DICOM JSON
/// items), each keyed by its SOP Instance UID.
pub fn headers_from_json(items: &Value) -> Vec<SliceHeader> {
    let items = items.as_array().map(Vec::as_slice).unwrap_or_default();
    items
        .iter()
        .map(|v| header_from_json(v, text(v, "00080018")))
        .collect()
}

/// The series in a WADO-RS metadata answer.
pub fn series_from_json(items: &Value) -> Vec<Series> {
    series_from_headers(headers_from_json(items))
}
