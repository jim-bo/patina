//! The folder that a Xenium instrument (10x Genomics) writes for one region
//! of a slide: which image to open, the cells its software outlined, and how
//! many transcripts of each gene it counted in each cell.
//!
//! Read from `experiment.xenium` (what the run was), the tables `cells`,
//! `cell_boundaries` and `nucleus_boundaries` (each as `.parquet` or
//! `.csv.gz`) and `cell_feature_matrix.h5`, and single transcripts from
//! `transcripts.parquet`. Positions in them are micrometres from the
//! image's corner. Written after 10x's description of the files and checked
//! against its public example runs of versions 1 to 3.
//!
//! Studies seldom publish all of a run. Without `experiment.xenium` the
//! pixel size is the image's; without the matrix file the counts come from
//! the folder `cell_feature_matrix/` or are counted from the transcripts;
//! without outlines each cell is a circle of its area; and without any table
//! of cells they are spots in the middle of their transcripts.

use std::borrow::Cow;
use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use hdf5_reader::{Hdf5File, SliceInfo, SliceInfoElem};
use parquet::column::reader::{ColumnReader, ColumnReaderImpl};
use parquet::data_type::{
    ByteArray, ByteArrayType, DataType, DoubleType, FloatType, Int32Type, Int64Type,
};
use parquet::file::reader::{FileReader, RowGroupReader, SerializedFileReader};
use patina_core::genes::Genes;
use patina_core::{Detection, Detections};
use rayon::prelude::*;
use serde_json::{Value, json};

type Result<T> = std::result::Result<T, String>;

/// The file that makes a folder a Xenium run.
const EXPERIMENT: &str = "experiment.xenium";
/// What marks the cells, and the run they came with, on a slide.
pub const TAG: &str = "xenium";
/// How many counts are read at once.
const AT_ONCE: u64 = 4_000_000;

/// How many transcripts of each feature are in each cell.
struct Matrix {
    /// The id, name and kind of each.
    features: Vec<[String; 3]>,
    /// The cells' names.
    barcodes: Vec<String>,
    /// For each feature, the cells (by their place in `barcodes`, in order)
    /// that have any, and how many.
    counts: Vec<Vec<(u32, u32)>>,
}

/// Whether `path` is the folder of a run: it says so itself, or has the
/// image and the cells under the names the instrument gives them.
pub fn is_run(path: &Path) -> bool {
    let cells = || {
        [CELLS, OUTLINES, TRANSCRIPTS]
            .iter()
            .find_map(|t| table_file(path, t))
    };
    path.join(EXPERIMENT).is_file() || (cells().is_some() && image_in(path).is_some())
}

const CELLS: &str = "cells";
const OUTLINES: &str = "cell_boundaries";
const NUCLEI: &str = "nucleus_boundaries";
const MATRIX: &str = "cell_feature_matrix";

/// The table `name` in `dir`, in the form that is there.
fn table_file(dir: &Path, name: &str) -> Option<PathBuf> {
    let mut found = [".parquet", ".csv.gz"].map(|e| dir.join(format!("{name}{e}")));
    let at = found.iter().position(|p| p.is_file())?;
    Some(std::mem::take(&mut found[at]))
}

/// The image to look at, by the names the instrument gives it: the one in
/// focus, of which a run has a file for each stain, or else the stack of
/// focal planes that it was made from.
fn image_in(dir: &Path) -> Option<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(dir.join("morphology_focus"))
        .into_iter()
        .flatten()
        .filter_map(|e| Some(e.ok()?.path()))
        .filter(|p| p.to_string_lossy().ends_with(".ome.tif"))
        .collect();
    found.sort();
    let one = ["morphology_focus.ome.tif", "morphology.ome.tif"].map(|n| dir.join(n));
    let one = one.into_iter().find(|p| p.is_file());
    found.into_iter().next().or(one)
}

const TRANSCRIPTS: &str = "transcripts";

/// How large a cell is drawn, in µm², if the run doesn't say anything of its
/// size: a nucleus of 8 µm.
const SPOT_AREA: f32 = 50.0;
/// Transcripts are counted in cells from this quality score up, so these are
/// the ones shown too. 20 means a chance of 1 in 100 that it is not that gene.
pub const QUALITY: f32 = 20.0;
/// How many transcripts are read at once.
const ROWS: usize = 1 << 16;

/// The folder of a run.
#[derive(Debug, Clone)]
pub struct Folder {
    dir: PathBuf,
    /// What `experiment.xenium` says, or nothing.
    about: Value,
    /// The pixel size of the image, for when the run does not say it.
    pixel: Option<f32>,
}

/// The cells of a run with their counts, ready to go on its image.
pub struct Cells {
    columns: Vec<String>,
    /// Each cell as an outline with its measurements, and its name.
    cells: Vec<(Detection, Vec<f32>)>,
    names: Vec<String>,
    features: Vec<[String; 3]>,
    /// For each feature, the cells that have any and how many.
    counts: Vec<Vec<(u32, u32)>>,
    /// Cells in the table that have no outline, which are left out.
    pub without_outline: usize,
    run: Value,
}

/// Where the transcripts of one gene were found.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Transcripts {
    pub gene: String,
    /// In pixels of the image.
    pub points: Vec<[f32; 2]>,
    /// How many of them the Xenium software put in a cell.
    pub in_cells: usize,
    /// How many more there are of a lower quality than [`QUALITY`].
    pub left_out: usize,
}

impl Folder {
    /// The run that `path` is the folder of, or a file in.
    pub fn around(path: &Path) -> Option<Self> {
        let dir = path.ancestors().take(3).find(|d| is_run(d))?;
        Self::open(dir).ok()
    }

