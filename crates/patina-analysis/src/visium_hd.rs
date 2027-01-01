//! The output folder of a Space Ranger 4+ Visium HD run (10x Genomics): its
//! full-size H&E microscope image, the cells Space Ranger outlined
//! (`segmented_outputs/cell_segmentations.geojson`), and how many transcripts
//! of each gene it counted in each cell
//! (`segmented_outputs/filtered_feature_cell_matrix.h5` or MEX).
//!
//! Unlike Xenium, Visium HD's cell outlines are already in full-resolution
//! microscope image pixels, and the full-size H&E image is kept outside `outs/`
//! under a dataset-specific filename (often `.btf`, `.tif` or `.ome.tif`).
//! Outlines that have no row in the filtered matrix are kept on the slide
//! with no counts (`NaN`), never as zero. Space Ranger's optional Pan-Human
//! Azimuth cell-type guesses are not imported.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use hdf5_reader::{Hdf5File, SliceInfo, SliceInfoElem};
use patina_core::genes::{GENE, Genes};
use patina_core::{Detection, Detections};
use serde::de::{self, Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde_json::{Value, json};

type Result<T> = std::result::Result<T, String>;

/// What marks Space Ranger's Visium HD cells, and the run they came with, on
/// a slide.
pub const TAG: &str = "visium-hd";

const CELL_GEOJSON: &str = "cell_segmentations.geojson";
const NUCLEUS_GEOJSON: &str = "nucleus_segmentations.geojson";
const MATRIX_H5: &str = "filtered_feature_cell_matrix.h5";
const MATRIX_DIR: &str = "filtered_feature_cell_matrix";
const MTX: &str = "matrix.mtx.gz";
const SCALEFACTORS: &str = "scalefactors_json.json";
const HIRES_IMAGE: &str = "tissue_hires_image.png";
const LOWRES_IMAGE: &str = "tissue_lowres_image.png";

/// How many matrix entries are read from HDF5 at once.
const AT_ONCE: u64 = 4_000_000;

/// Expanded cell outlines near the slide edge can overhang slightly
/// (for instance `y = -28.8` on 10x's public CRC run).
const EDGE_MARGIN_PX: f32 = 128.0;

/// At least this share of cell centroids must lie inside the opened image
/// (plus [`EDGE_MARGIN_PX`]).
const MIN_IN_BOUNDS_FRACTION: f64 = 0.99;

/// Allowed rounding difference (in hires/lowres pixels) when checking an
/// opened image's size against `scalefactors_json.json`.
const SCALE_TOLERANCE_PX: f64 = 2.5;

/// Slide extensions that can hold a full-resolution H&E microscope image.
/// Low-resolution `.png` / `.jpg` Space Ranger previews are excluded.
const SLIDE_EXTENSIONS: &[&str] = &[
    "btf", "tif", "tiff", "svs", "ndpi", "mrxs", "scn", "vms", "vmu", "bif", "qptiff", "czi", "dcm",
];

/// What full-size H&E images were found beside a Visium HD run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImageLookup {
    One(PathBuf),
    None,
    Multiple(Vec<PathBuf>),
}

/// Whether `path` is a Space Ranger 4+ Visium HD run folder with cell outlines
/// and counts.
pub fn is_run(path: &Path) -> bool {
    path.is_dir() && segmented_dir(path).is_some()
}

/// Whether `path` looks like an older Space Ranger (< 4.0) Visium HD folder:
/// binned square outputs or Visium HD scale factors, without segmented cells.
pub fn is_older_run(path: &Path) -> bool {
    if !path.is_dir() || is_run(path) {
        return false;
    }
    if path.join("outs/binned_outputs").is_dir() || path.join("binned_outputs").is_dir() {
        return true;
    }
    all_scalefactors(path, path, path)
        .into_iter()
        .any(|(sf, _)| sf.microns_per_pixel.is_some() || sf.bin_size_um.is_some())
}

/// Look for a full-size H&E image beside an older (< 4.0) Visium HD folder so
/// Patina can still open the slide on its own.
pub fn older_run_image(dir: &Path) -> ImageLookup {
    let outs = if dir.join("outs").is_dir() {
        dir.join("outs")
    } else {
        dir.to_owned()
    };
    classify_images(find_candidate_images(dir, &outs))
}

/// Parse the numeric cell ID from a Space Ranger Visium HD barcode such as
/// `cellid_000000001-1` (returns `Some(1)`). Also accepts `ID_1` or `"1"`.
pub fn parse_barcode_id(barcode: &str) -> Option<u64> {
    let s = barcode.trim();
    let rest = s
        .strip_prefix("cellid_")
        .or_else(|| s.strip_prefix("ID_"))
        .unwrap_or(s);
    let digits = rest.split('-').next()?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse::<u64>().ok()
}

/// The folder of a Space Ranger 4+ Visium HD run.
#[derive(Debug, Clone)]
pub struct Folder {
    /// Root folder of the run (parent of `outs/` when present, else parent of
    /// `segmented_outputs/`, else `segmented_outputs/` itself).
    dir: PathBuf,
    /// `segmented_outputs/` holding `cell_segmentations.geojson` and counts.
    segmented: PathBuf,
    /// `outs/` directory (parent of `segmented_outputs/` when present).
    outs: PathBuf,
    /// Dimensions of the opened H&E image `[width, height]`, for alignment checks.
    image_size: Option<[u64; 2]>,
    /// Physical pixel size in µm/px from OME-XML or scanner metadata (never
    /// from plain-TIFF `XResolution` alone).
    pixel: Option<f32>,
}

/// The cells of a Visium HD run with their compactly encoded gene counts,
/// ready to go onto the H&E slide.
pub struct Cells {
    columns: Vec<String>,
    /// Each GeoJSON outline with its measurements (`Transcripts` is `NaN` when
    /// the outline had no row in the filtered matrix).
    cells: Vec<(Detection, Vec<f32>)>,
    /// Index in `cells` of each cell that has counts in the matrix, in matrix
    /// barcode order.
    matched_indices: Vec<usize>,
    /// Matrix barcode for each matched cell.
    matched_names: Vec<String>,
    /// Feature metadata `[id, name, kind]`.
    features: Vec<[String; 3]>,
    /// Per-feature delta-varint `(row_delta, count)` buffers, in `matched_indices`
    /// order (~2 bytes per non-zero entry).
    encoded_counts: Vec<Vec<u8>>,
    /// Matrix barcodes that had no outline in `cell_segmentations.geojson`.
    pub without_outline: usize,
    /// Outlines in `cell_segmentations.geojson` that had no row in the matrix
    /// (kept on the slide as "no counts", never zero).
    pub uncounted_outlines: usize,
    run: Value,
}

impl Folder {
    /// The Visium HD run that `path` is the folder of, or a full-size H&E
    /// image beside.
    pub fn around(path: &Path) -> Option<Self> {
        if path.is_dir() {
            return Self::open(path).ok();
        }
        if !is_candidate_slide_file(path) {
            return None;
        }
        for dir in path.ancestors().skip(1).take(2) {
            if let Ok(folder) = Self::open(dir) {
                return Some(folder);
            }
        }
        None
    }

