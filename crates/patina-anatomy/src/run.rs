//! From a CT series to a file of outlines.

use std::path::Path;

use patina_core::analysis::{CANCELLED, Progress};
use patina_radiology::label_map::{About, Label, label_map};
use patina_radiology::{Series, SeriesSource, SlicePixels};

use crate::engine::{Watch, outline};
use crate::gpu::{Card, OnCard};
use crate::models::{COARSE, FINE, Model};
use crate::net::Net;
use crate::scan::Layout;
use crate::structures::{Structure, structures};

/// How far a block is from the next, as a share of its size. nnU-Net's own is
/// 0.5; TotalSegmentator takes 0.8 for these networks.
pub const STEP: f64 = 0.8;

/// A structure found on a scan.
#[derive(Debug, Clone, PartialEq)]
pub struct Outlined {
    pub structure: Structure,
    /// Volume of its voxels.
    pub ml: f64,
    /// It reaches the first or the last slice, so part of it may lie outside
    /// the scan.
    pub cut_off: bool,
}

/// What does the arithmetic.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Device {
    /// A graphics card if there is one that can, else the processor.
    #[default]
    Best,
    Processor,
    /// A graphics card, or an error.
    Card,
}

/// The outlines of one series.
#[derive(Debug, Clone, PartialEq)]
pub struct Outlines {
    /// In the order of their numbers; only those found.
    pub found: Vec<Outlined>,
    /// The number of each pixel's structure, slice after slice of the series
    /// and row after row; 0 for none.
    pub labels: Vec<u8>,
    /// The name of the graphics card that did it; None for the processor.
    pub card: Option<String>,
}

struct Blocks<'a>(&'a Progress);

impl Watch for Blocks<'_> {
    fn blocks(&self, done: usize, total: usize) {
        self.0.set_total(total);
        self.0.set_done(done);
        self.0
            .set_message(format!("Outlining: {done} of {total} blocks"));
    }

    fn stop(&self) -> bool {
        self.0.cancelled()
    }
}

/// Outline the anatomy on `series`.
pub fn anatomy(
    model: &Model,
    net: &Net,
    series: &Series,
    source: &(dyn SeriesSource + Sync),
    step: f64,
    device: Device,
    progress: &Progress,
) -> Result<Outlines, String> {
    let layout = Layout::of(series)?;
    let slices = series.slices.len();
    let volume = layout.read(series, source, &|n| {
        progress.set_message(format!("Reading: {n} of {slices} slices"));
    })?;
    let watch = Blocks(progress);
    let on_card = || {
        let card = Card::open()?;
        let labels = OnCard::new(&card, net, model.plan.block)?.outline(
            net,
            &model.plan,
            &volume,
            step,
            &watch,
        )?;
        Ok::<_, String>((labels, Some(card.name.clone())))
    };
    let (labels, card) = match device {
        Device::Processor => None,
        Device::Card => Some(on_card()?),
        Device::Best => on_card()
            .inspect_err(|e| log::info!("outlining on the processor: {e}"))
            .ok(),
    }
    .unwrap_or_else(|| (outline(net, &model.plan, volume, step, &watch), None));
    let labels = labels.ok_or_else(|| CANCELLED.to_owned())?;
    let labels = layout.back(&labels);

    let area = labels.len() / slices;
    let count = |labels: &[u8]| {
        let mut n = [0u64; 256];
        for l in labels {
            n[usize::from(*l)] += 1;
        }
        n
    };
    let all = count(&labels);
    let ends = [
        count(&labels[..area]),
        count(&labels[labels.len() - area..]),
    ];
    let voxel_ml = layout.spacing.iter().product::<f64>() / 1000.0;
    let found = structures()
        .into_iter()
        .filter(|s| all[usize::from(s.number)] > 0)
        .map(|structure| {
            let n = usize::from(structure.number);
            Outlined {
                structure,
                ml: all[n] as f64 * voxel_ml,
                cut_off: ends.iter().any(|e| e[n] > 0),
            }
        })
        .collect();
    Ok(Outlines {
        found,
        labels,
        card,
    })
}