    pub fn open(dir: &Path) -> Result<Self> {
        if !is_run(dir) {
            return Err(format!("{} is not a Xenium run", dir.display()));
        }
        let path = dir.join(EXPERIMENT);
        let e = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
        let about = match std::fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str(&text).map_err(|x| e(&x))?,
            Err(x) if x.kind() == std::io::ErrorKind::NotFound => Value::Null,
            Err(x) => return Err(e(&x)),
        };
        Ok(Self {
            dir: dir.to_owned(),
            about,
            pixel: None,
        })
    }

    /// Say how wide a pixel of its image is, in micrometres, which counts
    /// when the run itself does not.
    pub fn set_pixel(&mut self, um: Option<f64>) {
        self.pixel = um.map(|um| um as f32);
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The image to look at: the one in focus, of which a run has a file for
    /// each stain.
    pub fn image(&self) -> Result<PathBuf> {
        let named = self.about["images"]["morphology_focus_filepath"].as_str();
        let inside = |p: &&str| {
            let mut parts = Path::new(p).components();
            !p.is_empty() && parts.all(|c| matches!(c, Component::Normal(_)))
        };
        let named = named.filter(inside).map(|p| self.dir.join(p));
        if let Some(p) = named.filter(|p| p.is_file()) {
            return Ok(p);
        }
        image_in(&self.dir)
            .ok_or_else(|| format!("{} has no morphology_focus image", self.dir.display()))
    }

    /// Whether this file is one of the images in focus, whose pixels the
    /// cells' places are in.
    pub fn is_image(&self, path: &Path) -> bool {
        let full = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_owned());
        let Ok(image) = self.image() else {
            return false;
        };
        let (path, image) = (full(path), full(&image));
        path == image
            || (path.parent() == image.parent() && path.parent() != Some(&*full(&self.dir)))
    }

    fn table(&self, name: &str, columns: &[&str]) -> Result<Table> {
        let path = table_file(&self.dir, name)
            .ok_or_else(|| format!("{} has no table {name}", self.dir.display()))?;
        Table::open(&path, columns, None)
    }

    /// Outlines by cell, in pixels; none if the run came without the table.
    /// Of a cell with several nuclei, the largest.
    fn outlines(&self, name: &str, um: f32) -> Result<HashMap<String, Vec<[f32; 2]>>> {
        let mut all: HashMap<String, Vec<[f32; 2]>> = HashMap::new();
        if table_file(&self.dir, name).is_none() {
            return Ok(all);
        }
        let mut t = self.table(name, &["cell_id", "vertex_x", "vertex_y", "label_id"])?;
        let [id, x, y] = ["cell_id", "vertex_x", "vertex_y"].map(|c| t.column(c));
        let (id, x, y) = (id?, x?, y?);
        let label = t.column("label_id").ok();
        let mut now: Option<(String, String, Vec<[f32; 2]>)> = None;
        let mut keep = |done: Option<(String, String, Vec<[f32; 2]>)>| {
            let Some((cell, _, mut ring)) = done else {
                return;
            };
            if ring.len() > 1 && ring.first() == ring.last() {
                ring.pop();
            }
            let area = patina_core::detection::ring_area;
            if ring.len() >= 3 && all.get(&cell).is_none_or(|r| area(r) < area(&ring)) {
                all.insert(cell, ring);
            }
        };
        while t.next()? {
            let (cell, of) = (t.text(id), label.map(|l| t.text(l)).unwrap_or_default());
            if now.as_ref().is_none_or(|n| n.0 != cell || n.1 != of) {
                keep(now.replace((cell.into_owned(), of.into_owned(), Vec::new())));
            }
            let point = [t.number(x) / um, t.number(y) / um];
            if !(point[0].is_finite() && point[1].is_finite()) {
                return Err(t.bad("an outline has a corner without a place"));
            }
            now.as_mut().expect("just set").2.push(point);
        }
        keep(now);
        Ok(all)
    }

    /// The table of cells.
    fn rows(&self) -> Result<Vec<Row>> {
        let mut t = self.table(
            CELLS,
            &[
                "cell_id",
                "x_centroid",
                "y_centroid",
                "transcript_counts",
                "control_probe_counts",
                "control_codeword_counts",
                "cell_area",
                "nucleus_area",
            ],
        )?;
        let id = t.column("cell_id")?;
        let [x, y, transcripts, cell, nucleus, probes, codewords] = [
            "x_centroid",
            "y_centroid",
            "transcript_counts",
            "cell_area",
            "nucleus_area",
            "control_probe_counts",
            "control_codeword_counts",
        ]
        .map(|c| t.column(c).ok());
        let mut rows = Vec::new();
        while t.next()? {
            let value = |c: Option<usize>| c.map_or(f32::NAN, |c| t.number(c));
            let controls = [probes, codewords].into_iter().flatten();
            rows.push(Row {
                name: t.text(id).into_owned(),
                centre: [value(x), value(y)],
                values: [
                    value(cell),
                    value(nucleus),
                    value(transcripts),
                    controls.map(|c| t.number(c)).sum(),
                ],
            });
        }
        Ok(rows)
    }

    /// Read the cells and their counts. Takes seconds on a large run.
    pub fn read(&self) -> Result<Cells> {
        let um = self.pixel()?;
        let ((outlines, nuclei), (rows, matrix)) = rayon::join(
            || rayon::join(|| self.outlines(OUTLINES, um), || self.outlines(NUCLEI, um)),
            || {
                let some = |there: bool, read: fn(&Self) -> Result<_>| there.then(|| read(self));
                rayon::join(
                    || match table_file(&self.dir, CELLS) {
                        Some(_) => self.rows().map(Some),
                        None => Ok(None),
                    },
                    || {
                        let h5 = self.dir.join(format!("{MATRIX}.h5")).is_file();
                        let mtx = !h5 && self.dir.join(MATRIX).join(MTX).is_file();
                        some(h5, Self::matrix_h5)
                            .or_else(|| some(mtx, Self::matrix_mtx))
                            .transpose()
                    },
                )
            },
        );
        let (mut outlines, mut nuclei) = (outlines?, nuclei?);
        let rows = rows?;
        // Nothing but the transcripts says where the cells are.
        let spots = rows.is_none() && outlines.is_empty();
        let rows = match rows {
            Some(rows) => rows,
            None if spots => self.rows_of_transcripts()?,
            None => Row::of_outlines(&outlines, um),
        };
        let circles = outlines.is_empty() && !rows.is_empty();
        let columns = [
            "Cell: Area µm^2",
            "Nucleus: Area µm^2",
            "Transcripts",
            "Negative control counts",
        ];
        let (mut cells, mut names, mut without_outline) = (Vec::new(), Vec::new(), 0);
        for row in rows {
            let outline = match circles {
                true if spots => row.circle(SPOT_AREA, um),
                true => row.circle(row.values[0], um),
                false => outlines.remove(&row.name),
            };
            let Some(cell) = outline else {
                without_outline += 1;
                continue;
            };
            // Without a nucleus, the cell is one plain outline.
            let (nucleus, cell) = match nuclei.remove(&row.name) {
                Some(n) => (n, cell),
                None => (cell, Vec::new()),
            };
            let d = Detection {
                nucleus,
                cell,
                parent: Some(TAG.into()),
                ..Default::default()
            };
            cells.push((d, row.values.to_vec()));
            names.push(row.name);
        }
        let matrix = matrix?;
        let counted = matrix.is_none();
        let Matrix {
            features,
            barcodes,
            mut counts,
        } = match matrix {
            Some(m) => m,
            None => self.count(&names)?,
        };
        // The matrix has an order of its own.
        let place: HashMap<&str, u32> = names.iter().map(String::as_str).zip(0..).collect();
        let place: Vec<Option<u32>> = barcodes
            .iter()
            .map(|b| place.get(b.as_str()).copied())
            .collect();
        if place.iter().flatten().next().is_none() && !cells.is_empty() {
            return Err("the counts are of other cells than the outlines".into());
        }
        let in_order = place.iter().flatten().is_sorted();
        for c in &mut counts {
            *c = c
                .iter()
                .filter_map(|&(b, n)| Some((place[b as usize]?, n)))
                .collect();
            if !in_order {
                c.sort_unstable();
            }
        }
        let a = |k: &str| self.about[k].as_str().filter(|s| !s.is_empty());
        let version = a("analysis_sw_version").map(|v| v.trim_start_matches("xenium-"));
        let maker = match version {
            Some(v) => format!("10x Genomics Xenium software {v}"),
            None => "10x Genomics Xenium software".to_owned(),
        };
        let panel = a("panel_name").unwrap_or("a panel without a name");
        let how = match circles {
            true if spots => {
                "Cells found by the Xenium software. The run came without their places, sizes and outlines, so each is drawn as a spot of the same size, in the middle of its transcripts, and cells without transcripts are missing. Transcripts were counted in the cells' real outlines."
            }
            true => {
                "Cells found by the Xenium software. The run came without their outlines, so each is drawn as a circle of the cell's area around its centre. Transcripts were counted in the cells' real outlines."
            }
            false => {
                "Cells outlined by the Xenium software, with the transcripts it counted in each."
            }
        };
        let counting = match counted {
            true => {
                " The run came without its table of counts, so Patina counted the transcripts that the Xenium software put in each cell, those with a quality score of 20 or more."
            }
            false => "",
        };
        // No names of the run or the region: people write cases in them.
        let run = json!({
            "catalogLayer": TAG,
            "model": "Xenium cells",
            "maker": maker,
            "method": format!("{how}{counting} Panel: {panel}."),
            "description": "The outlines and counts are the instrument's own. Patina did not check them.",
            "panel": panel,
            "pixel_size_um": um,
        });
        Ok(Cells {
            columns: columns.map(str::to_owned).to_vec(),
            cells,
            names,
            features,
            counts,
            without_outline,
            run,
        })
    }

    /// The micrometres a pixel of the image is wide.
    fn pixel(&self) -> Result<f32> {
        let um = self.about["pixel_size"].as_f64().map(|um| um as f32);
        um.or(self.pixel)
            .filter(|um| *um > 0.0 && um.is_finite())
            .ok_or_else(|| "neither the run nor its image says how large a pixel is".into())
    }

    /// The transcripts of these genes, by their symbols, in that order.
    /// Goes through all transcripts of the run, which takes a second for a
    /// few million.
    pub fn transcripts(&self, genes: &[String]) -> Result<Vec<Transcripts>> {
        let um = self.pixel()?;
        let path = self.dir.join(format!("{TRANSCRIPTS}.parquet"));
        let e = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
        let open = || {
            let file = std::fs::File::open(&path).map_err(|x| e(&x))?;
            SerializedFileReader::new(file).map_err(|x| e(&x))
        };
        let groups = open()?.num_row_groups();
        let parts: Vec<Vec<Transcripts>> = (0..groups)
            .into_par_iter()
            .map(|g| {
                let file = open()?;
                let group = file.get_row_group(g).map_err(|x| e(&x))?;
                of_genes(&*group, genes, um).map_err(|x| e(&x))
            })
            .collect::<Result<_>>()?;
        let mut all: Vec<Transcripts> = genes
            .iter()
            .map(|g| Transcripts {
                gene: g.clone(),
                ..Default::default()
            })
            .collect();
        for part in parts {
            for (a, p) in all.iter_mut().zip(part) {
                a.points.extend(p.points);
                a.in_cells += p.in_cells;
                a.left_out += p.left_out;
            }
        }
        Ok(all)
    }

    /// The counts in [`MATRIX`]`.h5`.
    fn matrix_h5(&self) -> Result<Matrix> {
        let path = self.dir.join(format!("{MATRIX}.h5"));
        let bad = |what: &str| format!("{}: {what}", path.display());
        let e = |e: hdf5_reader::error::Error| bad(&e.to_string());
        let file = Hdf5File::open(&path).map_err(e)?;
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
        let ends: Vec<i64> = set("indptr")?
            .read_array()
            .map_err(e)?
            .iter()
            .copied()
            .collect();
        let (indices, data) = (set("indices")?, set("data")?);
        let n = data.num_elements().map_err(e)?;
        if ends.len() != barcodes.len() + 1
            || ends[0] != 0
            || !ends.is_sorted()
            || ends.last() != Some(&(n as i64))
            || indices.num_elements().map_err(e)? != n
        {
            return Err(bad("the counts do not fit the cells"));
        }
        let mut counts = vec![Vec::new(); ids.len()];
        let mut cell = 0;
        for start in (0..n).step_by(AT_ONCE as usize) {
            let some = SliceInfo {
                selections: vec![SliceInfoElem::Slice {
                    start,
                    end: (start + AT_ONCE).min(n),
                    step: 1,
                }],
            };
            let of = indices.read_slice::<i64>(&some).map_err(e)?;
            let how_many = data.read_slice::<i32>(&some).map_err(e)?;
            for (at, (f, n)) in (start as i64..).zip(of.iter().zip(how_many.iter())) {
                while ends[cell + 1] <= at {
                    cell += 1;
                }
                let of: &mut Vec<_> = usize::try_from(*f)
                    .ok()
                    .and_then(|f| counts.get_mut(f))
                    .ok_or_else(|| bad("a count is of no known feature"))?;
                if *n > 0 {
                    of.push((cell as u32, *n as u32));
                }
            }
        }
        let features = ids.into_iter().zip(names).zip(kinds);
        let features = features.map(|((i, n), k)| [i, n, k]).collect();
        Ok(Matrix {
            features,
            barcodes,
            counts,
        })
    }

    /// The same counts from the folder [`MATRIX`], as text.
    fn matrix_mtx(&self) -> Result<Matrix> {
        let dir = self.dir.join(MATRIX);
        let (at, lists) = (dir.join(MTX), ["features.tsv.gz", "barcodes.tsv.gz"]);
        let [features, barcodes] = lists.map(|n| Lines::open(&dir.join(n))?.all());
        let features: Vec<[String; 3]> = features?
            .iter()
            .map(|l| {
                let mut f = l.split('\t').map(str::to_owned);
                std::array::from_fn(|_| f.next().unwrap_or_default())
            })
            .collect();
        let barcodes = barcodes?;
        let mut counts = vec![Vec::new(); features.len()];
        let mut lines = Lines::open(&at)?;
        let bad = |what: &str| format!("{}: {what}", at.display());
        // First how many of each there are, then a line for each count.
        let (mut sized, mut left) = (false, 0);
        while let Some(line) = lines.next()? {
            if line.starts_with('%') {
                continue;
            }
            let mut n = line.split_ascii_whitespace().map(str::parse::<usize>);
            let (Some(Ok(f)), Some(Ok(b)), Some(Ok(n))) = (n.next(), n.next(), n.next()) else {
                return Err(bad("a line is not three whole numbers"));
            };
            if !sized {
                if (f, b) != (features.len(), barcodes.len()) {
                    return Err(bad("the counts do not fit the cells"));
                }
                (sized, left) = (true, n);
                continue;
            }
            let of = f.checked_sub(1).and_then(|f| counts.get_mut(f));
            let (Some(of), 1..) = (of, b) else {
                return Err(bad("a count is of no known feature"));
            };
            if b > barcodes.len() {
                return Err(bad("a count is of no known cell"));
            }
            left = usize::checked_sub(left, 1).ok_or_else(|| bad("there are too many counts"))?;
            if n > 0 {
                of.push((b as u32 - 1, n as u32));
            }
        }
        if !sized || left > 0 {
            return Err(bad("it is cut short"));
        }
        counts.iter_mut().for_each(|c| c.sort_unstable());
        Ok(Matrix {
            features,
            barcodes,
            counts,
        })
    }

    /// What `read` makes of each part of the table of transcripts.
    fn of_transcripts<T: Send>(
        &self,
        columns: &[&str],
        read: impl Fn(&mut Table) -> Result<T> + Sync,
    ) -> Result<Vec<T>> {
        let path = table_file(&self.dir, TRANSCRIPTS).ok_or_else(|| {
            format!(
                "{} has neither {MATRIX}.h5 nor {TRANSCRIPTS}.parquet, so there are no counts",
                self.dir.display()
            )
        })?;
        if path.extension().is_some_and(|e| e == "gz") {
            return Ok(vec![read(&mut Table::open(&path, columns, None)?)?]);
        }
        (0..Parquet::groups(&path)?)
            .into_par_iter()
            .map(|g| read(&mut Table::open(&path, columns, Some(g))?))
            .collect()
    }

    /// The cells that the transcripts are in, each in the middle of its own.
    fn rows_of_transcripts(&self) -> Result<Vec<Row>> {
        let columns = ["cell_id", "x_location", "y_location", "qv"];
        let parts = self.of_transcripts(&columns, |t| {
            let [cell, x, y, quality] = columns.map(|c| t.column(c));
            let (cell, x, y, quality) = (cell?, x?, y?, quality?);
            let mut part: HashMap<String, [f64; 3]> = HashMap::new();
            while t.next()? {
                let at = [t.number(x), t.number(y)];
                let sure = t.number(quality) >= QUALITY && at.iter().all(|v| v.is_finite());
                let name = t.text(cell);
                if !sure || matches!(&*name, "" | "-1" | "UNASSIGNED") {
                    continue;
                }
                if !part.contains_key(&*name) {
                    part.insert(name.clone().into_owned(), [0.0; 3]);
                }
                let sum = part.get_mut(&*name).expect("just put");
                for (sum, v) in sum.iter_mut().zip([at[0], at[1], 1.0]) {
                    *sum += f64::from(v);
                }
            }
            Ok(part)
        })?;
        let mut all: HashMap<String, [f64; 3]> = HashMap::new();
        for (name, sums) in parts.into_iter().flatten() {
            let to = all.entry(name).or_default();
            to.iter_mut().zip(sums).for_each(|(to, v)| *to += v);
        }
        let row = |(name, [x, y, n]): (String, [f64; 3])| Row {
            name,
            centre: [(x / n) as f32, (y / n) as f32],
            values: [f32::NAN, f32::NAN, n as f32, f32::NAN],
        };
        let mut rows: Vec<Row> = all.into_iter().map(row).collect();
        rows.sort_unstable_by(|a, b| a.name.cmp(&b.name));
        Ok(rows)
    }

    /// The counts of the cells `names`, from the single transcripts: those
    /// of good quality that the Xenium software put in a cell.
    fn count(&self, names: &[String]) -> Result<Matrix> {
        let place: HashMap<&str, u32> = names.iter().map(String::as_str).zip(0..).collect();
        let columns = ["feature_name", "cell_id", "qv"];
        type Counted = HashMap<String, HashMap<u32, u32>>;
        let parts: Vec<Counted> = self.of_transcripts(&columns, |t| {
            let [gene, cell, quality] = columns.map(|c| t.column(c));
            let (gene, cell, quality) = (gene?, cell?, quality?);
            let mut part = Counted::new();
            while t.next()? {
                if t.number(quality) < QUALITY {
                    continue;
                }
                let Some(&c) = place.get(&*t.text(cell)) else {
                    continue;
                };
                let gene = t.text(gene);
                if !part.contains_key(&*gene) {
                    part.insert(gene.clone().into_owned(), HashMap::new());
                }
                *part
                    .get_mut(&*gene)
                    .expect("just put")
                    .entry(c)
                    .or_default() += 1;
            }
            Ok(part)
        })?;
        let mut all: std::collections::BTreeMap<String, HashMap<u32, u32>> = Default::default();
        for (gene, cells) in parts.into_iter().flatten() {
            let to = all.entry(gene).or_default();
            for (c, n) in cells {
                *to.entry(c).or_default() += n;
            }
        }
        let (mut features, mut counts) = (Vec::new(), Vec::new());
        for (gene, cells) in all {
            let mut cells: Vec<_> = cells.into_iter().collect();
            cells.sort_unstable();
            features.push([gene.clone(), gene.clone(), kind(&gene).to_owned()]);
            counts.push(cells);
        }
        Ok(Matrix {
            features,
            barcodes: names.to_vec(),
            counts,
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

    /// Put the cells on the slide, in place of those of an earlier import.
    /// Returns how many there are now.
    pub fn add_to(self, dets: &mut Detections, time: &str) -> usize {
        dets.remove_where(|d, _| d.parent.as_deref() == Some(TAG));
        dets.runs.retain(|r| r["catalogLayer"] != TAG);
        let n = self.cells.len();
        dets.append(&self.columns, self.cells);
        let ids = dets.items()[dets.len() - n..].iter().map(|d| d.id);
        let genes = Genes::new(self.features, ids.collect(), self.names, |f| {
            self.counts[f].iter().copied()
        });
        let mut run = self.run;
        run["genes"] = json!(genes.fingerprint());
        run["time"] = json!(time);
        run["cells"] = json!(n);
        dets.runs.push(run);
        dets.set_genes(Arc::new(genes));
        n
    }

    /// Re-attach only the gene counts to Xenium cells that are already on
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
                "the cells on this slide ({}) do not match the {} cells in this Xenium run one-to-one, so the gene counts were not restored (your cell classes and measurements were kept). To replace the cells instead, run again with again: true",
                existing.len(),
                self.cells.len()
            ));
        }
        let ids: Vec<u64> = existing.iter().map(|(id, _)| *id).collect();
        let n = ids.len();
        let genes = Genes::new(self.features, ids, self.names, |f| {
            self.counts[f].iter().copied()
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

/// A column of a Parquet file, read some rows at a time.
struct Column<T: DataType> {
    reader: ColumnReaderImpl<T>,
    values: Vec<T::T>,
    /// For each row, whether it has a value; empty when all have.
    there: Vec<i16>,
}

impl<T: DataType> Column<T> {
    fn new(reader: ColumnReaderImpl<T>) -> Self {
        Self {
            reader,
            values: Vec::with_capacity(ROWS),
            there: Vec::new(),
        }
    }

    /// Read the next rows; how many there are.
    fn read(&mut self) -> Result<usize> {
        self.values.clear();
        self.there.clear();
        let (mut rows, mut found) = (0, 0);
        // A call can stop early, at the end of a page.
        while rows < ROWS {
            let there = Some(&mut self.there);
            let some = self
                .reader
                .read_records(ROWS - rows, there, None, &mut self.values)
                .map_err(|e| e.to_string())?;
            if some.0 == 0 {
                break;
            }
            rows += some.0;
            found += some.1;
        }
        // Places are kept only where a value is missing.
        if found == rows {
            self.there.clear();
        } else if self.there.len() != rows {
            return Err("a column is not one value for each transcript".into());
        }
        Ok(rows)
    }

    /// The values of the rows last read, with none where one is missing.
    fn rows(&self) -> impl Iterator<Item = Option<&T::T>> {
        let mut values = self.values.iter();
        let n = self.there.len().max(self.values.len());
        (0..n).map(move |i| match self.there.get(i) {
            Some(0) => None,
            _ => values.next(),
        })
    }
}

/// The transcripts of `genes` in a part of the file; the reason why not, if
/// it can't be read.
fn of_genes(group: &dyn RowGroupReader, genes: &[String], um: f32) -> Result<Vec<Transcripts>> {
    let schema = group.metadata().schema_descr();
    let column = |name: &str| {
        let at = (0..schema.num_columns()).find(|&c| schema.column(c).name() == name);
        let at = at.ok_or_else(|| format!("there is no column {name}"))?;
        group.get_column_reader(at).map_err(|e| e.to_string())
    };
    let text = |name: &str| match column(name)? {
        ColumnReader::ByteArrayColumnReader(r) => Ok(Column::new(r)),
        _ => Err(format!("{name} is not text")),
    };
    let decimal = |name: &str| match column(name)? {
        ColumnReader::FloatColumnReader(r) => Ok(Column::new(r)),
        _ => Err(format!("{name} is not a decimal number")),
    };
    let mut gene = text("feature_name")?;
    // Version 1 numbered the cells, with -1 for a transcript outside of any.
    let mut cell = match column("cell_id")? {
        ColumnReader::ByteArrayColumnReader(r) => Ok(Column::new(r)),
        ColumnReader::Int32ColumnReader(r) => Err(Column::new(r)),
        _ => return Err("cell_id is neither text nor a number".into()),
    };
    let (mut x, mut y) = (decimal("x_location")?, decimal("y_location")?);
    let mut quality = decimal("qv")?;
    let which: HashMap<&[u8], usize> = genes.iter().map(|g| g.as_bytes()).zip(0..).collect();
    let mut all = vec![Transcripts::default(); genes.len()];
    loop {
        let n = gene.read()?;
        let cells = match &mut cell {
            Ok(c) => c.read()?,
            Err(c) => c.read()?,
        };
        if [cells, x.read()?, y.read()?, quality.read()?] != [n; 4] {
            return Err("its columns are not equally long".into());
        }
        if n == 0 {
            return Ok(all);
        }
        let places = x.rows().zip(y.rows()).zip(quality.rows());
        let none = |c: &ByteArray| c.data().is_empty() || c.data() == b"UNASSIGNED";
        let inside: Box<dyn Iterator<Item = bool>> = match &cell {
            Ok(c) => Box::new(c.rows().map(|c| !c.is_none_or(none))),
            Err(c) => Box::new(c.rows().map(|c| c.is_some_and(|c| *c >= 0))),
        };
        for ((gene, inside), ((x, y), q)) in gene.rows().zip(inside).zip(places) {
            let Some(&g) = gene.and_then(|g| which.get(g.data())) else {
                continue;
            };
            let (Some(&x), Some(&y), Some(&q)) = (x, y, q) else {
                continue;
            };
            let to = &mut all[g];
            if q < QUALITY {
                to.left_out += 1;
            } else if x.is_finite() && y.is_finite() {
                to.points.push([x / um, y / um]);
                to.in_cells += usize::from(inside);
            }
        }
    }
}

const MTX: &str = "matrix.mtx.gz";

/// What a feature is, as [`MATRIX`] would say it, from its name.
fn kind(name: &str) -> &'static str {
    const NOT_GENES: [(&str, &str); 7] = [
        ("NegControlProbe_", "Negative Control Probe"),
        ("NegControlCodeword_", "Negative Control Codeword"),
        ("antisense_", "Negative Control Probe"),
        ("BLANK_", "Blank Codeword"),
        ("UnassignedCodeword_", "Unassigned Codeword"),
        ("DeprecatedCodeword_", "Deprecated Codeword"),
        ("Intergenic_Region_", "Genomic Control"),
    ];
    let is = |n: &&(&str, &str)| name.starts_with(n.0);
    NOT_GENES.iter().find(is).map_or("Gene Expression", |n| n.1)
}

/// A cell as its table has it.
struct Row {
    name: String,
    /// In micrometres.
    centre: [f32; 2],
    /// In the order of [`Cells::columns`].
    values: [f32; 4],
}

impl Row {
    /// What the outlines alone say of the cells.
    fn of_outlines(outlines: &HashMap<String, Vec<[f32; 2]>>, um: f32) -> Vec<Self> {
        let mut rows: Vec<Self> = outlines
            .iter()
            .map(|(name, ring)| {
                let area = patina_core::detection::ring_area(ring) as f32 * um * um;
                Self {
                    name: name.clone(),
                    centre: [f32::NAN; 2],
                    values: [area, f32::NAN, f32::NAN, f32::NAN],
                }
            })
            .collect();
        rows.sort_unstable_by(|a, b| a.name.cmp(&b.name));
        rows
    }

    /// A circle of `area` in µm² around the cell's centre, in pixels.
    fn circle(&self, area: f32, um: f32) -> Option<Vec<[f32; 2]>> {
        const CORNERS: usize = 16;
        let turn = std::f32::consts::TAU / CORNERS as f32;
        // Of the many-sided figure that is drawn, not of the circle round it.
        let r = (2.0 * area / (CORNERS as f32 * turn.sin())).sqrt();
        let [x, y] = self.centre;
        let drawn = r > 0.0 && [r, x, y].iter().all(|v| v.is_finite());
        drawn.then(|| {
            let at = |i: usize| (i as f32 * turn).sin_cos();
            let point = |(sin, cos): (f32, f32)| [(x + r * cos) / um, (y + r * sin) / um];
            (0..CORNERS).map(at).map(point).collect()
        })
    }
}

/// The lines of a gzipped text.
struct Lines {
    path: PathBuf,
    from: BufReader<flate2::read::MultiGzDecoder<BufReader<std::fs::File>>>,
    line: String,
}

impl Lines {
    fn open(path: &Path) -> Result<Self> {
        let file = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let unzipped = flate2::read::MultiGzDecoder::new(BufReader::new(file));
        Ok(Self {
            path: path.to_owned(),
            from: BufReader::with_capacity(1 << 16, unzipped),
            line: String::new(),
        })
    }

    fn next(&mut self) -> Result<Option<&str>> {
        self.line.clear();
        let n = self.from.read_line(&mut self.line);
        let n = n.map_err(|e| format!("{}: {e}", self.path.display()))?;
        Ok((n > 0).then(|| self.line.trim_end_matches(['\r', '\n'])))
    }

    fn all(mut self) -> Result<Vec<String>> {
        let mut all = Vec::new();
        while let Some(l) = self.next()? {
            all.push(l.to_owned());
        }
        Ok(all)
    }
}

/// A table, row by row.
struct Table {
    path: PathBuf,
    head: Vec<String>,
    from: Rows,
}

enum Rows {
    /// Its lines, and the row that was read.
    Csv(Box<Lines>, Vec<String>),
    Parquet(Box<Parquet>),
}

impl Table {
    /// Open a table for its `columns`, or as many of them as it has. Of a
    /// Parquet file it can be the rows of one group.
    fn open(path: &Path, columns: &[&str], group: Option<usize>) -> Result<Self> {
        if path.extension().is_some_and(|e| e == "parquet") {
            let p = Parquet::open(path, columns, group)?;
            return Ok(Self {
                path: path.to_owned(),
                head: p.names.clone(),
                from: Rows::Parquet(Box::new(p)),
            });
        }
        let mut t = Self {
            path: path.to_owned(),
            head: Vec::new(),
            from: Rows::Csv(Box::new(Lines::open(path)?), Vec::new()),
        };
        t.next_line()?;
        if let Rows::Csv(_, row) = &mut t.from {
            t.head = std::mem::take(row);
        }
        Ok(t)
    }

    fn bad(&self, what: impl std::fmt::Display) -> String {
        format!("{}: {what}", self.path.display())
    }

    fn column(&self, name: &str) -> Result<usize> {
        let at = self.head.iter().position(|c| c == name);
        at.ok_or_else(|| self.bad(format_args!("there is no column {name}")))
    }

    /// Go to the next row; false at the end.
    fn next(&mut self) -> Result<bool> {
        if let Rows::Parquet(p) = &mut self.from {
            let more = p.next();
            return more.map_err(|e| self.bad(e));
        }
        let more = self.next_line()?;
        match &self.from {
            Rows::Csv(_, row) if more && row.len() != self.head.len() => {
                Err(self.bad("a row is cut short"))
            }
            _ => Ok(more),
        }
    }

    fn next_line(&mut self) -> Result<bool> {
        let Rows::Csv(lines, row) = &mut self.from else {
            return Ok(false);
        };
        let Some(line) = lines.next()? else {
            return Ok(false);
        };
        let mut at = 0;
        let mut quoted = false;
        row.iter_mut().for_each(String::clear);
        for c in line.chars() {
            if row.len() <= at {
                row.push(String::new());
            }
            match c {
                '"' => quoted = !quoted,
                ',' if !quoted => at += 1,
                c => row[at].push(c),
            }
        }
        row.resize(at + 1, String::new());
        Ok(true)
    }

    fn text(&self, column: usize) -> Cow<'_, str> {
        match &self.from {
            Rows::Csv(_, row) => Cow::Borrowed(&row[column]),
            Rows::Parquet(p) => match &p.read[column] {
                Values::Text(v) => String::from_utf8_lossy(v[p.row].data()),
                Values::Whole(v) => Cow::Owned(v[p.row].map_or(String::new(), |v| v.to_string())),
                Values::Decimal(v) => Cow::Owned(v[p.row].to_string()),
            },
        }
    }

    fn number(&self, column: usize) -> f32 {
        match &self.from {
            Rows::Csv(_, row) => row[column].parse().unwrap_or(f32::NAN),
            Rows::Parquet(p) => match &p.read[column] {
                Values::Text(_) => self.text(column).parse().unwrap_or(f32::NAN),
                Values::Whole(v) => v[p.row].map_or(f32::NAN, |v| v as f32),
                Values::Decimal(v) => v[p.row],
            },
        }
    }
}

