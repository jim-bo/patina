//! Measuring the outlined tumour of every patient.

use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use patina_radiology::{
    DiskSource, IdcSource, Published, SeriesSource, SlicePixels, decode_pixels, seg::Placed,
};
use patina_radiomics::{Feature, Settings, features};

/// One patient's scan and the outline on it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Case {
    pub patient: String,
    /// `idc:<CRDC series UUID>`, or a folder of DICOM files.
    pub scan: String,
    /// The same, or a DICOM Segmentation or RT Structure Set file.
    pub outline: String,
    /// Which structure, by the name the file gives it. Empty where the
    /// file has only one.
    pub structure: String,
}

/// What was measured on one patient.
#[derive(Debug, Clone, PartialEq)]
pub struct Measured {
    pub features: Vec<Feature>,
    /// Slices within the tumour that the outline leaves out: more than 0
    /// means a tumour in pieces, or one measured too small.
    pub slices_skipped: usize,
}

/// Blocks on what the sources do: they fetch on this thread.
fn wait<T>(f: impl Future<Output = patina_radiology::Result<T>>) -> Result<T, String> {
    pollster::block_on(f).map_err(|e| e.to_string())
}

fn source(at: &str) -> Box<dyn SeriesSource + Send + Sync> {
    match IdcSource::named(at) {
        Some(s) => Box::new(s),
        None => Box::new(DiskSource {
            path: PathBuf::from(at),
        }),
    }
}

/// Measure one patient's tumour.
pub fn measure(case: &Case, settings: &Settings) -> Result<Measured, String> {
    let bytes = match IdcSource::named(&case.outline) {
        Some(s) => wait(s.file())?,
        None => std::fs::read(&case.outline).map_err(|e| format!("{}: {e}", case.outline))?,
    };
    let outline = Published::read(&bytes).map_err(|e| e.to_string())?;
    let source = source(&case.scan);
    let all = wait(source.series())?;
    let series = all
        .iter()
        .find(|s| s.series_instance_uid == outline.series())
        .ok_or("the outline was drawn on another scan")?;
    let placed = outline.place(series).map_err(|e| e.to_string())?;
    let number = structure(&placed, &case.structure)?;
    let reach = settings
        .filters
        .iter()
        .map(|f| f.reach_mm())
        .fold(settings.voxel_mm, f64::max);
    let region = placed
        .region(series, number, reach + settings.voxel_mm, |k| {
            let pixels: SlicePixels = pollster::block_on(source.pixels(series, k))?;
            decode_pixels(series, k, pixels)
        })
        .map_err(|e| e.to_string())?;
    Ok(Measured {
        features: features(&region, settings).map_err(|e| e.to_string())?,
        slices_skipped: placed.slices_skipped(number),
    })
}

fn structure(placed: &Placed, name: &str) -> Result<u16, String> {
    let all = placed.structures();
    let names = || {
        let names: Vec<&str> = all.iter().map(|s| s.name.as_str()).collect();
        names.join(", ")
    };
    match all {
        [one] if name.is_empty() => Ok(one.number),
        _ if name.is_empty() => Err(format!("it outlines several structures: {}", names())),
        _ => {
            let found = all.iter().find(|s| s.name.eq_ignore_ascii_case(name));
            let found = found.map(|s| s.number);
            found.ok_or_else(|| format!("no structure is called {name}, only {}", names()))
        }
    }
}

/// Measure every case, several at a time. `done` hears of each as it is
/// ready, in no order.
pub fn measure_all(
    cases: &[Case],
    settings: &Settings,
    at_once: usize,
    done: impl FnMut(&Case, Result<Measured, String>) + Send,
) {
    let next = AtomicUsize::new(0);
    let done = Mutex::new(done);
    std::thread::scope(|s| {
        for _ in 0..at_once.clamp(1, cases.len().max(1)) {
            s.spawn(|| {
                while let Some(case) = cases.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let m = measure(case, settings);
                    if let Ok(mut done) = done.lock() {
                        done(case, m);
                    }
                }
            });
        }
    });
}
