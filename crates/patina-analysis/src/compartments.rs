//! Per-compartment intensity measurements for cells that already exist.
//!
//! Detection measures at the model's pixel size (1 µm for StarDist
//! fluorescence), which is too coarse for membrane markers, and only the
//! channels and statistics it was built with. This step measures any cells
//! (from StarDist, Cellpose, an extension or a QuPath import) again, at the
//! slide's full resolution or any other, in four compartments, as QuPath
//! does:
//!
//! * `Nucleus`: pixels inside the nucleus outline;
//! * `Cytoplasm`: inside the cell but not the nucleus;
//! * `Membrane`: cell pixels within `membrane_um` of the cell boundary;
//! * `Cell`: the whole cell.
//!
//! Columns are named `<Compartment>: <channel> <stat>`, for example
//! `Membrane: CD3 mean` and `Cell: PanCK median`, and replace columns of the
//! same name. The region is read in blocks sized so that a block of every
//! channel stays near 64 MB, on worker threads with progress and cancel.

use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use patina_core::detection::Ring;
use patina_core::{Channels, Progress, TileSource};

use crate::image::{Bands, Image, read_region};
use crate::measure::{deconvolve, rasterize};
use patina_core::stain::Stain;

/// Where in a cell to measure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Compartment {
    Nucleus,
    Cytoplasm,
    Membrane,
    Cell,
}

impl Compartment {
    pub const ALL: [Compartment; 4] = [
        Compartment::Nucleus,
        Compartment::Cytoplasm,
        Compartment::Membrane,
        Compartment::Cell,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Compartment::Nucleus => "Nucleus",
            Compartment::Cytoplasm => "Cytoplasm",
            Compartment::Membrane => "Membrane",
            Compartment::Cell => "Cell",
        }
    }

    pub fn parse(s: &str) -> Result<Compartment, String> {
        Compartment::ALL
            .into_iter()
            .find(|c| c.name().eq_ignore_ascii_case(s))
            .ok_or_else(|| {
                format!("unknown compartment {s:?}; use nucleus, cytoplasm, membrane or cell")
            })
    }
}

/// A statistic of the pixels in a compartment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Stat {
    Mean,
    Median,
    Std,
    Min,
    Max,
    /// Sum of the pixel values (integrated intensity).
    Total,
}

impl Stat {
    pub const ALL: [Stat; 6] = [
        Stat::Mean,
        Stat::Median,
        Stat::Std,
        Stat::Min,
        Stat::Max,
        Stat::Total,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Stat::Mean => "mean",
            Stat::Median => "median",
            Stat::Std => "std",
            Stat::Min => "min",
            Stat::Max => "max",
            Stat::Total => "total",
        }
    }

    pub fn parse(s: &str) -> Result<Stat, String> {
        Stat::ALL
            .into_iter()
            .find(|c| c.name().eq_ignore_ascii_case(s))
            .ok_or_else(|| {
                format!("unknown statistic {s:?}; use mean, median, std, min, max or total")
            })
    }
}

/// What to measure and how.
#[derive(Debug, Clone, PartialEq)]
pub struct MeasureParams {
    /// Pixel size to measure at, in µm; `None` for the slide's full
    /// resolution.
    pub pixel_size_um: Option<f64>,
    pub compartments: Vec<Compartment>,
    pub stats: Vec<Stat>,
    /// Channel indices; `None` for every channel.
    pub channels: Option<Vec<usize>>,
    /// Membrane thickness in µm (at least one pixel).
    pub membrane_um: f64,
    /// What a brightfield slide is stained with.
    pub stain: Stain,
    pub threads: usize,
}

impl Default for MeasureParams {
    fn default() -> Self {
        Self {
            pixel_size_um: None,
            compartments: Compartment::ALL.to_vec(),
            stats: vec![Stat::Mean],
            channels: None,
            membrane_um: 1.0,
            stain: Stain::default(),
            threads: std::thread::available_parallelism().map_or(4, |n| n.get()),
        }
    }
}