/// A Parquet file, some rows at a time.
struct Parquet {
    file: SerializedFileReader<std::fs::File>,
    names: Vec<String>,
    /// The groups of rows still to read.
    groups: std::ops::Range<usize>,
    /// The columns of the group being read.
    columns: Vec<AnyColumn>,
    /// The rows last read, and which of them is next.
    read: Vec<Values>,
    row: usize,
    rows: usize,
}

/// A column of whichever kind it turned out to be.
enum AnyColumn {
    Text(Column<ByteArrayType>),
    Int32(Column<Int32Type>),
    Int64(Column<Int64Type>),
    Float(Column<FloatType>),
    Double(Column<DoubleType>),
}

enum Values {
    /// Empty where one is missing.
    Text(Vec<ByteArray>),
    Whole(Vec<Option<i64>>),
    /// Not a number where one is missing.
    Decimal(Vec<f32>),
}

impl AnyColumn {
    fn read(&mut self) -> Result<Values> {
        fn all<T: DataType, V>(
            c: &mut Column<T>,
            to: impl Fn(Option<&T::T>) -> V,
        ) -> Result<Vec<V>> {
            c.read()?;
            Ok(c.rows().map(to).collect())
        }
        let nan = f32::NAN;
        Ok(match self {
            Self::Text(c) => Values::Text(all(c, |v| v.cloned().unwrap_or_default())?),
            Self::Int32(c) => Values::Whole(all(c, |v| v.map(|v| i64::from(*v)))?),
            Self::Int64(c) => Values::Whole(all(c, |v| v.copied())?),
            Self::Float(c) => Values::Decimal(all(c, |v| v.copied().unwrap_or(nan))?),
            Self::Double(c) => Values::Decimal(all(c, |v| v.map_or(nan, |v| *v as f32))?),
        })
    }
}