    pub fn open(dir: &Path) -> Result<Self> {
        let Some(segmented) = segmented_dir(dir) else {
            if is_older_run(dir) {
                return Err(format!(
                    "{} has no segmented cells: Visium HD cell outlines need Space Ranger 4 or later",
                    dir.display()
                ));
            }
            return Err(format!(
                "{} is not a Space Ranger 4+ Visium HD run (expected segmented_outputs/{CELL_GEOJSON} and {MATRIX_H5})",
                dir.display()
            ));
        };
        let outs = if segmented
            .file_name()
            .is_some_and(|n| n == "segmented_outputs")
        {
            segmented.parent().unwrap_or(&segmented).to_owned()
        } else {
            segmented.clone()
        };
        let root = if outs.file_name().is_some_and(|n| n == "outs") {
            outs.parent().unwrap_or(&outs).to_owned()
        } else {
            outs.clone()
        };
        Ok(Self {
            dir: root,
            segmented,
            outs,
            image_size: None,
            pixel: None,
        })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn segmented_dir(&self) -> &Path {
        &self.segmented
    }

    /// Record the opened H&E image's dimensions and trusted physical pixel size
    /// (from OME-XML `PhysicalSizeX` or scanner metadata, never plain-TIFF
    /// `XResolution` alone).
    pub fn set_image(&mut self, width: u64, height: u64, trusted_mpp: Option<f64>) {
        self.image_size = Some([width, height]);
        self.pixel = trusted_mpp
            .filter(|m| m.is_finite() && *m > 0.0)
            .map(|m| m as f32);
    }

    /// Candidate full-size H&E images found beside `outs/` (or inside it),
    /// excluding CytAssist, hires/lowres PNGs, and segmentation masks.
    pub fn candidate_images(&self) -> Vec<PathBuf> {
        find_candidate_images(&self.dir, &self.outs)
    }

    /// The single full-size H&E image beside the run, or none/multiple if the
    /// person needs to pick it.
    pub fn image(&self) -> ImageLookup {
        classify_images(self.candidate_images())
    }

    /// Whether `path` is one of the candidate full-size H&E images beside this
    /// run (not a CytAssist or low-res preview).
    pub fn is_image(&self, path: &Path) -> bool {
        if !is_candidate_slide_file(path) {
            return false;
        }
        let target = canonical(path);
        self.candidate_images()
            .into_iter()
            .any(|p| canonical(&p) == target)
    }

    /// Resolve physical pixel size in strict priority order:
    /// 1. OME-XML `PhysicalSizeX` / trusted scanner metadata (`self.pixel`)
    /// 2. `microns_per_pixel` in `scalefactors_json.json`
    ///
    /// Never from plain-TIFF `XResolution` alone.
    pub fn pixel_size_um(&self) -> Option<f32> {
        if let Some(um) = self.pixel.filter(|v| v.is_finite() && *v > 0.0) {
            return Some(um);
        }
        all_scalefactors(&self.dir, &self.outs, &self.segmented)
            .into_iter()
            .find_map(|(sf, _)| sf.microns_per_pixel)
            .filter(|v| v.is_finite() && *v > 0.0)
            .map(|v| v as f32)
    }

    /// Read Space Ranger's cell outlines, optional nuclei, and gene counts.
    pub fn read(&self) -> Result<Cells> {
        // Check A: if scalefactors + hires/lowres PNG are present, verify the
        // opened image dimensions match Space Ranger's full-resolution size
        // before spending time parsing 100+ MB of outlines and counts.
        let scalefactors = all_scalefactors(&self.dir, &self.outs, &self.segmented);
        if let Some([w, h]) = self.image_size {
            check_image_sizes(w, h, &scalefactors)?;
        }

        let cell_path = self.segmented.join(CELL_GEOJSON);
        let nuc_path = self.segmented.join(NUCLEUS_GEOJSON);
        let (outlines, nuclei) = rayon::join(
            || read_geojson_outlines(&cell_path),
            || {
                if nuc_path.is_file() {
                    read_geojson_outlines(&nuc_path).map(Some)
                } else {
                    Ok(None)
                }
            },
        );
        let outlines = outlines?;
        let mut nuclei = nuclei?.unwrap_or_default();

        if outlines.is_empty() {
            return Err(format!("{}: no cell outlines found", cell_path.display()));
        }

        // Check B: verify nearly all cell centroids fall within the opened
        // image (allowing a small edge margin for expanded polygons).
        if let Some([w, h]) = self.image_size {
            check_cell_bounds(&outlines, w, h)?;
        }

        let um = self.pixel.or_else(|| {
            scalefactors
                .iter()
                .find_map(|(sf, _)| sf.microns_per_pixel)
                .filter(|v| v.is_finite() && *v > 0.0)
                .map(|v| v as f32)
        });

        // Build detections in GeoJSON order and index by numeric cell_id.
        let mut cells: Vec<(Detection, Vec<f32>)> = Vec::with_capacity(outlines.len());
        let mut outline_index: HashMap<u64, usize> = HashMap::with_capacity(outlines.len());
        let mut nuc_map: HashMap<u64, Vec<[f32; 2]>> = nuclei.drain(..).collect();

        for (cell_id, cell_ring) in outlines {
            let cell_area_um2 = um
                .map(|u| patina_core::detection::ring_area(&cell_ring) as f32 * u * u)
                .unwrap_or(f32::NAN);
            let nuc_ring = nuc_map.remove(&cell_id);
            let nuc_area_um2 = nuc_ring
                .as_ref()
                .and_then(|r| um.map(|u| patina_core::detection::ring_area(r) as f32 * u * u))
                .unwrap_or(f32::NAN);
            let (nucleus, cell) = match nuc_ring {
                Some(n) => (n, cell_ring),
                None => (cell_ring, Vec::new()),
            };
            let det = Detection {
                nucleus,
                cell,
                parent: Some(TAG.into()),
                ..Default::default()
            };
            let idx = cells.len();
            outline_index.insert(cell_id, idx);
            // Transcripts stays NaN until matched to a matrix barcode.
            cells.push((det, vec![cell_area_um2, nuc_area_um2, f32::NAN]));
        }

        let h5_path = self.segmented.join(MATRIX_H5);
        let mtx_dir = self.segmented.join(MATRIX_DIR);
        let matrix = if h5_path.is_file() {
            read_matrix_h5(&h5_path, &outline_index)?
        } else if mtx_dir.join(MTX).is_file() {
            read_matrix_mtx(&mtx_dir, &outline_index)?
        } else {
            return Err(format!(
                "{} has neither {MATRIX_H5} nor {MATRIX_DIR}/{MTX}",
                self.segmented.display()
            ));
        };

        for (row, &det_idx) in matrix.matched_indices.iter().enumerate() {
            cells[det_idx].1[2] = matrix.transcripts[row] as f32;
        }

        let uncounted_outlines = cells.len().saturating_sub(matrix.matched_indices.len());
        let mut method =
            "Cells outlined by Space Ranger, with the transcripts it counted in each.".to_owned();
        if uncounted_outlines > 0 {
            method += &format!(
                " {uncounted_outlines} outline{} had no row in the filtered matrix and {} kept as no counts.",
                if uncounted_outlines == 1 { "" } else { "s" },
                if uncounted_outlines == 1 { "is" } else { "are" },
            );
        }

        let mut run = json!({
            "catalogLayer": TAG,
            "model": "Visium HD cells",
            "maker": "10x Genomics Space Ranger",
            "method": method,
            "description": "The outlines and counts are Space Ranger's own. Patina did not check them.",
            "counted_cells": matrix.matched_indices.len(),
            "outlines_without_counts": uncounted_outlines,
        });
        if let Some(u) = um {
            run["pixel_size_um"] = json!(u);
        }

        let columns = vec![
            "Cell: Area µm^2".to_owned(),
            "Nucleus: Area µm^2".to_owned(),
            "Transcripts".to_owned(),
        ];

        Ok(Cells {
            columns,
            cells,
            matched_indices: matrix.matched_indices,
            matched_names: matrix.matched_names,
            features: matrix.features,
            encoded_counts: matrix.encoded_counts,
            without_outline: matrix.without_outline,
            uncounted_outlines,
            run,
        })
    }
}

impl Cells {
    pub fn len(&self) -> usize {
        self.cells.len()
    }

    pub fn is_empty(&self) -> bool {
        self.cells.is_empty()
    }

    /// Put Space Ranger's cells on the slide, replacing any earlier Visium HD
    /// import. Returns how many outlines were added.
    pub fn add_to(self, dets: &mut Detections, time: &str) -> usize {
        dets.remove_where(|d, _| d.parent.as_deref() == Some(TAG));
        dets.runs.retain(|r| r["catalogLayer"] != TAG);
        let n = self.cells.len();
        dets.append(&self.columns, self.cells);
        let base = dets.len() - n;
        let items = dets.items();
        // Only matched outlines go into `Genes.rows`: unmatched outlines stay
        // omitted so every gene column holds `NaN` ("no counts"), never `0`.
        let rows: Vec<u64> = self
            .matched_indices
            .iter()
            .map(|&idx| items[base + idx].id)
            .collect();
        let mut encoded = self.encoded_counts;
        let genes = Genes::new(self.features, rows, self.matched_names, |f| {
            VarintPairs::new(std::mem::take(&mut encoded[f]))
        });
        let mut run = self.run;
        run["genes"] = json!(genes.fingerprint());
        run["time"] = json!(time);
        run["cells"] = json!(n);
        dets.runs.push(run);
        dets.set_genes(Arc::new(genes));
        n
    }

