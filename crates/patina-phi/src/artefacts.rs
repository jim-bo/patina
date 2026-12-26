//! Blur, folds and pen on H&E tissue, outlined by a small
//! built-in model.
//!
//! The model is a U-Net of 0.9 million weights that reads the slide at about
//! [`MODEL_UM`] µm per pixel and says, for every 8 µm of tissue, how likely
//! it is each [`Kind`]. It was trained only on public slides with damage
//! drawn on them (`e2e/qc-benchmark/train.py`), so its scores on real damage
//! are the ones to go by: see `docs/slide-qc-evidence.md`.
//!
//! Only windows with tissue are read, a few tiles at a time, so memory stays
//! small however large the slide is.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

use patina_core::TileSource;
use rten::Model;
use rten_tensor::NdTensor;
use rten_tensor::prelude::*;
use serde::{Deserialize, Serialize};

use crate::images;

/// The pixel size the model reads, µm.
pub const MODEL_UM: f64 = 2.0;
/// A slide whose finest pixels are larger than this has too little detail.
pub const COARSEST_UM: f64 = 2.6;
/// Model pixels per side of a window, of one answer, and of the margin
/// around the part of a window that is kept.
const WINDOW: usize = 512;
const CELL: usize = 4;
const MARGIN: usize = 64;
const KEEP: usize = WINDOW - 2 * MARGIN;

static WEIGHTS: &[u8] = include_bytes!("../models/qc-artefacts.onnx");

/// What the model looks for, in the order of its answers. Its bubbles are
/// not used ([`Kind::outlined`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Blur,
    Fold,
    Bubble,
    Pen,
}

impl Kind {
    pub const ALL: [Kind; 4] = [Kind::Blur, Kind::Fold, Kind::Bubble, Kind::Pen];

    /// Whether slide QC outlines it. Bubbles are off: on slides that people
    /// labelled, five in six of the outlines were wrong.
    pub fn outlined(self) -> bool {
        self != Kind::Bubble
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Blur => "blur",
            Kind::Fold => "fold",
            Kind::Bubble => "bubble",
            Kind::Pen => "pen",
        }
    }

    /// The annotation class of its outlines, and the class's colour.
    pub fn class(self) -> (&'static str, [u8; 3]) {
        match self {
            Kind::Blur => ("Out of focus", [163, 113, 247]),
            Kind::Fold => ("Fold", [248, 81, 73]),
            Kind::Bubble => ("Bubble", [227, 179, 65]),
            Kind::Pen => ("Pen", [56, 139, 253]),
        }
    }

    /// How sure the model must be, and the smallest patch kept (mm²). Set on
    /// the benchmark's tuning slides.
    fn limits(self) -> (f32, f64) {
        match self {
            Kind::Blur => (0.6, 0.2),
            Kind::Fold => (0.5, 0.03),
            Kind::Bubble => (0.4, 0.2),
            Kind::Pen => (0.5, 0.05),
        }
    }
}

/// Where each kind is, on one grid over the whole slide.
pub struct Maps {
    pub width: usize,
    pub height: usize,
    /// Level-0 pixels per grid cell.
    pub cell: f64,
    /// One mask per [`Kind::ALL`].
    pub masks: [Vec<bool>; 4],
}

fn model() -> Result<&'static Model, String> {
    static MODEL: OnceLock<Result<Model, String>> = OnceLock::new();
    MODEL
        .get_or_init(|| Model::load_static_slice(WEIGHTS).map_err(|e| format!("QC model: {e}")))
        .as_ref()
        .map_err(Clone::clone)
}

/// The level to read, how many of its pixels make a model pixel, and the
/// downsample of a model pixel from level 0.
fn reading(src: &dyn TileSource) -> Result<(usize, u32, f64), String> {
    let info = src.info();
    let mpp = info
        .microns_per_pixel
        .filter(|m| m.is_finite() && *m > 0.0)
        .ok_or("the slide has no pixel size")?;
    if mpp > COARSEST_UM {
        return Err(format!(
            "the slide's finest pixels are {mpp:.1} µm; artefact outlines need {COARSEST_UM} µm per pixel or finer"
        ));
    }
    let full = info.width() as f64;
    let (level, down) = info
        .levels
        .iter()
        .enumerate()
        .map(|(i, l)| (i, full / l.width.max(1) as f64))
        .filter(|(_, d)| d * mpp <= COARSEST_UM)
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .ok_or("the slide has no level to read")?;
    let k = ((MODEL_UM / (mpp * down)).round() as u32).max(1);
    Ok((level, k, down * f64::from(k)))
}