/// Outline the anatomy on `series` with the network kept in the folder `dir`,
/// fetched there first if it is not yet.
pub fn with_model(
    model: &Model,
    dir: &Path,
    series: &Series,
    source: &(dyn SeriesSource + Sync),
    step: f64,
    device: Device,
    progress: &Progress,
) -> Result<Outlines, String> {
    // Says at once that a series can't be outlined, before a download.
    Layout::of(series)?;
    let from = patina_analysis::fetch::default_source();
    let net = model.load(&model.file(dir, &from, progress)?)?;
    anatomy(model, &net, series, source, step, device, progress)
}

/// What outlines the anatomy for a program: the networks, or a stand-in in
/// its tests.
pub trait Outliner: Send + Sync {
    /// How many bytes have to be downloaded first, if any.
    fn to_download(&self, fast: bool) -> Option<u64>;

    /// Outline the anatomy on `series`, as the bytes of a DICOM Segmentation.
    fn outline(
        &self,
        series: &Series,
        source: &(dyn SeriesSource + Sync),
        fast: bool,
        progress: &Progress,
    ) -> Result<Vec<u8>, String>;
}

/// The networks, kept in the folder `dir`: Patina's model folder if none is
/// given.
#[derive(Default)]
pub struct Networks {
    pub dir: Option<std::path::PathBuf>,
}

impl Networks {
    pub fn model(fast: bool) -> &'static Model {
        if fast { &COARSE } else { &FINE }
    }

    fn folder(&self) -> Option<std::path::PathBuf> {
        self.dir.clone().or_else(patina_analysis::user_model_dir)
    }
}

impl Outliner for Networks {
    fn to_download(&self, fast: bool) -> Option<u64> {
        let model = Self::model(fast);
        let here = self.folder().is_some_and(|d| model.is_in(&d));
        (!here).then(|| model.download_size())
    }

    fn outline(
        &self,
        series: &Series,
        source: &(dyn SeriesSource + Sync),
        fast: bool,
        progress: &Progress,
    ) -> Result<Vec<u8>, String> {
        let dir = self.folder().ok_or("there is no folder for models")?;
        let model = Self::model(fast);
        with_model(model, &dir, series, source, STEP, Device::Best, progress)?
            .file(model, series, source)
    }
}

impl Outlines {
    /// The outlines as a DICOM Segmentation on their series.
    pub fn file(
        &self,
        model: &Model,
        series: &Series,
        source: &dyn SeriesSource,
    ) -> Result<Vec<u8>, String> {
        let SlicePixels::Part10(slice) =
            pollster::block_on(source.pixels(series, 0)).map_err(|e| e.to_string())?
        else {
            return Err("the series' files can't be had from there, only its pictures".into());
        };
        let now = patina_core::time::now_rfc3339().unwrap_or_default();
        let digits: String = now.chars().filter(char::is_ascii_digit).collect();
        let (date, time) = digits.split_at(digits.len().min(8));
        let about = About {
            description: "Anatomy outlined by a model",
            model: model.title,
            model_version: model.version,
            version: env!("CARGO_PKG_VERSION"),
            date,
            time,
            series_uid: &uid()?,
            instance_uid: &uid()?,
        };
        let labels: Vec<Label> = self.found.iter().map(|o| o.structure.label()).collect();
        let area = series.rows as usize * series.cols as usize;
        label_map(series, &slice, &about, &labels, |k| {
            let slice = &self.labels[k * area..][..area];
            slice.iter().any(|l| *l > 0).then_some(slice)
        })
        .map_err(|e| e.to_string())
    }
}

/// A new DICOM UID, from a random number (PS3.5 B.2).
fn uid() -> Result<String, String> {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).map_err(|e| e.to_string())?;
    // The marks of a random UUID.
    b[6] = b[6] & 0x0f | 0x40;
    b[8] = b[8] & 0x3f | 0x80;
    Ok(format!("2.25.{}", u128::from_be_bytes(b)))
}