    /// Re-attach only the gene counts to Visium HD cells that are already on
    /// `dets`, leaving cell classes, added measurements and other detections
    /// untouched. Refuses without changing `dets` if the slide's cells do not
    /// match this run one-to-one.
    pub fn attach_genes_to(self, dets: &mut Detections) -> Result<usize> {
        let existing: Vec<(u64, &Detection)> = dets
            .items()
            .iter()
            .filter(|d| d.parent.as_deref() == Some(TAG))
            .map(|d| (d.id, d))
            .collect();
        let matches = existing.len() == self.cells.len()
            && existing
                .iter()
                .zip(&self.cells)
                .all(|((_, a), (b, _))| a.nucleus == b.nucleus && a.cell == b.cell);
        if !matches {
            return Err(format!(
                "the cells on this slide ({}) do not match the {} cells in this Visium HD run one-to-one, so the gene counts were not restored (your cell classes and measurements were kept). To replace the cells instead, run again with again: true",
                existing.len(),
                self.cells.len()
            ));
        }
        let rows: Vec<u64> = self
            .matched_indices
            .iter()
            .map(|&idx| existing[idx].0)
            .collect();
        let n = existing.len();
        let mut encoded = self.encoded_counts;
        let genes = Genes::new(self.features, rows, self.matched_names, |f| {
            VarintPairs::new(std::mem::take(&mut encoded[f]))
        });
        let fp = json!(genes.fingerprint());
        if let Some(run) = dets.runs.iter_mut().find(|r| r["catalogLayer"] == TAG) {
            run["genes"] = fp;
        } else {
            let mut run = self.run;
            run["genes"] = fp;
            run["cells"] = json!(n);
            dets.runs.push(run);
        }
        dets.set_genes(Arc::new(genes));
        dets.touch();
        Ok(n)
    }
}

// ---- Folder layout, H&E image pairing & scalefactors ----

fn segmented_dir(dir: &Path) -> Option<PathBuf> {
    let candidates = [
        dir.join("outs/segmented_outputs"),
        dir.join("segmented_outputs"),
        dir.to_owned(),
    ];
    candidates.into_iter().find(|d| {
        d.join(CELL_GEOJSON).is_file()
            && (d.join(MATRIX_H5).is_file() || d.join(MATRIX_DIR).join(MTX).is_file())
    })
}

fn canonical(p: &Path) -> PathBuf {
    std::fs::canonicalize(p).unwrap_or_else(|_| p.to_owned())
}

fn is_ignored_helper_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if lower.starts_with('.') {
        return true;
    }
    matches!(
        lower.as_str(),
        "cytassist_image.tif"
            | "cytassist_image.tiff"
            | "tissue_hires_image.png"
            | "tissue_lowres_image.png"
            | "aligned_fiducials.jpg"
            | "detected_tissue_image.jpg"
            | "nucleus_instance_mask.tif"
            | "nucleus_instance_mask.tiff"
            | "cell_instance_mask.tif"
            | "cell_instance_mask.tiff"
    ) || lower.ends_with("_cytassist_image.tif")
        || lower.ends_with("_cytassist_image.tiff")
        || lower.ends_with("_mask.tif")
        || lower.ends_with("_mask.tiff")
        || lower.ends_with("_mask.ome.tif")
        || lower.ends_with("_mask.ome.tiff")
}

fn is_candidate_slide_file(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    if is_ignored_helper_name(name) {
        return false;
    }
    if path.is_dir() {
        return path.join("zarr.json").is_file() || path.join(".zattrs").is_file();
    }
    if !path.is_file() {
        return false;
    }
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| SLIDE_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
}

fn find_candidate_images(dir: &Path, outs: &Path) -> Vec<PathBuf> {
    let mut dirs = vec![dir.to_owned()];
    if outs != dir {
        dirs.push(outs.to_owned());
    }
    let mut seen: HashSet<PathBuf> = HashSet::new();
    let mut found: Vec<PathBuf> = Vec::new();
    for d in dirs {
        let Ok(rd) = std::fs::read_dir(&d) else {
            continue;
        };
        let mut entries: Vec<PathBuf> = rd.filter_map(|e| Some(e.ok()?.path())).collect();
        entries.sort();
        for p in entries {
            if is_candidate_slide_file(&p) && seen.insert(canonical(&p)) {
                found.push(p);
            }
        }
    }
    found
}

fn classify_images(mut images: Vec<PathBuf>) -> ImageLookup {
    match images.len() {
        0 => ImageLookup::None,
        1 => ImageLookup::One(images.pop().expect("len 1")),
        _ => ImageLookup::Multiple(images),
    }
}

#[derive(Debug, Clone, Default, serde::Deserialize)]
struct Scalefactors {
    #[serde(default)]
    microns_per_pixel: Option<f64>,
    #[serde(default)]
    tissue_hires_scalef: Option<f64>,
    #[serde(default)]
    tissue_lowres_scalef: Option<f64>,
    #[serde(default)]
    bin_size_um: Option<f64>,
}

fn all_scalefactors(dir: &Path, outs: &Path, segmented: &Path) -> Vec<(Scalefactors, PathBuf)> {
    let spatial_dirs = [
        segmented.join("spatial"),
        outs.join("spatial"),
        outs.join("binned_outputs/square_008um/spatial"),
        outs.join("binned_outputs/square_016um/spatial"),
        outs.join("binned_outputs/square_002um/spatial"),
        dir.join("spatial"),
        dir.join("outs/spatial"),
    ];
    let mut seen: HashSet<PathBuf> = HashSet::new();
    let mut out = Vec::new();
    for spatial in spatial_dirs {
        let path = spatial.join(SCALEFACTORS);
        if !path.is_file() || !seen.insert(canonical(&path)) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        if let Ok(sf) = serde_json::from_str::<Scalefactors>(&text) {
            out.push((sf, spatial));
        }
    }
    out
}

fn check_image_sizes(w: u64, h: u64, entries: &[(Scalefactors, PathBuf)]) -> Result<()> {
    for (sf, spatial_dir) in entries {
        let checks = [
            (sf.tissue_hires_scalef, spatial_dir.join(HIRES_IMAGE)),
            (sf.tissue_lowres_scalef, spatial_dir.join(LOWRES_IMAGE)),
        ];
        for (scalef, png_path) in checks {
            let Some(scale) = scalef.filter(|s| s.is_finite() && *s > 0.0) else {
                continue;
            };
            if !png_path.is_file() {
                continue;
            }
            let Ok((pw, ph)) = image::image_dimensions(&png_path) else {
                continue;
            };
            let pred_w = w as f64 * scale;
            let pred_h = h as f64 * scale;
            if (pred_w - f64::from(pw)).abs() > SCALE_TOLERANCE_PX
                || (pred_h - f64::from(ph)).abs() > SCALE_TOLERANCE_PX
            {
                let est_w = (f64::from(pw) / scale).round() as u64;
                let est_h = (f64::from(ph) / scale).round() as u64;
                return Err(format!(
                    "this image is {w} × {h} px, but Space Ranger aligned this run to about {est_w} × {est_h} px — choose the matching full-size H&E image"
                ));
            }
            // Checking the highest-resolution reference available is enough.
            return Ok(());
        }
    }
    Ok(())
}

fn check_cell_bounds(outlines: &[(u64, Vec<[f32; 2]>)], w: u64, h: u64) -> Result<()> {
    let max_x = w as f32 + EDGE_MARGIN_PX;
    let max_y = h as f32 + EDGE_MARGIN_PX;
    let mut inside = 0usize;
    for (_, ring) in outlines {
        let (mut sx, mut sy) = (0.0f64, 0.0f64);
        for &[x, y] in ring {
            sx += f64::from(x);
            sy += f64::from(y);
        }
        let n = ring.len() as f64;
        let cx = (sx / n) as f32;
        let cy = (sy / n) as f32;
        if cx >= -EDGE_MARGIN_PX && cx <= max_x && cy >= -EDGE_MARGIN_PX && cy <= max_y {
            inside += 1;
        }
    }
    let total = outlines.len();
    if total > 0 && (inside as f64) / (total as f64) < MIN_IN_BOUNDS_FRACTION {
        let outside = total - inside;
        return Err(format!(
            "the cells do not fit this image ({outside} of {total} fall outside {w} × {h} px) — choose the matching full-size H&E image"
        ));
    }
    Ok(())
}

// ---- Streaming typed GeoJSON parser ----

/// Stream `cell_segmentations.geojson` (or `nucleus_segmentations.geojson`)
/// without constructing a `serde_json::Value` DOM.
fn read_geojson_outlines(path: &Path) -> Result<Vec<(u64, Vec<[f32; 2]>)>> {
    let file = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let reader = BufReader::with_capacity(1 << 16, file);
    let mut de = serde_json::Deserializer::from_reader(reader);
    let outlines = de
        .deserialize_map(FeatureCollectionVisitor)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(outlines)
}

struct FeatureCollectionVisitor;

