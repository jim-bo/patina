//! The folder that a Xenium instrument (10x Genomics) writes for one region
//! of a slide: which image to open, the cells its software outlined, and how
//! many transcripts of each gene it counted in each cell.
//!
//! Read from `experiment.xenium` (what the run was), `cells.csv.gz`,
//! `cell_boundaries.csv.gz`, `nucleus_boundaries.csv.gz` and
//! `cell_feature_matrix.h5`, and single transcripts from
//! `transcripts.parquet`. Positions in them are micrometres from the
//! image's corner. Written after 10x's description of the files and checked
//! against its public example runs of versions 2 and 3.

use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use hdf5_reader::{Hdf5File, SliceInfo, SliceInfoElem};
use parquet::column::reader::{ColumnReader, ColumnReaderImpl};
use parquet::data_type::{ByteArray, DataType};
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

/// Whether `path` is the folder of a run.
pub fn is_run(path: &Path) -> bool {
    path.join(EXPERIMENT).is_file()
}

const TRANSCRIPTS: &str = "transcripts.parquet";
/// Transcripts are counted in cells from this quality score up, so these are
/// the ones shown too. 20 means a chance of 1 in 100 that it is not that gene.
pub const QUALITY: f32 = 20.0;
/// How many transcripts are read at once.
const ROWS: usize = 1 << 16;