impl MeasureParams {
    /// Parameters from `multiplex.measure` arguments (`compartments`,
    /// `stats`, `channels` by index or by name in `names`,
    /// `pixel_size_um`, `membrane_um`), defaults for the rest.
    pub fn from_args(args: &serde_json::Value, names: &[String]) -> Result<Self, String> {
        use serde_json::Value;
        let mut p = MeasureParams::default();
        if let Some(a) = args["compartments"].as_array() {
            p.compartments = a
                .iter()
                .map(|x| Compartment::parse(x.as_str().unwrap_or("")))
                .collect::<Result<_, _>>()?;
        }
        if let Some(a) = args["stats"].as_array() {
            p.stats = a
                .iter()
                .map(|x| Stat::parse(x.as_str().unwrap_or("")))
                .collect::<Result<_, _>>()?;
        }
        if let Some(a) = args["channels"].as_array() {
            let list: Vec<usize> = a
                .iter()
                .map(|c| {
                    match c {
                        Value::Number(n) => n.as_u64().map(|n| n as usize),
                        Value::String(s) => names.iter().position(|n| n == s),
                        _ => None,
                    }
                    .ok_or_else(|| format!("no channel {c}; channels: {names:?}"))
                })
                .collect::<Result<_, _>>()?;
            if !list.is_empty() {
                p.channels = Some(list);
            }
        }
        if let Some(v) = args["pixel_size_um"].as_f64() {
            p.pixel_size_um = Some(v);
        }
        if let Some(v) = args["membrane_um"].as_f64() {
            if v.is_nan() || v <= 0.0 {
                return Err("membrane_um must be positive".into());
            }
            p.membrane_um = v;
        }
        p.stain = Stain::from_params(args)?.unwrap_or_default();
        Ok(p)
    }
}

/// Every detection as an object to measure, with the detection ids by
/// object index (for [`patina_core::analysis::merge_measurements`]).
pub fn objects_of(dets: &patina_core::Detections) -> (Vec<Object>, Vec<u64>) {
    let objects = dets
        .items()
        .iter()
        .enumerate()
        .map(|(i, d)| (i, d.nucleus.clone(), d.cell.clone()))
        .collect();
    (objects, dets.items().iter().map(|d| d.id).collect())
}

/// One object to measure: its index in the detections, nucleus and cell
/// outlines (cell empty for plain detections) in level-0 pixels.
pub type Object = (usize, Ring, Ring);

/// The result: column names, and each object's index with its values in
/// column order.
pub type Measured = (Vec<String>, Vec<(usize, Vec<f32>)>);

/// Objects measured per block, so blocks stay small.
const BLOCK_BYTES: f64 = 64.0 * 1024.0 * 1024.0;