impl<'de> Visitor<'de> for FeatureCollectionVisitor {
    type Value = Vec<(u64, Vec<[f32; 2]>)>;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a GeoJSON FeatureCollection object")
    }

    fn visit_map<A: MapAccess<'de>>(
        self,
        mut map: A,
    ) -> std::result::Result<Self::Value, A::Error> {
        let mut features: Option<Vec<(u64, Vec<[f32; 2]>)>> = None;
        while let Some(key) = map.next_key::<String>()? {
            if key == "features" {
                features = Some(map.next_value_seed(FeaturesSeed)?);
            } else {
                let _: IgnoredAny = map.next_value()?;
            }
        }
        features.ok_or_else(|| de::Error::missing_field("features"))
    }
}

struct FeaturesSeed;

impl<'de> de::DeserializeSeed<'de> for FeaturesSeed {
    type Value = Vec<(u64, Vec<[f32; 2]>)>;

    fn deserialize<D: Deserializer<'de>>(
        self,
        deserializer: D,
    ) -> std::result::Result<Self::Value, D::Error> {
        deserializer.deserialize_seq(FeaturesVisitor)
    }
}

struct FeaturesVisitor;

impl<'de> Visitor<'de> for FeaturesVisitor {
    type Value = Vec<(u64, Vec<[f32; 2]>)>;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a sequence of GeoJSON features")
    }

    fn visit_seq<A: SeqAccess<'de>>(
        self,
        mut seq: A,
    ) -> std::result::Result<Self::Value, A::Error> {
        let mut out: Vec<(u64, Vec<[f32; 2]>)> = Vec::new();
        let mut seen: HashMap<u64, usize> = HashMap::new();
        while let Some(feat) = seq.next_element::<GeoFeature>()? {
            let cell_id = feat.properties.and_then(|p| p.cell_id.0).or(feat.id.0);
            let Some(cell_id) = cell_id else {
                continue;
            };
            let Some(ring) = feat.geometry.and_then(GeoGeometry::into_largest_ring) else {
                continue;
            };
            if let Some(&pos) = seen.get(&cell_id) {
                let area = patina_core::detection::ring_area;
                if area(&ring) > area(&out[pos].1) {
                    out[pos].1 = ring;
                }
            } else {
                seen.insert(cell_id, out.len());
                out.push((cell_id, ring));
            }
        }
        Ok(out)
    }
}

#[derive(serde::Deserialize)]
struct GeoFeature {
    #[serde(default)]
    id: OptionalCellId,
    #[serde(default)]
    geometry: Option<GeoGeometry>,
    #[serde(default)]
    properties: Option<GeoProperties>,
}

#[derive(serde::Deserialize)]
struct GeoProperties {
    #[serde(default)]
    cell_id: OptionalCellId,
}

#[derive(Default)]
struct OptionalCellId(Option<u64>);

impl<'de> serde::Deserialize<'de> for OptionalCellId {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        struct CellIdVisitor;
        impl Visitor<'_> for CellIdVisitor {
            type Value = OptionalCellId;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an integer or string cell_id")
            }
            fn visit_u64<E: de::Error>(self, v: u64) -> std::result::Result<Self::Value, E> {
                Ok(OptionalCellId(Some(v)))
            }
            fn visit_i64<E: de::Error>(self, v: i64) -> std::result::Result<Self::Value, E> {
                Ok(OptionalCellId(u64::try_from(v).ok()))
            }
            fn visit_f64<E: de::Error>(self, v: f64) -> std::result::Result<Self::Value, E> {
                if v.is_finite() && v >= 0.0 && v.fract() == 0.0 && v <= u64::MAX as f64 {
                    Ok(OptionalCellId(Some(v as u64)))
                } else {
                    Ok(OptionalCellId(None))
                }
            }
            fn visit_str<E: de::Error>(self, v: &str) -> std::result::Result<Self::Value, E> {
                Ok(OptionalCellId(parse_barcode_id(v)))
            }
            fn visit_none<E: de::Error>(self) -> std::result::Result<Self::Value, E> {
                Ok(OptionalCellId(None))
            }
            fn visit_unit<E: de::Error>(self) -> std::result::Result<Self::Value, E> {
                Ok(OptionalCellId(None))
            }
        }
        deserializer.deserialize_any(CellIdVisitor)
    }
}

/// A GeoJSON position: accepts 2D `[x, y]` or 3D+ `[x, y, z, ...]` arrays.
struct Coord([f64; 2]);

impl<'de> serde::Deserialize<'de> for Coord {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        struct CoordVisitor;
        impl<'de> Visitor<'de> for CoordVisitor {
            type Value = Coord;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a GeoJSON coordinate array [x, y, ...]")
            }
            fn visit_seq<A: SeqAccess<'de>>(
                self,
                mut seq: A,
            ) -> std::result::Result<Self::Value, A::Error> {
                let x: f64 = seq
                    .next_element()?
                    .ok_or_else(|| de::Error::invalid_length(0, &self))?;
                let y: f64 = seq
                    .next_element()?
                    .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                while seq.next_element::<IgnoredAny>()?.is_some() {}
                Ok(Coord([x, y]))
            }
        }
        deserializer.deserialize_seq(CoordVisitor)
    }
}

#[derive(serde::Deserialize)]
#[serde(tag = "type")]
enum GeoGeometry {
    Polygon {
        coordinates: Vec<Vec<Coord>>,
    },
    MultiPolygon {
        coordinates: Vec<Vec<Vec<Coord>>>,
    },
    #[serde(other)]
    Other,
}

impl GeoGeometry {
    fn into_largest_ring(self) -> Option<Vec<[f32; 2]>> {
        match self {
            GeoGeometry::Polygon { coordinates } => clean_ring(coordinates.into_iter().next()?),
            GeoGeometry::MultiPolygon { coordinates } => coordinates
                .into_iter()
                .filter_map(|poly| clean_ring(poly.into_iter().next()?))
                .max_by(|a, b| {
                    patina_core::detection::ring_area(a)
                        .total_cmp(&patina_core::detection::ring_area(b))
                }),
            GeoGeometry::Other => None,
        }
    }
}

fn clean_ring(raw: Vec<Coord>) -> Option<Vec<[f32; 2]>> {
    let mut ring: Vec<[f32; 2]> = Vec::with_capacity(raw.len());
    for Coord([x, y]) in raw {
        if !(x.is_finite() && y.is_finite()) {
            return None;
        }
        ring.push([x as f32, y as f32]);
    }
    if ring.len() > 1 && ring.first() == ring.last() {
        ring.pop();
    }
    (ring.len() >= 3).then_some(ring)
}

// ---- Compact direct-varint matrix reader ----

struct CompactMatrix {
    features: Vec<[String; 3]>,
    matched_indices: Vec<usize>,
    matched_names: Vec<String>,
    encoded_counts: Vec<Vec<u8>>,
    transcripts: Vec<u32>,
    without_outline: usize,
}

fn put_varint(out: &mut Vec<u8>, mut n: u64) {
    while n >= 0x80 {
        out.push(n as u8 | 0x80);
        n >>= 7;
    }
    out.push(n as u8);
}

/// Decodes a feature's delta-varint `(row_delta, count)` buffer on the fly so
/// `Genes::new` never holds a separate `Vec<(u32, u32)>`.
struct VarintPairs {
    bytes: Vec<u8>,
    at: usize,
    row: u32,
}

impl VarintPairs {
    fn new(bytes: Vec<u8>) -> Self {
        Self {
            bytes,
            at: 0,
            row: 0,
        }
    }

    fn next_u64(&mut self) -> Option<u64> {
        let mut n = 0u64;
        let mut shift = 0u32;
        while self.at < self.bytes.len() && shift < 64 {
            let b = self.bytes[self.at];
            self.at += 1;
            n |= u64::from(b & 0x7f) << shift;
            if b < 0x80 {
                return Some(n);
            }
            shift += 7;
        }
        None
    }
}

impl Iterator for VarintPairs {
    type Item = (u32, u32);

    fn next(&mut self) -> Option<Self::Item> {
        let delta = self.next_u64()? as u32;
        let count = self.next_u64()? as u32;
        self.row = self.row.wrapping_add(delta);
        Some((self.row, count))
    }
}

struct BarcodeMap {
    barcode_to_row: Vec<Option<u32>>,
    matched_indices: Vec<usize>,
    matched_names: Vec<String>,
    without_outline: usize,
}