impl Values {
    fn len(&self) -> usize {
        match self {
            Self::Text(v) => v.len(),
            Self::Whole(v) => v.len(),
            Self::Decimal(v) => v.len(),
        }
    }
}

impl Parquet {
    fn file(path: &Path) -> Result<SerializedFileReader<std::fs::File>> {
        let file = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
        SerializedFileReader::new(file).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// How many groups of rows the file has.
    fn groups(path: &Path) -> Result<usize> {
        Ok(Self::file(path)?.num_row_groups())
    }

    fn open(path: &Path, columns: &[&str], group: Option<usize>) -> Result<Self> {
        let file = Self::file(path)?;
        let schema = file.metadata().file_metadata().schema_descr();
        let there = |c: &&&str| schema.columns().iter().any(|s| s.name() == **c);
        let names = columns.iter().filter(there).map(|c| (*c).to_owned());
        Ok(Self {
            names: names.collect(),
            groups: group.map_or(0..file.num_row_groups(), |g| g..g + 1),
            file,
            columns: Vec::new(),
            read: Vec::new(),
            row: 0,
            rows: 0,
        })
    }

    fn next(&mut self) -> Result<bool> {
        self.row += 1;
        while self.row >= self.rows {
            self.row = 0;
            let read = self.columns.iter_mut().map(AnyColumn::read);
            self.read = read.collect::<Result<_>>()?;
            self.rows = self.read.first().map_or(0, Values::len);
            if self.read.iter().any(|v| v.len() != self.rows) {
                return Err("its columns are not equally long".into());
            }
            if self.rows > 0 {
                break;
            }
            let Some(g) = self.groups.next() else {
                return Ok(false);
            };
            let e = |e: parquet::errors::ParquetError| e.to_string();
            let group = self.file.get_row_group(g).map_err(e)?;
            let schema = group.metadata().schema_descr();
            let column = |name: &String| {
                let at = (0..schema.num_columns()).find(|&c| schema.column(c).name() == name);
                let at = at.ok_or_else(|| format!("there is no column {name}"))?;
                Ok(match group.get_column_reader(at).map_err(e)? {
                    ColumnReader::ByteArrayColumnReader(r) => AnyColumn::Text(Column::new(r)),
                    ColumnReader::Int32ColumnReader(r) => AnyColumn::Int32(Column::new(r)),
                    ColumnReader::Int64ColumnReader(r) => AnyColumn::Int64(Column::new(r)),
                    ColumnReader::FloatColumnReader(r) => AnyColumn::Float(Column::new(r)),
                    ColumnReader::DoubleColumnReader(r) => AnyColumn::Double(Column::new(r)),
                    _ => return Err(format!("{name} is neither text nor a number")),
                })
            };
            self.columns = self.names.iter().map(column).collect::<Result<_>>()?;
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn gz(path: PathBuf, text: &str) {
        let f = std::fs::File::create(path).unwrap();
        let mut w = flate2::write::GzEncoder::new(f, flate2::Compression::fast());
        w.write_all(text.as_bytes()).unwrap();
        w.finish().unwrap();
    }

    /// The tables of a run of three cells: one with two nuclei, one with
    /// none, one with no outline.
    fn run(dir: &Path) {
        let about = r#"{"pixel_size": 0.5, "panel_name": "Lung", "run_name": "Jane Doe",
            "analysis_sw_version": "xenium-2.0.0.10",
            "images": {"morphology_focus_filepath": "../elsewhere.ome.tif"}}"#;
        std::fs::write(dir.join(EXPERIMENT), about).unwrap();
        gz(
            dir.join("cells.csv.gz"),
            "\"cell_id\",\"transcript_counts\",\"control_probe_counts\",\"control_codeword_counts\",\"cell_area\",\"nucleus_area\",\"segmentation_method\"\n\
             \"a-1\",3,1,0,100,25,\"By stain, and more\"\n\"b-1\",0,0,0,50,NaN,\"x\"\n\"c-1\",9,0,0,1,1,\"x\"\n",
        );
        let ring = |id: &str, x: f32, side: f32, label: u32| {
            [
                [x, 0.0],
                [x + side, 0.0],
                [x + side, side],
                [x, side],
                [x, 0.0],
            ]
            .map(|[x, y]| format!("\"{id}\",{x},{y},{label}\n"))
            .concat()
        };
        let head = "\"cell_id\",\"vertex_x\",\"vertex_y\",\"label_id\"\n";
        let text = [head, &ring("a-1", 0.0, 10.0, 1), &ring("b-1", 20.0, 5.0, 2)].concat();
        gz(dir.join("cell_boundaries.csv.gz"), &text);
        let text = [head, &ring("a-1", 1.0, 2.0, 1), &ring("a-1", 4.0, 5.0, 3)].concat();
        gz(dir.join("nucleus_boundaries.csv.gz"), &text);
    }

    #[test]
    fn a_run_is_found_from_its_folder_and_from_its_image() {
        let t = tempfile::tempdir().unwrap();
        run(t.path());
        let focus = t.path().join("morphology_focus");
        std::fs::create_dir(&focus).unwrap();
        let image = focus.join("ch0000_dapi.ome.tif");
        std::fs::write(&image, "").unwrap();
        for p in [t.path(), &image] {
            assert_eq!(Folder::around(p).unwrap().dir(), t.path());
        }
        assert!(Folder::around(Path::new("/nowhere/at/all")).is_none());
        // A path that leads out of the folder is not followed.
        assert_eq!(Folder::open(t.path()).unwrap().image().unwrap(), image);
    }

    #[test]
    fn outlines_are_in_pixels_and_the_largest_nucleus_counts() {
        let t = tempfile::tempdir().unwrap();
        run(t.path());
        let f = Folder::open(t.path()).unwrap();
        let cells = f.outlines(OUTLINES, 0.5).unwrap();
        assert_eq!(cells["a-1"], [[0., 0.], [20., 0.], [20., 20.], [0., 20.]]);
        let nuclei = f.outlines(NUCLEI, 0.5).unwrap();
        assert_eq!(nuclei["a-1"][0], [8.0, 0.0]);
        assert!(!nuclei.contains_key("b-1"));
        let e = f.read().err().unwrap();
        assert!(e.contains("no counts"), "{e}");
    }

    /// The fixture's files, but for those named, in a folder of their own.
    fn without(names: &[&str]) -> tempfile::TempDir {
        let t = tempfile::tempdir().unwrap();
        let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/xenium-run");
        for f in std::fs::read_dir(&from).unwrap().flatten() {
            let name = f.file_name().into_string().unwrap();
            if f.path().is_file() && !names.contains(&&*name) {
                std::fs::copy(f.path(), t.path().join(name)).unwrap();
            }
        }
        let image = from.join("morphology_focus/morphology_focus_0000.ome.tif");
        std::fs::copy(image, t.path().join("morphology.ome.tif")).unwrap();
        t
    }

    /// A cell's name, the middle of its outline, and its counts of EPCAM and
    /// PTPRC.
    type Cell = (String, [f32; 2], f32, f32);

    fn cells_of(dir: &Path) -> (Detections, Vec<Cell>) {
        let mut f = Folder::open(dir).unwrap();
        f.set_pixel(Some(0.25));
        let mut d = Detections::new();
        let cells = f.read().unwrap();
        let names = cells.names.clone();
        cells.add_to(&mut d, "then");
        let g = d.genes().unwrap().clone();
        let mut of = |gene: &str| {
            let c = d.show_gene(g.find(gene).unwrap()).unwrap();
            let c = d.column_index(&c).unwrap();
            (0..d.len()).map(|i| d.value(i, c)).collect::<Vec<_>>()
        };
        let (a, b) = (of("EPCAM"), of("PTPRC"));
        let mut all: Vec<_> = (names.into_iter().enumerate())
            .map(|(i, n)| (n, d.centroid(i).map(f32::round), a[i], b[i]))
            .collect();
        all.sort_by(|a, b| a.0.cmp(&b.0));
        (d, all)
    }

    /// Studies publish some of a run's files, under GEO's rules without
    /// `experiment.xenium`. What is missing is found another way.
    #[test]
    fn a_run_opens_without_some_of_its_files() {
        let (_, all) = cells_of(without(&[]).path());
        assert_eq!(all[0], ("aaaaaaaa-1".into(), [100., 100.], 12., 0.));

        let t = without(&[EXPERIMENT, "cell_feature_matrix.h5"]);
        assert!(is_run(t.path()));
        let f = Folder::open(t.path()).unwrap();
        assert!(f.image().unwrap().ends_with("morphology.ome.tif"));
        assert!(f.read().err().unwrap().contains("how large a pixel"));
        // The counts are those of the transcripts of good quality.
        let (d, counted) = cells_of(t.path());
        assert_eq!(counted, all);
        assert!(d.runs[0].to_string().contains("so Patina counted"));
        assert!(!d.genes().unwrap().features().iter().all(|f| f.is_gene()));

        // The counts as text, with the cells in an order of their own.
        let m = t.path().join(MATRIX);
        std::fs::create_dir(&m).unwrap();
        gz(
            m.join("features.tsv.gz"),
            "E1\tEPCAM\tGene Expression\nE2\tPTPRC\tGene Expression\n",
        );
        gz(
            m.join("barcodes.tsv.gz"),
            "aaaaaaac-1\naaaaaaab-1\naaaaaaaa-1\naaaaaaad-1\n",
        );
        let head = "%%MatrixMarket matrix coordinate integer general\n%\n2 4 3\n";
        gz(m.join(MTX), &format!("{head}1 1 3\n2 2 5\n1 3 12\n"));
        assert_eq!(cells_of(t.path()).1, all);
        gz(m.join(MTX), &format!("{head}1 1 3\n"));
        assert!(Folder::open(t.path()).unwrap().matrix_mtx().is_err());

        // Without outlines, circles of the same area in the same places.
        let t = without(&["cell_boundaries.csv.gz", "nucleus_boundaries.csv.gz"]);
        let (d, circles) = cells_of(t.path());
        assert_eq!(circles, all);
        let ring = &d.items()[0].nucleus;
        let area = patina_core::detection::ring_area(ring) as f32;
        assert!((area - 6400.0).abs() < 1.0, "{area}");
        assert!(d.runs[0].to_string().contains("drawn as a circle"));

        // Outlines and transcripts alone.
        let t = without(&["cells.csv.gz", "cell_feature_matrix.h5"]);
        let (d, bare) = cells_of(t.path());
        assert_eq!(bare, all);
        let area = d.column_index("Cell: Area µm^2").unwrap();
        assert_eq!(d.value(0, area), 400.0);

        // Transcripts alone: spots where they are, with the same counts.
        let t = without(&[
            "cells.csv.gz",
            "cell_boundaries.csv.gz",
            "nucleus_boundaries.csv.gz",
            "cell_feature_matrix.h5",
        ]);
        let (d, spots) = cells_of(t.path());
        // A cell without a transcript can't be found this way.
        let cells: Vec<_> = all.iter().filter(|c| c.2 + c.3 > 0.0).collect();
        assert_eq!(spots.len(), cells.len());
        let area = d.column_index("Cell: Area µm^2").unwrap();
        assert!(d.value(0, area).is_nan());
        assert!(d.runs[0].to_string().contains("drawn as a spot"));
        // They lie in their cells, which are 80 pixels wide here.
        for (spot, cell) in spots.iter().zip(cells) {
            assert_eq!((&spot.0, spot.2, spot.3), (&cell.0, cell.2, cell.3));
            assert!((0..2).all(|i| (spot.1[i] - cell.1[i]).abs() < 40.0));
        }
    }

    /// Version 1 numbered the cells, and Parquet files are written by many
    /// programs with columns of many kinds.
    #[test]
    fn tables_are_read_from_parquet_too() {
        use parquet::file::writer::SerializedFileWriter;
        let t = tempfile::tempdir().unwrap();
        let path = t.path().join("cells.parquet");
        let schema = "message m { required int64 cell_id; optional double cell_area; }";
        let schema = parquet::schema::parser::parse_message_type(schema).unwrap();
        let file = std::fs::File::create(&path).unwrap();
        let mut w = SerializedFileWriter::new(file, Arc::new(schema), Default::default()).unwrap();
        for ids in [[1i64, 2], [3, 4]] {
            let mut g = w.next_row_group().unwrap();
            let mut c = g.next_column().unwrap().unwrap();
            let ids = c.typed::<Int64Type>().write_batch(&ids, None, None);
            assert_eq!(ids.unwrap(), 2);
            c.close().unwrap();
            let mut c = g.next_column().unwrap().unwrap();
            let area = c.typed::<DoubleType>();
            area.write_batch(&[7.5], Some(&[0, 1]), None).unwrap();
            c.close().unwrap();
            g.close().unwrap();
        }
        w.close().unwrap();
        let read = |group| {
            let mut t = Table::open(&path, &["cell_area", "nothing", "cell_id"], group).unwrap();
            assert!(t.column("nothing").is_err());
            let (id, area) = (t.column("cell_id").unwrap(), t.column("cell_area").unwrap());
            let mut all = Vec::new();
            while t.next().unwrap() {
                all.push((t.text(id).into_owned(), t.number(area)));
            }
            all
        };
        let all = read(None);
        assert_eq!(all.len(), 4);
        assert!(all[0].1.is_nan());
        assert_eq!(all[3], ("4".into(), 7.5));
        assert_eq!(read(Some(1))[1], all[3]);
    }

    /// The made-up run of `scripts/make-xenium-fixture.py`, whose matrix has
    /// the cells in another order than the table.
    #[test]
    fn every_cell_gets_its_own_counts() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/xenium-run");
        let mut d = Detections::new();
        let read = || Folder::open(&dir).unwrap().read().unwrap();
        assert_eq!(read().add_to(&mut d, "then"), 4);
        let g = d.genes().unwrap().clone();
        assert_eq!(g.features().len(), 3);
        assert_eq!(g.features()[0].total, 15);
        assert!(!g.features()[2].is_gene());
        let counts = |d: &mut Detections, name: &str| -> Vec<f32> {
            let c = d.show_gene(g.find(name).unwrap()).unwrap();
            let c = d.column_index(&c).unwrap();
            (0..d.len()).map(|i| d.value(i, c)).collect()
        };
        assert_eq!(counts(&mut d, "EPCAM"), [12., 0., 3., 0.]);
        assert_eq!(counts(&mut d, "PTPRC"), [0., 5., 0., 0.]);
        // Places are in pixels, and a cell without a nucleus is one outline.
        assert_eq!(d.centroid(1), [300., 100.]);
        assert_eq!(d.bounds(3), [260., 260., 340., 340.]);
        assert!(d.items()[2].is_cell() && !d.items()[3].is_cell());
        let area = d.column_index("Nucleus: Area µm^2").unwrap();
        assert!(d.value(3, area).is_nan());
        // What a person called the run stays out of the project.
        assert!(!d.runs[0].to_string().contains("made up"));

        // Transcripts of the same run, in pixels too: those in a cell are
        // as many as it was given, and there are more outside of cells.
        let names = ["PTPRC", "EPCAM", "GAPDH"].map(str::to_owned);
        let t = Folder::open(&dir).unwrap().transcripts(&names).unwrap();
        let sums = t.iter().map(|t| (t.points.len(), t.in_cells, t.left_out));
        assert_eq!(
            sums.collect::<Vec<_>>(),
            [(5, 5, 0), (17, 15, 3), (0, 0, 0)]
        );
        assert_eq!(t[1].points[16], [200., 201.]);

        // Read again, they take the place of the first.
        read().add_to(&mut d, "now");
        assert_eq!((d.len(), d.runs.len()), (4, 1));
        assert!(d.genes().is_some());
    }

    #[test]
    fn attach_genes_to_preserves_classes_and_refuses_mismatch() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/xenium-run");
        let read = || Folder::open(&dir).unwrap().read().unwrap();
        let mut d = Detections::new();
        read().add_to(&mut d, "then");
        d.set_classes(vec![
            Some("Tumor".into()),
            Some("Tumor".into()),
            Some("Tumor".into()),
            None,
        ]);
        d.set_values(
            &["Custom score".to_owned()],
            &[
                (0, vec![1.0]),
                (1, vec![2.0]),
                (2, vec![3.0]),
                (3, vec![4.0]),
            ],
        );

        let mut without_genes = Detections::decode(&d.encode()).unwrap();
        assert!(without_genes.genes().is_none());
        assert_eq!(read().attach_genes_to(&mut without_genes).unwrap(), 4);
        assert!(without_genes.genes().is_some());
        assert_eq!(
            without_genes
                .items()
                .iter()
                .filter(|c| c.class.as_deref() == Some("Tumor"))
                .count(),
            3
        );
        let col = without_genes.column_index("Custom score").unwrap();
        assert_eq!(
            (0..4)
                .map(|i| without_genes.value(i, col))
                .collect::<Vec<_>>(),
            vec![1.0, 2.0, 3.0, 4.0]
        );

        let mut changed = Detections::decode(&without_genes.encode()).unwrap();
        let first_id = changed.items()[0].id;
        changed.remove_where(|c, _| c.id == first_id);
        let err = read().attach_genes_to(&mut changed).unwrap_err();
        assert!(err.contains("one-to-one"), "{err}");
        assert!(changed.genes().is_none());
        assert_eq!(changed.len(), 3);
    }
}