/// Find each kind on the slide. `tissue(x, y)` says whether a level-0 point
/// is tissue: windows without any are not read.
pub fn find(src: &dyn TileSource, tissue: &dyn Fn(f64, f64) -> bool) -> Result<Maps, String> {
    let model = model()?;
    let (level, k, down) = reading(src)?;
    let info = src.info();
    let cell = down * CELL as f64;
    let width = (info.width() as f64 / cell).ceil() as usize;
    let height = (info.height() as f64 / cell).ceil() as usize;
    let side = KEEP / CELL;
    // Windows with tissue in the part that is kept.
    let mut windows = Vec::new();
    for wy in 0..height.div_ceil(side) {
        for wx in 0..width.div_ceil(side) {
            let any = (0..side).step_by(2).any(|y| {
                (0..side).step_by(2).any(|x| {
                    tissue(
                        ((wx * side + x) as f64 + 0.5) * cell,
                        ((wy * side + y) as f64 + 0.5) * cell,
                    )
                })
            });
            if any {
                windows.push((wx, wy));
            }
        }
    }
    let next = AtomicUsize::new(0);
    let mut masks = Kind::ALL.map(|_| vec![false; width * height]);
    let mut failed = None;
    std::thread::scope(|s| {
        // Reading and decoding run beside the model, a few windows ahead.
        let (tx, rx) = std::sync::mpsc::sync_channel(4);
        for _ in 0..3 {
            let tx = tx.clone();
            let (next, windows) = (&next, &windows);
            s.spawn(move || {
                while let Some(&(wx, wy)) = windows.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let at = |w: usize| (w * KEEP) as i64 - MARGIN as i64;
                    let n = WINDOW as u32 * k;
                    let part = images::region(
                        src,
                        level,
                        at(wx) * i64::from(k),
                        at(wy) * i64::from(k),
                        n,
                        n,
                    );
                    let part = part.map(|img| images::shrink(&img, k));
                    if tx.send((wx, wy, part)).is_err() {
                        return;
                    }
                }
            });
        }
        drop(tx);
        for (wx, wy, part) in rx {
            let out = match part.and_then(|img| run(model, &img)) {
                Ok(o) => o,
                Err(e) => {
                    failed = Some(e);
                    break;
                }
            };
            let m = MARGIN / CELL;
            for (c, (kind, mask)) in Kind::ALL.iter().zip(&mut masks).enumerate() {
                if !kind.outlined() {
                    continue;
                }
                let p = kind.limits().0;
                let logit = (p / (1.0 - p)).ln();
                for y in 0..side.min(height - wy * side) {
                    for x in 0..side.min(width - wx * side) {
                        mask[(wy * side + y) * width + wx * side + x] =
                            out[[0, c, y + m, x + m]] > logit;
                    }
                }
            }
        }
    });
    if let Some(e) = failed {
        return Err(e);
    }
    let mpp = info.microns_per_pixel.unwrap_or(MODEL_UM);
    let cell_mm2 = (cell * mpp / 1000.0).powi(2);
    for (kind, mask) in Kind::ALL.iter().zip(&mut masks) {
        let min = (kind.limits().1 / cell_mm2).ceil() as usize;
        for part in crate::qc::parts(mask, width) {
            if part.len() < min {
                for i in part {
                    mask[i] = false;
                }
            }
        }
    }
    Ok(Maps {
        width,
        height,
        cell,
        masks,
    })
}

fn run(model: &Model, img: &images::Rgb) -> Result<NdTensor<f32, 4>, String> {
    let n = WINDOW * WINDOW;
    let mut x = vec![0f32; n * 3];
    for (i, p) in img.pixels.as_chunks::<3>().0.iter().enumerate().take(n) {
        for c in 0..3 {
            x[c * n + i] = f32::from(p[c]);
        }
    }
    let x = NdTensor::from_data([1, 3, WINDOW, WINDOW], x);
    model
        .run_one(x.view().into(), None)
        .map_err(|e| format!("QC model: {e}"))?
        .try_into()
        .map_err(|_| "QC model: unexpected answer".to_owned())
}