fn map_barcodes(barcodes: Vec<String>, outline_index: &HashMap<u64, usize>) -> Result<BarcodeMap> {
    let mut barcode_to_row: Vec<Option<u32>> = Vec::with_capacity(barcodes.len());
    let mut matched_indices: Vec<usize> = Vec::new();
    let mut matched_names: Vec<String> = Vec::new();
    let mut seen_dets: HashSet<usize> = HashSet::new();
    let mut without_outline = 0usize;

    for barcode in barcodes {
        let matched = parse_barcode_id(&barcode)
            .and_then(|id| outline_index.get(&id).copied())
            .filter(|det_idx| seen_dets.insert(*det_idx));
        match matched {
            Some(det_idx) => {
                let row = matched_indices.len() as u32;
                barcode_to_row.push(Some(row));
                matched_indices.push(det_idx);
                matched_names.push(barcode);
            }
            None => {
                barcode_to_row.push(None);
                without_outline += 1;
            }
        }
    }

    if matched_indices.is_empty() && !outline_index.is_empty() {
        return Err("the counts are of other cells than the outlines".into());
    }

    Ok(BarcodeMap {
        barcode_to_row,
        matched_indices,
        matched_names,
        without_outline,
    })
}

/// Integer storage kind resolved once per HDF5 dataset so chunk reads do not
/// retry mismatched types or mask I/O errors.
#[derive(Clone, Copy)]
enum IntDtype {
    I64,
    U64,
    I32,
    U32,
}

impl IntDtype {
    fn of(ds: &hdf5_reader::Dataset) -> Result<Self> {
        match ds.dtype() {
            hdf5_reader::Datatype::FixedPoint {
                size: 8,
                signed: true,
                ..
            } => Ok(IntDtype::I64),
            hdf5_reader::Datatype::FixedPoint {
                size: 8,
                signed: false,
                ..
            } => Ok(IntDtype::U64),
            hdf5_reader::Datatype::FixedPoint {
                size: 4,
                signed: true,
                ..
            } => Ok(IntDtype::I32),
            hdf5_reader::Datatype::FixedPoint {
                size: 4,
                signed: false,
                ..
            } => Ok(IntDtype::U32),
            other => Err(format!(
                "unsupported integer datatype in HDF5 matrix: {other:?}"
            )),
        }
    }

    fn read_array(
        self,
        ds: &hdf5_reader::Dataset,
        e: impl Fn(hdf5_reader::error::Error) -> String,
    ) -> Result<Vec<i64>> {
        match self {
            IntDtype::I64 => Ok(ds.read_array::<i64>().map_err(e)?.iter().copied().collect()),
            IntDtype::U64 => ds
                .read_array::<u64>()
                .map_err(e)?
                .iter()
                .map(|&v| i64::try_from(v).map_err(|_| "HDF5 integer exceeds i64".into()))
                .collect(),
            IntDtype::I32 => Ok(ds
                .read_array::<i32>()
                .map_err(e)?
                .iter()
                .map(|&v| i64::from(v))
                .collect()),
            IntDtype::U32 => Ok(ds
                .read_array::<u32>()
                .map_err(e)?
                .iter()
                .map(|&v| i64::from(v))
                .collect()),
        }
    }

    fn read_slice(
        self,
        ds: &hdf5_reader::Dataset,
        slice: &SliceInfo,
        e: impl Fn(hdf5_reader::error::Error) -> String,
    ) -> Result<Vec<i64>> {
        match self {
            IntDtype::I64 => Ok(ds
                .read_slice::<i64>(slice)
                .map_err(e)?
                .iter()
                .copied()
                .collect()),
            IntDtype::U64 => ds
                .read_slice::<u64>(slice)
                .map_err(e)?
                .iter()
                .map(|&v| i64::try_from(v).map_err(|_| "HDF5 integer exceeds i64".into()))
                .collect(),
            IntDtype::I32 => Ok(ds
                .read_slice::<i32>(slice)
                .map_err(e)?
                .iter()
                .map(|&v| i64::from(v))
                .collect()),
            IntDtype::U32 => Ok(ds
                .read_slice::<u32>(slice)
                .map_err(e)?
                .iter()
                .map(|&v| i64::from(v))
                .collect()),
        }
    }
}

fn read_matrix_h5(path: &Path, outline_index: &HashMap<u64, usize>) -> Result<CompactMatrix> {
    let bad = |what: &str| format!("{}: {what}", path.display());
    let e = |err: hdf5_reader::error::Error| bad(&err.to_string());
    let file = Hdf5File::open(path).map_err(e)?;
    let set = |name: &str| file.dataset(&format!("matrix/{name}")).map_err(e);
    let text = |name: &str| set(name)?.read_strings().map_err(e);

    let barcodes = text("barcodes")?;
    let (ids, names, kinds) = (
        text("features/id")?,
        text("features/name")?,
        text("features/feature_type")?,
    );
    if ids.len() != names.len() || ids.len() != kinds.len() {
        return Err(bad("the features are not complete"));
    }

    let indptr_ds = set("indptr")?;
    let ends = IntDtype::of(&indptr_ds)?.read_array(&indptr_ds, e)?;
    let (indices, data) = (set("indices")?, set("data")?);
    let indices_dtype = IntDtype::of(&indices)?;
    let data_dtype = IntDtype::of(&data)?;
    let n = data.num_elements().map_err(e)?;
    if ends.len() != barcodes.len() + 1
        || ends[0] != 0
        || !ends.is_sorted()
        || ends.last() != Some(&(n as i64))
        || indices.num_elements().map_err(e)? != n
    {
        return Err(bad("the counts do not fit the cells"));
    }

    let BarcodeMap {
        barcode_to_row,
        matched_indices,
        matched_names,
        without_outline,
    } = map_barcodes(barcodes, outline_index)?;

    let n_features = ids.len();
    let is_gene: Vec<bool> = kinds.iter().map(|k| k == GENE).collect();
    let mut encoded_counts: Vec<Vec<u8>> = vec![Vec::new(); n_features];
    let mut last_row: Vec<u32> = vec![0; n_features];
    let mut transcripts: Vec<u32> = vec![0; matched_indices.len()];

    let mut cell = 0usize;
    for start in (0..n).step_by(AT_ONCE as usize) {
        let some = SliceInfo {
            selections: vec![SliceInfoElem::Slice {
                start,
                end: (start + AT_ONCE).min(n),
                step: 1,
            }],
        };
        let of = indices_dtype.read_slice(&indices, &some, e)?;
        let how_many = data_dtype.read_slice(&data, &some, e)?;
        for (at, (&f, &count)) in (start as i64..).zip(of.iter().zip(how_many.iter())) {
            while ends[cell + 1] <= at {
                cell += 1;
            }
            let Some(row) = barcode_to_row[cell] else {
                continue;
            };
            let f_idx = usize::try_from(f)
                .ok()
                .filter(|&i| i < n_features)
                .ok_or_else(|| bad("a count is of no known feature"))?;
            if count > 0 {
                let c = count as u32;
                let buf = &mut encoded_counts[f_idx];
                put_varint(buf, u64::from(row - last_row[f_idx]));
                put_varint(buf, u64::from(c));
                last_row[f_idx] = row;
                if is_gene[f_idx] {
                    transcripts[row as usize] = transcripts[row as usize].saturating_add(c);
                }
            }
        }
    }

    let features = ids
        .into_iter()
        .zip(names)
        .zip(kinds)
        .map(|((i, n), k)| [i, n, k])
        .collect();

    Ok(CompactMatrix {
        features,
        matched_indices,
        matched_names,
        encoded_counts,
        transcripts,
        without_outline,
    })
}