/// Measure `objects` on `source`. `channel_names` names the slide's
/// channels as the viewer shows them (a project can rename them).
pub fn measure(
    source: &dyn TileSource,
    channel_names: &[String],
    objects: &[Object],
    params: &MeasureParams,
    progress: &Progress,
) -> Result<Measured, String> {
    let info = source.info();
    let mpp = info.microns_per_pixel;
    let ds = match (params.pixel_size_um, mpp) {
        (Some(p), Some(m)) if p > 0.0 && m > 0.0 => (p / m).max(1.0),
        (Some(p), None) if p > 0.0 => p.max(1.0),
        _ => 1.0,
    };
    let rgb = info.channels.is_rgb();
    let all_names: Vec<String> = if rgb {
        params.stain.channels()
    } else {
        channel_names.to_vec()
    };
    let nch_total = match &info.channels {
        Channels::Rgb => 2,
        Channels::Multi { channels, .. } => channels.len(),
    };
    let chans: Vec<usize> = match &params.channels {
        Some(c) if !rgb => {
            if let Some(&bad) = c.iter().find(|&&i| i >= nch_total) {
                return Err(format!("no channel {bad}; the slide has {nch_total}"));
            }
            c.clone()
        }
        _ => (0..nch_total).collect(),
    };
    if params.compartments.is_empty() || params.stats.is_empty() || chans.is_empty() {
        return Err("nothing to measure: choose compartments, statistics and channels".into());
    }
    let membrane_px = {
        let um_per_px = mpp.map_or(1.0, |m| m * ds);
        ((params.membrane_um / um_per_px).round() as usize).max(1)
    };

    let mut columns = Vec::new();
    for &c in &chans {
        let name = all_names
            .get(c)
            .cloned()
            .unwrap_or_else(|| format!("Channel {}", c + 1));
        for comp in &params.compartments {
            for st in &params.stats {
                columns.push(format!("{}: {name} {}", comp.name(), st.name()));
            }
        }
    }

    // Blocks: a grid over the objects' centroids, sized for memory.
    let nread = if rgb { 3 } else { chans.len() };
    let side_px = (BLOCK_BYTES / (4.0 * nread as f64))
        .sqrt()
        .clamp(256.0, 2048.0);
    let side = side_px * ds;
    let mut blocks: std::collections::BTreeMap<(i64, i64), Vec<usize>> = Default::default();
    for (k, (_, nucleus, _)) in objects.iter().enumerate() {
        if nucleus.is_empty() {
            continue;
        }
        let c = patina_core::detection::ring_centroid(nucleus);
        blocks
            .entry(((c[0] / side).floor() as i64, (c[1] / side).floor() as i64))
            .or_default()
            .push(k);
    }
    let blocks: Vec<Vec<usize>> = blocks.into_values().collect();
    progress.set_total(blocks.len());
    progress.set_message("Measuring cells".to_owned());

    let bands: Vec<u32> = chans.iter().map(|&c| c as u32).collect();
    let next = AtomicUsize::new(0);
    let out: Mutex<Vec<(usize, Vec<f32>)>> = Mutex::new(Vec::with_capacity(objects.len()));
    let failure: Mutex<Option<String>> = Mutex::new(None);
    let workers = params.threads.clamp(1, 8).min(blocks.len().max(1));
    std::thread::scope(|s| {
        for _ in 0..workers {
            s.spawn(|| {
                loop {
                    if progress.cancelled() || failure.lock().expect("lock").is_some() {
                        return;
                    }
                    let b = next.fetch_add(1, Ordering::Relaxed);
                    let Some(block) = blocks.get(b) else { return };
                    match measure_block(
                        source,
                        objects,
                        block,
                        ds,
                        rgb,
                        &bands,
                        membrane_px,
                        params,
                    ) {
                        Ok(mut v) => out.lock().expect("lock").append(&mut v),
                        Err(e) => {
                            *failure.lock().expect("lock") = Some(e);
                            return;
                        }
                    }
                    progress.step();
                }
            });
        }
    });
    if let Some(e) = failure.into_inner().expect("lock") {
        return Err(e);
    }
    if progress.cancelled() {
        return Err("cancelled".into());
    }
    let mut rows = out.into_inner().expect("lock");
    rows.sort_by_key(|r| r.0);
    Ok((columns, rows))
}

#[allow(clippy::too_many_arguments)]
fn measure_block(
    source: &dyn TileSource,
    objects: &[Object],
    block: &[usize],
    ds: f64,
    rgb: bool,
    bands: &[u32],
    membrane_px: usize,
    params: &MeasureParams,
) -> Result<Vec<(usize, Vec<f32>)>, String> {
    let mut bb = [
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    ];
    for &k in block {
        let (_, n, c) = &objects[k];
        for p in n.iter().chain(c.iter()) {
            bb[0] = bb[0].min(f64::from(p[0]));
            bb[1] = bb[1].min(f64::from(p[1]));
            bb[2] = bb[2].max(f64::from(p[0]));
            bb[3] = bb[3].max(f64::from(p[1]));
        }
    }
    if !bb[0].is_finite() {
        return Ok(Vec::new());
    }
    let pad = 2.0 * ds;
    let x0 = ((bb[0] - pad) / ds).floor() * ds;
    let y0 = ((bb[1] - pad) / ds).floor() * ds;
    let w = (((bb[2] + pad) - x0) / ds).ceil().max(1.0) as usize;
    let h = (((bb[3] + pad) - y0) / ds).ceil().max(1.0) as usize;
    let img = if rgb {
        let raw =
            read_region(source, x0, y0, w, h, ds, Bands::All, 255.0).map_err(|e| e.to_string())?;
        deconvolve(&raw, params.stain)
    } else {
        // Bands::Some returns the requested channels in order.
        read_region(source, x0, y0, w, h, ds, Bands::Some(bands), f32::NAN)
            .map_err(|e| e.to_string())?
    };
    let to_px = |r: &Ring| -> Vec<[f32; 2]> {
        r.iter()
            .map(|p| {
                [
                    ((f64::from(p[0]) - x0) / ds - 0.5) as f32,
                    ((f64::from(p[1]) - y0) / ds - 0.5) as f32,
                ]
            })
            .collect()
    };
    let mut out = Vec::with_capacity(block.len());
    for &k in block {
        let (index, nucleus, cell) = &objects[k];
        let npx = rasterize(&to_px(nucleus), img.width, img.height);
        let is_cell = cell.len() >= 3;
        let cpx = if is_cell {
            rasterize(&to_px(cell), img.width, img.height)
        } else {
            npx.clone()
        };
        let mut values = Vec::new();
        let (cyto, membrane) = if is_cell {
            split_cell(&cpx, &npx, membrane_px)
        } else {
            (Vec::new(), Vec::new())
        };
        for ch in 0..img.channels {
            for comp in &params.compartments {
                let pixels: &[(usize, usize)] = match comp {
                    Compartment::Nucleus => &npx,
                    Compartment::Cell => &cpx,
                    Compartment::Cytoplasm if is_cell => &cyto,
                    Compartment::Membrane if is_cell => &membrane,
                    _ => &[],
                };
                let s = stats(&img, ch, pixels);
                for st in &params.stats {
                    values.push(match st {
                        Stat::Mean => s.mean,
                        Stat::Median => s.median,
                        Stat::Std => s.std,
                        Stat::Min => s.min,
                        Stat::Max => s.max,
                        Stat::Total => s.total,
                    });
                }
            }
        }
        out.push((*index, values));
    }
    Ok(out)
}