/// The folder of a run.
#[derive(Debug, Clone)]
pub struct Folder {
    dir: PathBuf,
    about: Value,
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
        let dir = path
            .ancestors()
            .take(3)
            .find(|d| d.join(EXPERIMENT).is_file())?;
        Self::open(dir).ok()
    }

    pub fn open(dir: &Path) -> Result<Self> {
        let path = dir.join(EXPERIMENT);
        let text = std::fs::read_to_string(&path)
            .map_err(|e| format!("{} is not a Xenium run: {EXPERIMENT}: {e}", dir.display()))?;
        let about = serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(Self {
            dir: dir.to_owned(),
            about,
        })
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
        let mut found: Vec<PathBuf> = std::fs::read_dir(self.dir.join("morphology_focus"))
            .into_iter()
            .flatten()
            .filter_map(|e| Some(e.ok()?.path()))
            .filter(|p| p.to_string_lossy().ends_with(".ome.tif"))
            .collect();
        found.sort();
        let first = found.into_iter().next();
        first.ok_or_else(|| format!("{} has no morphology_focus image", self.dir.display()))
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

    fn table(&self, name: &str) -> Result<Table> {
        Table::open(&self.dir.join(name))
    }

    /// Outlines by cell, in pixels. Of a cell with several nuclei, the
    /// largest.
    fn outlines(&self, name: &str, um: f32) -> Result<HashMap<String, Vec<[f32; 2]>>> {
        let mut t = self.table(name)?;
        let [id, x, y] = ["cell_id", "vertex_x", "vertex_y"].map(|c| t.column(c));
        let (id, x, y) = (id?, x?, y?);
        let label = t.column("label_id").ok();
        let mut all: HashMap<String, Vec<[f32; 2]>> = HashMap::new();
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
        while let Some(row) = t.next()? {
            let of = label.map_or("", |l| row[l].as_str());
            if now.as_ref().is_none_or(|n| n.0 != row[id] || n.1 != of) {
                keep(now.replace((row[id].clone(), of.to_owned(), Vec::new())));
            }
            let point = [number(&row[x]) / um, number(&row[y]) / um];
            if !(point[0].is_finite() && point[1].is_finite()) {
                return Err(format!("{name}: an outline has a corner without a place"));
            }
            now.as_mut().expect("just set").2.push(point);
        }
        keep(now);
        Ok(all)
    }

    /// Read the cells and their counts. Takes seconds on a large run.
    pub fn read(&self) -> Result<Cells> {
        let um = self.pixel()?;
        let (mut outlines, (mut nuclei, counted)) = {
            let (a, b) = rayon::join(
                || self.outlines("cell_boundaries.csv.gz", um),
                || {
                    rayon::join(
                        || self.outlines("nucleus_boundaries.csv.gz", um),
                        || self.matrix(),
                    )
                },
            );
            (a?, (b.0?, b.1?))
        };
        let mut t = self.table("cells.csv.gz")?;
        let id = t.column("cell_id")?;
        let transcripts = t.column("transcript_counts")?;
        let areas = [t.column("cell_area").ok(), t.column("nucleus_area").ok()];
        let controls: Vec<usize> = ["control_probe_counts", "control_codeword_counts"]
            .iter()
            .filter_map(|c| t.column(c).ok())
            .collect();
        let columns = [
            "Cell: Area µm^2",
            "Nucleus: Area µm^2",
            "Transcripts",
            "Negative control counts",
        ];
        let (mut cells, mut names, mut without_outline) = (Vec::new(), Vec::new(), 0);
        while let Some(row) = t.next()? {
            let name = &row[id];
            let Some(cell) = outlines.remove(name) else {
                without_outline += 1;
                continue;
            };
            // Without a nucleus, the cell is one plain outline.
            let (nucleus, cell) = match nuclei.remove(name) {
                Some(n) => (n, cell),
                None => (cell, Vec::new()),
            };
            let [cell_area, nucleus_area] = areas.map(|c| c.map_or(f32::NAN, |c| number(&row[c])));
            let values = vec![
                cell_area,
                nucleus_area,
                number(&row[transcripts]),
                controls.iter().map(|&c| number(&row[c])).sum(),
            ];
            let d = Detection {
                nucleus,
                cell,
                parent: Some(TAG.into()),
                ..Default::default()
            };
            cells.push((d, values));
            names.push(name.clone());
        }
        // The matrix has an order of its own.
        let (features, barcodes, mut counts) = counted;
        let place: HashMap<&str, u32> = names.iter().map(String::as_str).zip(0..).collect();
        let place: Vec<Option<u32>> = barcodes
            .iter()
            .map(|b| place.get(b.as_str()).copied())
            .collect();
        let counted = place.iter().flatten().count();
        if counted == 0 && !cells.is_empty() {
            return Err(
                "cell_feature_matrix.h5 has counts of other cells than cells.csv.gz".into(),
            );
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
        // No names of the run or the region: people write cases in them.
        let run = json!({
            "catalogLayer": TAG,
            "model": "Xenium cells",
            "maker": maker,
            "method": format!("Cells outlined by the Xenium software, with the transcripts it counted in each. Panel: {panel}."),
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
        let um = self.about["pixel_size"].as_f64().unwrap_or_default() as f32;
        if um > 0.0 && um.is_finite() {
            return Ok(um);
        }
        Err(format!("{EXPERIMENT} does not say how large a pixel is"))
    }

    /// The transcripts of these genes, by their symbols, in that order.
    /// Goes through all transcripts of the run, which takes a second for a
    /// few million.
    pub fn transcripts(&self, genes: &[String]) -> Result<Vec<Transcripts>> {
        let um = self.pixel()?;
        let path = self.dir.join(TRANSCRIPTS);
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

    /// The features, the cells' names, and for each feature the cells (by
    /// their place in the matrix) that have any.
    #[allow(clippy::type_complexity)]
    fn matrix(&self) -> Result<(Vec<[String; 3]>, Vec<String>, Vec<Vec<(u32, u32)>>)> {
        let path = self.dir.join("cell_feature_matrix.h5");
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
        Ok((features, barcodes, counts))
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
    let (mut gene, mut cell) = (text("feature_name")?, text("cell_id")?);
    let (mut x, mut y) = (decimal("x_location")?, decimal("y_location")?);
    let mut quality = decimal("qv")?;
    let which: HashMap<&[u8], usize> = genes.iter().map(|g| g.as_bytes()).zip(0..).collect();
    let mut all = vec![Transcripts::default(); genes.len()];
    loop {
        let n = gene.read()?;
        if [cell.read()?, x.read()?, y.read()?, quality.read()?] != [n; 4] {
            return Err("its columns are not equally long".into());
        }
        if n == 0 {
            return Ok(all);
        }
        let places = x.rows().zip(y.rows()).zip(quality.rows());
        for ((gene, cell), ((x, y), q)) in gene.rows().zip(cell.rows()).zip(places) {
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
                let none = |c: &ByteArray| c.data().is_empty() || c.data() == b"UNASSIGNED";
                to.in_cells += usize::from(!cell.is_none_or(none));
            }
        }
    }
}

fn number(s: &str) -> f32 {
    s.parse().unwrap_or(f32::NAN)
}

/// A gzipped CSV file, row by row.
struct Table {
    path: PathBuf,
    lines: BufReader<flate2::read::MultiGzDecoder<BufReader<std::fs::File>>>,
    head: Vec<String>,
    row: Vec<String>,
    line: String,
}

impl Table {
    fn open(path: &Path) -> Result<Self> {
        let file = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let unzipped = flate2::read::MultiGzDecoder::new(BufReader::new(file));
        let mut t = Self {
            path: path.to_owned(),
            lines: BufReader::with_capacity(1 << 16, unzipped),
            head: Vec::new(),
            row: Vec::new(),
            line: String::new(),
        };
        t.read()?;
        t.head = std::mem::take(&mut t.row);
        Ok(t)
    }

    fn bad(&self, what: impl std::fmt::Display) -> String {
        format!("{}: {what}", self.path.display())
    }

    fn column(&self, name: &str) -> Result<usize> {
        let at = self.head.iter().position(|c| c == name);
        at.ok_or_else(|| self.bad(format_args!("there is no column {name}")))
    }

    /// Read a line into `row`; false at the end.
    fn read(&mut self) -> Result<bool> {
        self.line.clear();
        let n = self.lines.read_line(&mut self.line);
        if n.map_err(|e| self.bad(e))? == 0 {
            return Ok(false);
        }
        let mut at = 0;
        let mut quoted = false;
        self.row.iter_mut().for_each(String::clear);
        for c in self.line.trim_end_matches(['\r', '\n']).chars() {
            if self.row.len() <= at {
                self.row.push(String::new());
            }
            match c {
                '"' => quoted = !quoted,
                ',' if !quoted => at += 1,
                c => self.row[at].push(c),
            }
        }
        self.row.resize(at + 1, String::new());
        Ok(true)
    }

    fn next(&mut self) -> Result<Option<&[String]>> {
        if !self.read()? {
            return Ok(None);
        }
        if self.row.len() != self.head.len() {
            return Err(self.bad("a row is cut short"));
        }
        Ok(Some(&self.row))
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
        let cells = f.outlines("cell_boundaries.csv.gz", 0.5).unwrap();
        assert_eq!(cells["a-1"], [[0., 0.], [20., 0.], [20., 20.], [0., 20.]]);
        let nuclei = f.outlines("nucleus_boundaries.csv.gz", 0.5).unwrap();
        assert_eq!(nuclei["a-1"][0], [8.0, 0.0]);
        assert!(!nuclei.contains_key("b-1"));
        let e = f.read().err().unwrap();
        assert!(e.contains("cell_feature_matrix.h5"), "{e}");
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
}