fn read_matrix_mtx(dir: &Path, outline_index: &HashMap<u64, usize>) -> Result<CompactMatrix> {
    let features_lines = gz_lines(&dir.join("features.tsv.gz"))?;
    let barcodes = gz_lines(&dir.join("barcodes.tsv.gz"))?;
    let features: Vec<[String; 3]> = features_lines
        .iter()
        .map(|l| {
            let mut f = l.split('\t').map(str::to_owned);
            std::array::from_fn(|_| f.next().unwrap_or_default())
        })
        .collect();
    let BarcodeMap {
        barcode_to_row,
        matched_indices,
        matched_names,
        without_outline,
    } = map_barcodes(barcodes, outline_index)?;

    let at = dir.join(MTX);
    let bad = |what: &str| format!("{}: {what}", at.display());
    let file = std::fs::File::open(&at).map_err(|e| format!("{}: {e}", at.display()))?;
    let mut reader = BufReader::with_capacity(
        1 << 16,
        flate2::read::MultiGzDecoder::new(BufReader::new(file)),
    );
    let mut line = String::new();
    let (mut sized, mut left) = (false, 0usize);
    let is_gene: Vec<bool> = features.iter().map(|f| f[2] == GENE).collect();
    let mut raw_counts: Vec<Vec<(u32, u32)>> = vec![Vec::new(); features.len()];
    let mut transcripts: Vec<u32> = vec![0; matched_indices.len()];

    loop {
        line.clear();
        let read = reader
            .read_line(&mut line)
            .map_err(|e| format!("{}: {e}", at.display()))?;
        if read == 0 {
            break;
        }
        let s = line.trim_end_matches(['\r', '\n']);
        if s.starts_with('%') || s.is_empty() {
            continue;
        }
        let mut parts = s.split_ascii_whitespace().map(str::parse::<usize>);
        let (Some(Ok(f)), Some(Ok(b)), Some(Ok(n))) = (parts.next(), parts.next(), parts.next())
        else {
            return Err(bad("a line is not three whole numbers"));
        };
        if !sized {
            if (f, b) != (features.len(), barcode_to_row.len()) {
                return Err(bad("the counts do not fit the cells"));
            }
            (sized, left) = (true, n);
            continue;
        }
        let Some(f_idx) = f.checked_sub(1).filter(|&i| i < features.len()) else {
            return Err(bad("a count is of no known feature"));
        };
        let Some(b_idx) = b.checked_sub(1).filter(|&i| i < barcode_to_row.len()) else {
            return Err(bad("a count is of no known cell"));
        };
        left = left
            .checked_sub(1)
            .ok_or_else(|| bad("there are too many counts"))?;
        if n > 0
            && let Some(row) = barcode_to_row[b_idx]
        {
            raw_counts[f_idx].push((row, n as u32));
            if is_gene[f_idx] {
                transcripts[row as usize] = transcripts[row as usize].saturating_add(n as u32);
            }
        }
    }
    if !sized || left > 0 {
        return Err(bad("it is cut short"));
    }

    let mut encoded_counts = Vec::with_capacity(features.len());
    for mut pairs in raw_counts {
        pairs.sort_unstable();
        let mut buf = Vec::new();
        let mut last = 0u32;
        for (row, count) in pairs {
            put_varint(&mut buf, u64::from(row - last));
            put_varint(&mut buf, u64::from(count));
            last = row;
        }
        encoded_counts.push(buf);
    }

    Ok(CompactMatrix {
        features,
        matched_indices,
        matched_names,
        encoded_counts,
        transcripts,
        without_outline,
    })
}