/// Pixel positions `(x, y)` in an image.
pub type Pixels = Vec<(usize, usize)>;

/// Cytoplasm (cell minus nucleus) and membrane (cell pixels within
/// `thickness` pixels of a pixel outside the cell) of a rasterised cell.
pub fn split_cell(
    cell: &[(usize, usize)],
    nucleus: &[(usize, usize)],
    thickness: usize,
) -> (Pixels, Pixels) {
    if cell.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let (mut x0, mut y0, mut x1, mut y1) = (usize::MAX, usize::MAX, 0, 0);
    for &(x, y) in cell.iter().chain(nucleus) {
        x0 = x0.min(x);
        y0 = y0.min(y);
        x1 = x1.max(x);
        y1 = y1.max(y);
    }
    let t = thickness as i64;
    let w = x1 - x0 + 1;
    let h = y1 - y0 + 1;
    let mut in_cell = vec![false; w * h];
    let mut in_nuc = vec![false; w * h];
    for &(x, y) in cell {
        in_cell[(y - y0) * w + (x - x0)] = true;
    }
    for &(x, y) in nucleus {
        in_nuc[(y - y0) * w + (x - x0)] = true;
    }
    let inside = |x: i64, y: i64| -> bool {
        x >= 0
            && y >= 0
            && (x as usize) < w
            && (y as usize) < h
            && in_cell[y as usize * w + x as usize]
    };
    let mut cyto = Vec::new();
    let mut membrane = Vec::new();
    for &(x, y) in cell {
        let (lx, ly) = ((x - x0) as i64, (y - y0) as i64);
        if !in_nuc[ly as usize * w + lx as usize] {
            cyto.push((x, y));
        }
        let edge = (-t..=t).any(|dy| (-t..=t).any(|dx| !inside(lx + dx, ly + dy)));
        if edge {
            membrane.push((x, y));
        }
    }
    (cyto, membrane)
}

struct Stats {
    mean: f32,
    median: f32,
    std: f32,
    min: f32,
    max: f32,
    total: f32,
}