fn gz_lines(path: &Path) -> Result<Vec<String>> {
    let file = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut reader = BufReader::with_capacity(
        1 << 16,
        flate2::read::MultiGzDecoder::new(BufReader::new(file)),
    );
    let mut out = Vec::new();
    let mut line = String::new();
    loop {
        line.clear();
        let n = reader
            .read_line(&mut line)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        out.push(line.trim_end_matches(['\r', '\n']).to_owned());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::Compression;
    use flate2::write::GzEncoder;
    use std::io::Write;

    fn write_gz(path: &Path, text: &str) {
        let mut enc = GzEncoder::new(Vec::new(), Compression::default());
        enc.write_all(text.as_bytes()).unwrap();
        std::fs::write(path, enc.finish().unwrap()).unwrap();
    }

    fn write_png(path: &Path, w: u32, h: u32) {
        let img = image::RgbImage::new(w, h);
        img.save(path).unwrap();
    }

    fn write_sample_run(root: &Path) {
        let seg = root.join("outs/segmented_outputs");
        let mtx = seg.join(MATRIX_DIR);
        let spatial = root.join("outs/binned_outputs/square_008um/spatial");
        std::fs::create_dir_all(&mtx).unwrap();
        std::fs::create_dir_all(&spatial).unwrap();

        // Full-size H&E placeholder beside outs/ + ignored helper images.
        std::fs::write(root.join("sample_tissue_image.btf"), b"stub").unwrap();
        std::fs::write(root.join("outs/cytassist_image.tiff"), b"stub").unwrap();
        std::fs::write(seg.join("nucleus_instance_mask.tiff"), b"stub").unwrap();

        // Scale factors matching a 1000 x 800 full-res image (hires 200 x 160).
        std::fs::write(
            spatial.join(SCALEFACTORS),
            json!({
                "microns_per_pixel": 0.2738,
                "tissue_hires_scalef": 0.2,
                "tissue_lowres_scalef": 0.1,
                "bin_size_um": 8.0
            })
            .to_string(),
        )
        .unwrap();
        write_png(&spatial.join(HIRES_IMAGE), 200, 160);

        // Four outlines:
        // - cell 1: Polygon (with slight negative edge overhang y = -10.0)
        // - cell 2: Polygon, UNMATCHED (no row in matrix -> must stay "no counts", not 0)
        // - cell 3: MultiPolygon (two rings, larger ring kept)
        // - cell 4: Polygon, counted with 0 of EPCAM and 7 of PTPRC
        let geojson = json!({
            "type": "FeatureCollection",
            "features": [
                {
                    "type": "Feature",
                    "id": "ID_1",
                    "geometry": {
                        "type": "Polygon",
                        "coordinates": [[[100.0, -10.0], [140.0, -10.0], [140.0, 30.0], [100.0, 30.0], [100.0, -10.0]]]
                    },
                    "properties": { "cell_id": 1 }
                },
                {
                    "type": "Feature",
                    "id": "ID_2",
                    "geometry": {
                        "type": "Polygon",
                        "coordinates": [[[300.0, 100.0], [340.0, 100.0], [340.0, 140.0], [300.0, 140.0], [300.0, 100.0]]]
                    },
                    "properties": { "cell_id": 2 }
                },
                {
                    "type": "Feature",
                    "id": "ID_3",
                    "geometry": {
                        "type": "MultiPolygon",
                        "coordinates": [
                            [[[500.0, 500.0], [505.0, 500.0], [505.0, 505.0], [500.0, 505.0], [500.0, 500.0]]],
                            [[[500.0, 200.0], [560.0, 200.0], [560.0, 260.0], [500.0, 260.0], [500.0, 200.0]]]
                        ]
                    },
                    "properties": { "cell_id": 3 }
                },
                {
                    "type": "Feature",
                    "id": "ID_4",
                    "geometry": {
                        "type": "Polygon",
                        "coordinates": [[[700.0, 400.0], [740.0, 400.0], [740.0, 440.0], [700.0, 440.0], [700.0, 400.0]]]
                    },
                    "properties": { "cell_id": 4 }
                }
            ]
        });
        std::fs::write(seg.join(CELL_GEOJSON), geojson.to_string()).unwrap();

        // Nucleus outline for cell 1 only.
        let nuclei = json!({
            "type": "FeatureCollection",
            "features": [{
                "type": "Feature",
                "geometry": {
                    "type": "Polygon",
                    "coordinates": [[[110.0, 0.0], [130.0, 0.0], [130.0, 20.0], [110.0, 20.0], [110.0, 0.0]]]
                },
                "properties": { "cell_id": 1 }
            }]
        });
        std::fs::write(seg.join(NUCLEUS_GEOJSON), nuclei.to_string()).unwrap();

        // Barcodes deliberately out of GeoJSON order, skipping cell 2 (unmatched
        // outline), and including cell 99 (no outline in GeoJSON).
        write_gz(
            &mtx.join("barcodes.tsv.gz"),
            "cellid_000000003-1\ncellid_000000001-1\ncellid_000000099-1\ncellid_000000004-1\n",
        );
        write_gz(
            &mtx.join("features.tsv.gz"),
            "ENSG00000119888\tEPCAM\tGene Expression\n\
             ENSG00000081237\tPTPRC\tGene Expression\n\
             ENSG00000171345\tKRT19\tGene Expression\n\
             ENSG00000111640\tGAPDH\tGene Expression\n",
        );
        // 4 features x 4 barcodes, 6 non-zero entries:
        // col 1 (cell 3): EPCAM=5, KRT19=2
        // col 2 (cell 1): EPCAM=12, GAPDH=4
        // col 3 (cell 99, no outline): EPCAM=99
        // col 4 (cell 4): PTPRC=7
        write_gz(
            &mtx.join(MTX),
            "%%MatrixMarket matrix coordinate integer general\n\
             4 4 6\n\
             1 1 5\n\
             3 1 2\n\
             1 2 12\n\
             4 2 4\n\
             1 3 99\n\
             2 4 7\n",
        );
    }

    #[test]
    fn parse_barcode_id_matches_space_ranger_format() {
        assert_eq!(parse_barcode_id("cellid_000000001-1"), Some(1));
        assert_eq!(parse_barcode_id("cellid_000000003-1"), Some(3));
        assert_eq!(parse_barcode_id("cellid_000220704-2"), Some(220_704));
        assert_eq!(parse_barcode_id("ID_42"), Some(42));
        assert_eq!(parse_barcode_id("7"), Some(7));
        assert_eq!(parse_barcode_id("AAACCCAAGAAACACT-1"), None);
        assert_eq!(parse_barcode_id("s_008um_00001_00002-1"), None);
    }

    #[test]
    fn cell_id_join_preserves_unmatched_outline_as_no_counts() {
        let dir = tempfile::tempdir().unwrap();
        write_sample_run(dir.path());

        assert!(is_run(dir.path()));
        assert!(!is_older_run(dir.path()));

        let mut folder = Folder::open(dir.path()).unwrap();
        assert_eq!(
            folder.image(),
            ImageLookup::One(dir.path().join("sample_tissue_image.btf"))
        );
        assert!(folder.is_image(&dir.path().join("sample_tissue_image.btf")));
        assert!(!folder.is_image(&dir.path().join("outs/cytassist_image.tiff")));

        folder.set_image(1000, 800, Some(0.2738));
        let cells = folder.read().unwrap();
        assert_eq!(cells.len(), 4);
        assert_eq!(cells.without_outline, 1, "cell 99 had no outline");
        assert_eq!(cells.uncounted_outlines, 1, "cell 2 had no matrix row");

        let mut dets = Detections::default();
        assert_eq!(cells.add_to(&mut dets, "2026-12-31T00:00:00Z"), 4);

        // MultiPolygon for cell 3 picked the larger 60x60 ring (at y=200..260),
        // not the tiny 5x5 fragment, and stripped the closing duplicate vertex.
        assert_eq!(dets.items()[2].nucleus.len(), 4);
        assert!((dets.items()[2].nucleus[0][1] - 200.0).abs() < 1e-3);
        // Cell 1 has both nucleus and cell rings.
        assert_eq!(dets.items()[0].nucleus.len(), 4);
        assert_eq!(dets.items()[0].cell.len(), 4);

        // Transcript totals: cell 1 = 16, cell 2 = NaN (no counts), cell 3 = 7, cell 4 = 7.
        let t_col = dets.column_index("Transcripts").unwrap();
        assert_eq!(dets.value(0, t_col), 16.0);
        assert!(
            dets.value(1, t_col).is_nan(),
            "unmatched outline is not zero"
        );
        assert_eq!(dets.value(2, t_col), 7.0);
        assert_eq!(dets.value(3, t_col), 7.0);

        // Verify counts of all four genes match exactly, and cell 2 is NaN on every gene.
        let genes = dets.genes().unwrap().clone();
        let expected: [(&str, [Option<f32>; 4]); 4] = [
            ("EPCAM", [Some(12.0), None, Some(5.0), Some(0.0)]),
            ("PTPRC", [Some(0.0), None, Some(0.0), Some(7.0)]),
            ("KRT19", [Some(0.0), None, Some(2.0), Some(0.0)]),
            ("GAPDH", [Some(4.0), None, Some(0.0), Some(0.0)]),
        ];
        for (symbol, want) in expected {
            let f = genes.find(symbol).unwrap();
            let col_name = dets.show_gene(f).unwrap();
            let col = dets.column_index(&col_name).unwrap();
            for (i, w) in want.into_iter().enumerate() {
                let got = dets.value(i, col);
                match w {
                    Some(v) => assert_eq!(got, v, "{symbol} cell {i}"),
                    None => assert!(
                        got.is_nan(),
                        "{symbol} unmatched cell {i} must be NaN, got {got}"
                    ),
                }
            }
        }
    }

    #[test]
    fn pixel_size_prefers_ome_xml_over_scalefactors() {
        let dir = tempfile::tempdir().unwrap();
        write_sample_run(dir.path());
        let mut folder = Folder::open(dir.path()).unwrap();

        // Without trusted OME-XML mpp, falls back to scalefactors_json.json (0.2738).
        assert!((folder.pixel_size_um().unwrap() - 0.2738).abs() < 1e-6);

        // Trusted OME-XML mpp takes priority over scalefactors_json.json.
        folder.set_image(1000, 800, Some(0.25));
        assert!((folder.pixel_size_um().unwrap() - 0.25).abs() < 1e-6);
    }

    #[test]
    fn alignment_guard_accepts_edge_overhang_and_rejects_wrong_image() {
        let dir = tempfile::tempdir().unwrap();
        write_sample_run(dir.path());

        // Matching full-res size (1000x800) succeeds even with cell 1 at y = -10.
        let mut ok = Folder::open(dir.path()).unwrap();
        ok.set_image(1000, 800, Some(0.2738));
        assert!(ok.read().is_ok());

        // Opening the 200x160 tissue_hires_image.png fails Check A with expected size.
        let mut hires = Folder::open(dir.path()).unwrap();
        hires.set_image(200, 160, None);
        let err = hires.read().err().unwrap();
        assert!(err.contains("200 × 160"), "{err}");
        assert!(err.contains("1000 × 800"), "{err}");

        // Without scalefactors, Check B still catches an image too small for the cells.
        std::fs::remove_file(
            dir.path()
                .join("outs/binned_outputs/square_008um/spatial/scalefactors_json.json"),
        )
        .unwrap();
        let mut small = Folder::open(dir.path()).unwrap();
        small.set_image(200, 160, None);
        let err = small.read().err().unwrap();
        assert!(err.contains("do not fit this image"), "{err}");
    }

    #[test]
    fn older_space_ranger_run_is_detected_and_refused_clearly() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("outs/binned_outputs/square_008um/spatial"))
            .unwrap();
        std::fs::write(dir.path().join("he_slide.btf"), b"stub").unwrap();

        assert!(!is_run(dir.path()));
        assert!(is_older_run(dir.path()));
        assert_eq!(
            older_run_image(dir.path()),
            ImageLookup::One(dir.path().join("he_slide.btf"))
        );
        let err = Folder::open(dir.path()).unwrap_err();
        assert!(err.contains("Space Ranger 4"), "{err}");
    }

    #[test]
    fn image_pairing_handles_multiple_and_none() {
        let dir = tempfile::tempdir().unwrap();
        write_sample_run(dir.path());
        std::fs::write(dir.path().join("second_he.tif"), b"stub").unwrap();

        let folder = Folder::open(dir.path()).unwrap();
        match folder.image() {
            ImageLookup::Multiple(paths) => assert_eq!(paths.len(), 2),
            other => panic!("expected Multiple, got {other:?}"),
        }

        std::fs::remove_file(dir.path().join("sample_tissue_image.btf")).unwrap();
        std::fs::remove_file(dir.path().join("second_he.tif")).unwrap();
        assert_eq!(folder.image(), ImageLookup::None);
    }

    #[test]
    fn whole_transcriptome_18000_genes_imports_compactly() {
        let dir = tempfile::tempdir().unwrap();
        let seg = dir.path().join("outs/segmented_outputs");
        let mtx = seg.join(MATRIX_DIR);
        std::fs::create_dir_all(&mtx).unwrap();

        const N_CELLS: usize = 500;
        const N_GENES: usize = 18_000;

        // Write 500 cell outlines.
        let mut features_json = String::from(r#"{"type":"FeatureCollection","features":["#);
        for c in 1..=N_CELLS {
            if c > 1 {
                features_json.push(',');
            }
            let x = ((c % 50) * 20) as f64;
            let y = ((c / 50) * 20) as f64;
            features_json.push_str(&format!(
                r#"{{"type":"Feature","geometry":{{"type":"Polygon","coordinates":[[[{x},{y}],[{x2},{y}],[{x2},{y2}],[{x},{y2}],[{x},{y}]]]}},"properties":{{"cell_id":{c}}}}}"#,
                x2 = x + 10.0,
                y2 = y + 10.0,
            ));
        }
        features_json.push_str("]}");
        std::fs::write(seg.join(CELL_GEOJSON), features_json).unwrap();

        let mut barcodes = String::new();
        for c in 1..=N_CELLS {
            barcodes.push_str(&format!("cellid_{c:09}-1\n"));
        }
        write_gz(&mtx.join("barcodes.tsv.gz"), &barcodes);

        let mut feats = String::new();
        for g in 1..=N_GENES {
            feats.push_str(&format!("ENSG{g:011}\tGENE{g}\tGene Expression\n"));
        }
        write_gz(&mtx.join("features.tsv.gz"), &feats);

        // ~100,000 non-zero entries spread across all 18,000 genes.
        let nnz = N_CELLS * 200;
        let mut mtx_text = format!(
            "%%MatrixMarket matrix coordinate integer general\n{N_GENES} {N_CELLS} {nnz}\n"
        );
        for c in 1..=N_CELLS {
            for k in 0..200 {
                let g = ((c * 97 + k * 89) % N_GENES) + 1;
                let count = ((c + k) % 7) + 1;
                mtx_text.push_str(&format!("{g} {c} {count}\n"));
            }
        }
        write_gz(&mtx.join(MTX), &mtx_text);

        let mut folder = Folder::open(dir.path()).unwrap();
        folder.set_image(2000, 2000, Some(0.2738));
        let cells = folder.read().unwrap();
        assert_eq!(cells.len(), N_CELLS);
        assert_eq!(cells.uncounted_outlines, 0);

        let mut dets = Detections::default();
        cells.add_to(&mut dets, "2026-12-31T00:00:00Z");
        let genes = dets.genes().unwrap().clone();
        assert_eq!(genes.features().len(), N_GENES);
        // Spot-check cell 1, k=0 -> gene ((97 % 18000) + 1) = 98, count = ((1 + 0) % 7) + 1 = 2.
        let f = genes.find("GENE98").unwrap();
        let col = dets.show_gene(f).unwrap();
        let col_idx = dets.column_index(&col).unwrap();
        assert_eq!(dets.value(0, col_idx), 2.0);
    }

    #[test]
    fn fixture_run_reads_h5_matrix_and_matches_all_four_genes() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/visium-hd-run");
        assert!(is_run(&dir));
        let mut folder = Folder::open(&dir).unwrap();
        assert_eq!(
            folder.image(),
            ImageLookup::One(dir.join("Visium_HD_Made_Up_tissue_image.btf"))
        );
        folder.set_image(512, 512, Some(0.2738));
        let cells = folder.read().unwrap();
        assert_eq!(cells.len(), 5);
        assert_eq!(cells.without_outline, 1, "cell 99 has no outline");
        assert_eq!(cells.uncounted_outlines, 1, "cell 2 has no matrix row");

        let mut dets = Detections::default();
        cells.add_to(&mut dets, "2026-12-31T00:00:00Z");
        let genes = dets.genes().unwrap().clone();
        assert_eq!(genes.features().iter().filter(|f| f.is_gene()).count(), 4);

        let expected: [(&str, [Option<f32>; 5]); 4] = [
            ("EPCAM", [Some(12.0), None, Some(3.0), Some(0.0), Some(0.0)]),
            ("PTPRC", [Some(0.0), None, Some(0.0), Some(8.0), Some(0.0)]),
            ("KRT19", [Some(6.0), None, Some(9.0), Some(0.0), Some(0.0)]),
            ("GAPDH", [Some(4.0), None, Some(2.0), Some(5.0), Some(0.0)]),
        ];
        for (symbol, want) in expected {
            let f = genes.find(symbol).unwrap();
            let col = dets.show_gene(f).unwrap();
            let idx = dets.column_index(&col).unwrap();
            for (i, w) in want.into_iter().enumerate() {
                let got = dets.value(i, idx);
                match w {
                    Some(v) => assert_eq!(got, v, "{symbol} cell {i}"),
                    None => assert!(got.is_nan(), "{symbol} unmatched cell {i} must be NaN"),
                }
            }
        }
    }

    #[test]
    fn segmented_outputs_spatial_only_and_3d_geojson_and_prefixed_cytassist() {
        let dir = tempfile::tempdir().unwrap();
        let seg = dir.path().join("outs/segmented_outputs");
        let seg_spatial = seg.join("spatial");
        let mtx = seg.join(MATRIX_DIR);
        std::fs::create_dir_all(&seg_spatial).unwrap();
        std::fs::create_dir_all(&mtx).unwrap();

        // Only segmented_outputs/spatial/ exists (no binned_outputs/), plus a
        // dataset-prefixed CytAssist image that must be ignored.
        std::fs::write(dir.path().join("CRC_tissue_image.btf"), b"stub").unwrap();
        std::fs::write(dir.path().join("CRC_cytassist_image.tif"), b"stub").unwrap();
        std::fs::write(
            seg_spatial.join(SCALEFACTORS),
            json!({
                "microns_per_pixel": 0.2738,
                "tissue_hires_scalef": 0.25
            })
            .to_string(),
        )
        .unwrap();
        write_png(&seg_spatial.join(HIRES_IMAGE), 250, 200);

        // 3D coordinates [x, y, 0.0], float cell_id 1.0, and feature-level id "ID_2".
        let geo = json!({
            "type": "FeatureCollection",
            "features": [
                {
                    "type": "Feature",
                    "geometry": {
                        "type": "Polygon",
                        "coordinates": [[[10.0, 10.0, 0.0], [50.0, 10.0, 0.0], [50.0, 50.0, 0.0], [10.0, 50.0, 0.0], [10.0, 10.0, 0.0]]]
                    },
                    "properties": { "cell_id": 1.0 }
                },
                {
                    "type": "Feature",
                    "id": "ID_2",
                    "geometry": {
                        "type": "Polygon",
                        "coordinates": [[[100.0, 100.0, 0.0], [140.0, 100.0, 0.0], [140.0, 140.0, 0.0], [100.0, 140.0, 0.0], [100.0, 100.0, 0.0]]]
                    },
                    "properties": {}
                }
            ]
        });
        std::fs::write(seg.join(CELL_GEOJSON), geo.to_string()).unwrap();
        write_gz(
            &mtx.join("barcodes.tsv.gz"),
            "cellid_000000001-1\ncellid_000000002-1\n",
        );
        write_gz(
            &mtx.join("features.tsv.gz"),
            "ENSG00000119888\tEPCAM\tGene Expression\n",
        );
        write_gz(
            &mtx.join(MTX),
            "%%MatrixMarket matrix coordinate integer general\n1 2 2\n1 1 3\n1 2 7\n",
        );

        let mut folder = Folder::open(dir.path()).unwrap();
        assert_eq!(
            folder.image(),
            ImageLookup::One(dir.path().join("CRC_tissue_image.btf"))
        );
        assert!((folder.pixel_size_um().unwrap() - 0.2738).abs() < 1e-6);

        // Wrong size rejected via segmented_outputs/spatial/tissue_hires_image.png.
        folder.set_image(250, 200, None);
        assert!(folder.read().is_err());

        // Matching full-res size (1000 x 800) succeeds and joins both cells.
        folder.set_image(1000, 800, None);
        let cells = folder.read().unwrap();
        assert_eq!(cells.len(), 2);
        assert_eq!(cells.uncounted_outlines, 0);
    }

    #[test]
    fn attach_genes_to_preserves_classes_and_refuses_mismatch() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/visium-hd-run");
        let read = || {
            let mut f = Folder::open(&dir).unwrap();
            f.set_image(512, 512, None);
            f.read().unwrap()
        };
        let mut d = Detections::new();
        read().add_to(&mut d, "then");
        // Classify 4 cells and add a measurement column, then drop gene counts.
        d.set_classes(vec![
            Some("Tumor".into()),
            Some("Tumor".into()),
            Some("Tumor".into()),
            Some("Tumor".into()),
            None,
        ]);
        let extra = vec![10.0, 20.0, 30.0, 40.0, 50.0];
        let rows: Vec<(usize, Vec<f32>)> = extra
            .iter()
            .enumerate()
            .map(|(i, &v)| (i, vec![v]))
            .collect();
        d.set_values(&["Custom score".to_owned()], &rows);
        let mut without_genes = Detections::decode(&d.encode()).unwrap();
        assert!(without_genes.genes().is_none());

        // Repair attaches gene counts while keeping every class and measurement.
        assert_eq!(read().attach_genes_to(&mut without_genes).unwrap(), 5);
        assert!(without_genes.genes().is_some());
        let classes: Vec<Option<&str>> = without_genes
            .items()
            .iter()
            .map(|c| c.class.as_deref())
            .collect();
        assert_eq!(
            classes,
            vec![
                Some("Tumor"),
                Some("Tumor"),
                Some("Tumor"),
                Some("Tumor"),
                None
            ]
        );
        let col = without_genes.column_index("Custom score").unwrap();
        let vals: Vec<f32> = (0..5).map(|i| without_genes.value(i, col)).collect();
        assert_eq!(vals, extra);
        let g = without_genes.genes().unwrap().clone();
        let epcam = without_genes.show_gene(g.find("EPCAM").unwrap()).unwrap();
        let ec = without_genes.column_index(&epcam).unwrap();
        assert_eq!(without_genes.value(0, ec), 12.0);
        assert!(without_genes.value(1, ec).is_nan());

        // If a cell was removed, repair refuses and keeps remaining classes intact.
        let mut changed = Detections::decode(&without_genes.encode()).unwrap();
        let first_id = changed.items()[0].id;
        changed.remove_where(|c, _| c.id == first_id);
        let err = read().attach_genes_to(&mut changed).unwrap_err();
        assert!(err.contains("one-to-one"), "{err}");
        assert!(changed.genes().is_none());
        assert_eq!(changed.len(), 4);
        assert_eq!(
            changed
                .items()
                .iter()
                .filter(|c| c.class.as_deref() == Some("Tumor"))
                .count(),
            3
        );
    }
}