fn stats(img: &Image, ch: usize, pixels: &[(usize, usize)]) -> Stats {
    let mut v: Vec<f32> = pixels
        .iter()
        .map(|&(x, y)| img.get(x, y, ch))
        .filter(|v| v.is_finite())
        .collect();
    if v.is_empty() {
        return Stats {
            mean: f32::NAN,
            median: f32::NAN,
            std: f32::NAN,
            min: f32::NAN,
            max: f32::NAN,
            total: f32::NAN,
        };
    }
    let n = v.len() as f64;
    let sum: f64 = v.iter().map(|&x| f64::from(x)).sum();
    let mean = sum / n;
    let var = v
        .iter()
        .map(|&x| (f64::from(x) - mean).powi(2))
        .sum::<f64>()
        / n;
    let mid = v.len() / 2;
    let (_, m, _) = v.select_nth_unstable_by(mid, f32::total_cmp);
    let mut median = *m;
    if v.len().is_multiple_of(2) {
        let lower = v[..mid].iter().copied().fold(f32::NEG_INFINITY, f32::max);
        median = (median + lower) / 2.0;
    }
    let (min, max) = v
        .iter()
        .fold((f32::INFINITY, f32::NEG_INFINITY), |(a, b), &x| {
            (a.min(x), b.max(x))
        });
    Stats {
        mean: mean as f32,
        median,
        std: var.sqrt() as f32,
        min,
        max,
        total: sum as f32,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use patina_core::SyntheticSource;

    fn square(x: f32, y: f32, s: f32) -> Ring {
        vec![[x, y], [x + s, y], [x + s, y + s], [x, y + s]]
    }

    #[test]
    fn membrane_and_cytoplasm_partition() {
        let cell = rasterize(
            &[[-0.5, -0.5], [9.5, -0.5], [9.5, 9.5], [-0.5, 9.5]],
            20,
            20,
        );
        let nuc = rasterize(&[[2.5, 2.5], [6.5, 2.5], [6.5, 6.5], [2.5, 6.5]], 20, 20);
        assert_eq!(cell.len(), 100);
        assert_eq!(nuc.len(), 16);
        let (cyto, mem) = split_cell(&cell, &nuc, 1);
        assert_eq!(cyto.len(), 84);
        // The outer ring of a 10 × 10 square.
        assert_eq!(mem.len(), 36);
        let (_, mem2) = split_cell(&cell, &nuc, 2);
        assert_eq!(mem2.len(), 64);
    }

    #[test]
    fn stats_are_right() {
        let img = Image {
            width: 4,
            height: 1,
            channels: 1,
            data: vec![1.0, 2.0, 3.0, 10.0],
        };
        let s = stats(&img, 0, &[(0, 0), (1, 0), (2, 0), (3, 0)]);
        assert_eq!(s.mean, 4.0);
        assert_eq!(s.median, 2.5);
        assert_eq!(s.total, 16.0);
        assert_eq!((s.min, s.max), (1.0, 10.0));
        assert!(stats(&img, 0, &[]).mean.is_nan());
    }

    #[test]
    fn measures_cells_on_the_multiplex_demo() {
        let src = SyntheticSource::multiplex(6000, 4000, 256, 4);
        let names: Vec<String> = match &src.info().channels {
            Channels::Multi { channels, .. } => channels.iter().map(|c| c.name.clone()).collect(),
            Channels::Rgb => unreachable!(),
        };
        let objects: Vec<Object> = (0..40)
            .map(|i| {
                let x = 500.0 + (i % 8) as f32 * 700.0;
                let y = 500.0 + (i / 8) as f32 * 700.0;
                (i, square(x + 4.0, y + 4.0, 8.0), square(x, y, 16.0))
            })
            .collect();
        let p = MeasureParams {
            stats: vec![Stat::Mean, Stat::Total],
            channels: Some(vec![0, 1]),
            ..Default::default()
        };
        let (cols, rows) = measure(&src, &names, &objects, &p, &Progress::new()).unwrap();
        assert_eq!(cols.len(), 2 * 4 * 2);
        assert_eq!(cols[0], format!("Nucleus: {} mean", names[0]));
        assert_eq!(cols[2], format!("Cytoplasm: {} mean", names[0]));
        assert_eq!(rows.len(), 40);
        for (i, r) in rows.iter().enumerate() {
            assert_eq!(r.0, i);
            assert_eq!(r.1.len(), cols.len());
            // Total = mean × pixel count: a 16 µm square at 1 px per µm
            // covers 16 × 16 pixel centres.
            let cell_mean = r.1[6];
            let cell_total = r.1[7];
            assert!(cell_mean.is_finite());
            assert!(
                (cell_total / cell_mean - 256.0).abs() < 1e-2,
                "{cell_total} {cell_mean}"
            );
        }
        // Bad channel and cancel.
        let bad = MeasureParams {
            channels: Some(vec![99]),
            ..Default::default()
        };
        assert!(measure(&src, &names, &objects, &bad, &Progress::new()).is_err());
        let pr = Progress::new();
        pr.cancel();
        assert_eq!(
            measure(&src, &names, &objects, &p, &pr).unwrap_err(),
            "cancelled"
        );
    }
}
