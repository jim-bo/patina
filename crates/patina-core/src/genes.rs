//! Gene counts of cells, as spatial transcriptomics gives them: for each
//! cell, how many transcripts of each gene were found in it.
//!
//! There are hundreds to thousands of genes and most cells have none of
//! most of them, so [`Genes`] keeps the counts that are not zero, gene by
//! gene, in two bytes or so each. Only a gene somebody looks at becomes a
//! measurement column ([`Detections::show_gene`]), and from then on it is a
//! measurement like any other: plots, gates, colours and CSV know it.
//!
//! A row is a detection. That is a cell here, and could as well be one spot
//! of a spot-based assay.
//!
//! A viewer far from the counts, such as a phone's browser, reads the list of
//! genes first ([`Genes::encode_list`]) and then only the genes it shows, each
//! on its own ([`Genes::encoded_counts`]): a few hundred kilobytes where
//! all of them together are tens of megabytes.

use std::collections::HashMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::Detections;

const MAGIC: &[u8; 4] = b"PGEN";
const LIST_MAGIC: &[u8; 4] = b"PGNL";
const VERSION: u64 = 1;

/// The feature type of a gene, as 10x Genomics writes it. The others are
/// controls: probes and codewords that should find nothing.
pub const GENE: &str = "Gene Expression";

/// How the measurement columns begin that hold counts.
const COUNTS: [&str; 2] = ["Gene: ", "Control: "];

/// Whether a measurement column holds counts of a gene or control.
pub fn is_counts(column: &str) -> bool {
    COUNTS.iter().any(|c| column.starts_with(c))
}

/// A scale of counts ends here at the least, so that a cell with a single
/// transcript of a rare gene doesn't look like one that is full of it.
const LEAST_TOP: f64 = 3.0;

/// One feature of the panel: a gene or a control.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Feature {
    /// Its accession, such as `ENSG00000119888`.
    pub id: String,
    /// Its symbol, such as `EPCAM`.
    pub name: String,
    /// Its feature type, such as [`GENE`].
    pub kind: String,
    /// How many cells have at least one.
    pub cells: u32,
    /// How many there are in all cells together.
    pub total: u64,
}

impl Feature {
    pub fn is_gene(&self) -> bool {
        self.kind == GENE
    }
}

/// The counts of a slide's cells, gene by gene.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Genes {
    features: Vec<Feature>,
    /// The detection of each row, by id.
    rows: Vec<u64>,
    /// What the maker of the counts calls each row.
    names: Vec<String>,
    /// Where each feature's counts begin in `data`, and where the last end.
    starts: Vec<usize>,
    /// For each feature, its rows (each as the distance from the one
    /// before) and their counts, in numbers of 7 bits a byte.
    data: Vec<u8>,
    fingerprint: String,
    /// Only the genes are listed here; their counts are elsewhere.
    listed: bool,
}

fn put(out: &mut Vec<u8>, mut n: u64) {
    while n >= 0x80 {
        out.push(n as u8 | 0x80);
        n >>= 7;
    }
    out.push(n as u8);
}

fn put_text(out: &mut Vec<u8>, s: &str) {
    put(out, s.len() as u64);
    out.extend_from_slice(s.as_bytes());
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn number(&mut self) -> Result<u64, String> {
        let mut n = 0u64;
        for shift in (0..64).step_by(7) {
            let (&b, rest) = self
                .0
                .split_first()
                .ok_or("the gene counts are cut short")?;
            self.0 = rest;
            n |= u64::from(b & 0x7f) << shift;
            if b < 0x80 {
                return Ok(n);
            }
        }
        Err("the gene counts are damaged".into())
    }

    /// A number of things that take a byte each at the least.
    fn count(&mut self) -> Result<usize, String> {
        let n = self.number()? as usize;
        if n > self.0.len() {
            return Err("the gene counts are cut short".into());
        }
        Ok(n)
    }

    fn bytes(&mut self) -> Result<&'a [u8], String> {
        let n = self.count()?;
        let (now, rest) = self.0.split_at(n);
        self.0 = rest;
        Ok(now)
    }

    fn text(&mut self) -> Result<String, String> {
        let b = self.bytes()?;
        String::from_utf8(b.to_vec()).map_err(|_| "the gene counts are damaged".into())
    }
}

impl Genes {
    /// Counts of `rows` (the detections' ids, with the maker's name for
    /// each), given feature by feature: `counts(f)` gives each row of
    /// feature `f` that has any, in order, with how many.
    pub fn new<I>(
        features: Vec<[String; 3]>,
        rows: Vec<u64>,
        names: Vec<String>,
        mut counts: impl FnMut(usize) -> I,
    ) -> Self
    where
        I: IntoIterator<Item = (u32, u32)>,
    {
        let mut out = Self {
            rows,
            names,
            ..Self::default()
        };
        for (f, [id, name, kind]) in features.into_iter().enumerate() {
            out.starts.push(out.data.len());
            let (mut last, mut cells, mut total) = (0, 0, 0);
            for (row, n) in counts(f) {
                put(&mut out.data, u64::from(row - last));
                put(&mut out.data, u64::from(n));
                last = row;
                cells += 1;
                total += u64::from(n);
            }
            out.features.push(Feature {
                id,
                name,
                kind,
                cells,
                total,
            });
        }
        out.starts.push(out.data.len());
        out.fingerprint = Detections::fingerprint(&out.encode());
        out
    }

    /// Genes and controls, in the order of the panel.
    pub fn features(&self) -> &[Feature] {
        &self.features
    }

    /// How many cells the counts are of.
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// Tells these counts from others, and says in a slide's runs which
    /// ones belong to its cells.
    pub fn fingerprint(&self) -> &str {
        &self.fingerprint
    }

    /// The feature with this symbol or accession, upper or lower case.
    pub fn find(&self, name: &str) -> Option<usize> {
        let at = |same: &dyn Fn(&str) -> bool| {
            self.features
                .iter()
                .position(|f| same(&f.name) || same(&f.id))
        };
        let name = name.trim();
        at(&|n| n == name).or_else(|| at(&|n| n.eq_ignore_ascii_case(name)))
    }

    /// What the measurement column of feature `f` is called. Two genes can
    /// share a symbol; then the accession tells them apart.
    pub fn column(&self, f: usize) -> String {
        let one = &self.features[f];
        let kind = COUNTS[usize::from(!one.is_gene())];
        let same = |o: &&Feature| o.name == one.name && o.is_gene() == one.is_gene();
        if self.features.iter().filter(same).count() > 1 {
            format!("{kind}{} ({})", one.name, one.id)
        } else {
            format!("{kind}{}", one.name)
        }
    }

    /// Up to `limit` features whose symbol or accession has `part` in it:
    /// the symbols that begin with it first, then those most found. A marker
    /// can go by its protein's name: CD31 finds PECAM1.
    pub fn search(&self, part: &str, controls: bool, limit: usize) -> Vec<usize> {
        let coded = crate::mapping::marker_id(part).and_then(crate::mapping::marker);
        let coded: &[String] = coded.map_or(&[], |m| &m.genes);
        let part = part.trim().to_lowercase();
        let mut found: Vec<(bool, u64, usize)> = self
            .features
            .iter()
            .enumerate()
            .filter(|(_, f)| controls || f.is_gene())
            .filter_map(|(i, f)| {
                let name = f.name.to_lowercase();
                let meant = coded.contains(&f.name);
                let has = meant || name.contains(&part) || f.id.to_lowercase().contains(&part);
                has.then(|| (!meant && !name.starts_with(&part), u64::MAX - f.total, i))
            })
            .collect();
        found.sort_unstable();
        found.truncate(limit);
        found.into_iter().map(|f| f.2).collect()
    }

    /// Whether the counts of each gene have to be read on their own
    /// ([`Self::decode_list`]).
    pub fn listed_only(&self) -> bool {
        self.listed
    }

    /// The counts of feature `f`, as [`Detections::show_gene_from`] reads
    /// them.
    pub fn encoded_counts(&self, f: usize) -> Option<&[u8]> {
        if self.listed {
            return None;
        }
        self.data
            .get(*self.starts.get(f)?..*self.starts.get(f + 1)?)
    }

    /// The rows that have feature `f`, with how many, from its counts. They
    /// have to be all there: a gene that is missing from half of the cells
    /// would look like one that is off.
    fn counts(&self, f: usize, bytes: &[u8]) -> Result<Vec<(usize, u32)>, String> {
        let one = &self.features[f];
        let mut r = Reader(bytes);
        let (mut row, mut total) = (0usize, 0u64);
        let mut out = Vec::new();
        while !r.0.is_empty() {
            row = row.saturating_add(r.number()? as usize);
            let n = r.number()?;
            total = total.saturating_add(n);
            out.push((row, n as u32));
        }
        let fits = out.len() == one.cells as usize
            && total == one.total
            && out.last().is_none_or(|(row, _)| *row < self.rows.len());
        if !fits {
            return Err(format!("the counts of {} are damaged", one.name));
        }
        Ok(out)
    }

    /// The form a project keeps.
    pub fn encode(&self) -> Vec<u8> {
        let mut w = MAGIC.to_vec();
        put(&mut w, VERSION);
        put(&mut w, self.rows.len() as u64);
        let mut last = 0u64;
        for id in &self.rows {
            put(&mut w, id.wrapping_sub(last));
            last = *id;
        }
        for n in &self.names {
            put_text(&mut w, n);
        }
        put(&mut w, self.features.len() as u64);
        for (i, f) in self.features.iter().enumerate() {
            for t in [&f.id, &f.name, &f.kind] {
                put_text(&mut w, t);
            }
            put(&mut w, u64::from(f.cells));
            put(&mut w, f.total);
            put(&mut w, (self.starts[i + 1] - self.starts[i]) as u64);
        }
        put(&mut w, self.data.len() as u64);
        w.extend_from_slice(&self.data);
        w
    }

    /// The genes and which cells were counted, without the counts and
    /// without what the maker calls the cells.
    pub fn encode_list(&self) -> Vec<u8> {
        let mut w = LIST_MAGIC.to_vec();
        put(&mut w, VERSION);
        put_text(&mut w, &self.fingerprint);
        put(&mut w, self.rows.len() as u64);
        let mut last = 0u64;
        for id in &self.rows {
            put(&mut w, id.wrapping_sub(last));
            last = *id;
        }
        put(&mut w, self.features.len() as u64);
        for f in &self.features {
            for t in [&f.id, &f.name, &f.kind] {
                put_text(&mut w, t);
            }
            put(&mut w, u64::from(f.cells));
            put(&mut w, f.total);
        }
        w
    }

    /// Read what [`Self::encode_list`] wrote.
    pub fn decode_list(bytes: &[u8]) -> Result<Self, String> {
        let not = "not a list of genes that this version reads";
        let mut r = Reader(bytes.strip_prefix(LIST_MAGIC).ok_or(not)?);
        if r.number()? != VERSION {
            return Err(not.into());
        }
        let fingerprint = r.text()?;
        let n = r.count()?;
        let mut last = 0u64;
        let mut rows = Vec::with_capacity(n);
        for _ in 0..n {
            last = last.wrapping_add(r.number()?);
            rows.push(last);
        }
        let mut features = Vec::new();
        for _ in 0..r.count()? {
            features.push(Feature {
                id: r.text()?,
                name: r.text()?,
                kind: r.text()?,
                cells: r.number()? as u32,
                total: r.number()?,
            });
        }
        Ok(Self {
            features,
            rows,
            fingerprint,
            listed: true,
            ..Self::default()
        })
    }

    /// Read what [`Self::encode`] wrote.
    pub fn decode(bytes: &[u8]) -> Result<Self, String> {
        let mut r = Reader(
            bytes
                .strip_prefix(MAGIC)
                .ok_or("not Patina's gene counts")?,
        );
        let version = r.number()?;
        if version != VERSION {
            return Err(format!(
                "gene counts of version {version} are newer than this app"
            ));
        }
        let n = r.count()?;
        let mut last = 0u64;
        let mut rows = Vec::with_capacity(n);
        for _ in 0..n {
            last = last.wrapping_add(r.number()?);
            rows.push(last);
        }
        let names = (0..n).map(|_| r.text()).collect::<Result<_, _>>()?;
        let mut features = Vec::new();
        let mut starts = vec![0usize];
        for _ in 0..r.count()? {
            features.push(Feature {
                id: r.text()?,
                name: r.text()?,
                kind: r.text()?,
                cells: r.number()? as u32,
                total: r.number()?,
            });
            let end = starts
                .last()
                .and_then(|s| s.checked_add(r.number().ok()? as usize));
            starts.push(end.ok_or("the gene counts are damaged")?);
        }
        let data = r.bytes()?.to_vec();
        if starts.last() != Some(&data.len()) {
            return Err("the gene counts are damaged".into());
        }
        Ok(Self {
            features,
            rows,
            names,
            starts,
            data,
            fingerprint: Detections::fingerprint(bytes),
            listed: false,
        })
    }
}

/// How cells are coloured by a measurement in place of their class.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ColorBy {
    /// The measurement column.
    pub column: String,
    /// The value at the dark end of the scale, and at the bright end.
    pub min: f32,
    pub max: f32,
}

impl ColorBy {
    /// Where `v` is on the scale, 0 to 1; none for a cell without a value.
    pub fn place(&self, v: f32) -> Option<f32> {
        let span = (self.max - self.min).max(f32::MIN_POSITIVE);
        v.is_finite()
            .then(|| ((v - self.min) / span).clamp(0.0, 1.0))
    }
}

impl Detections {
    /// The counts that came with the cells, if any did.
    pub fn genes(&self) -> Option<&Arc<Genes>> {
        self.genes.as_ref()
    }

    /// Take the counts that belong to these cells. Counts whose
    /// fingerprint no run names are of other cells, and are not taken.
    pub fn set_genes(&mut self, genes: Arc<Genes>) -> bool {
        let named = |r: &serde_json::Value| r["genes"].as_str() == Some(genes.fingerprint());
        let ours = self.runs.iter().any(named);
        if ours {
            self.genes = Some(genes);
        }
        ours
    }

    /// Give the cells the counts of feature `f` as a measurement column,
    /// unless they have it, and return its name. A cell of which there are
    /// no counts at all gets no value.
    pub fn show_gene(&mut self, f: usize) -> Result<String, String> {
        let genes = self.known_genes(f)?;
        let name = genes.column(f);
        if self.column_index(&name).is_some() {
            return Ok(name);
        }
        let bytes = genes
            .encoded_counts(f)
            .ok_or_else(|| format!("the counts of {} are not here yet", genes.features[f].name))?;
        self.show_gene_from(f, bytes)
    }

    /// [`Self::show_gene`] with the gene's counts from elsewhere
    /// ([`Genes::encoded_counts`]).
    pub fn show_gene_from(&mut self, f: usize, bytes: &[u8]) -> Result<String, String> {
        let genes = self.known_genes(f)?;
        let name = genes.column(f);
        if self.column_index(&name).is_some() {
            return Ok(name);
        }
        let mut of_row = vec![0f32; genes.len()];
        for (row, n) in genes.counts(f, bytes)? {
            of_row[row] = n as f32;
        }
        let row_of: HashMap<u64, usize> = genes.rows.iter().copied().zip(0..).collect();
        let rows: Vec<(usize, Vec<f32>)> = self
            .items()
            .iter()
            .enumerate()
            .filter_map(|(i, d)| Some((i, vec![of_row[*row_of.get(&d.id)?]])))
            .collect();
        self.set_values(std::slice::from_ref(&name), &rows);
        Ok(name)
    }

    fn known_genes(&self, f: usize) -> Result<Arc<Genes>, String> {
        let genes = self
            .genes
            .clone()
            .ok_or("these cells have no gene counts")?;
        if f >= genes.features.len() {
            return Err("there is no such gene".into());
        }
        Ok(genes)
    }

    /// Colour the cells by a measurement, or with `None` by their class
    /// again. Without a range, the scale leaves out the rarest half percent
    /// at each end; counts begin at 0 and end at [`LEAST_TOP`] or more.
    pub fn color_by(
        &mut self,
        column: Option<&str>,
        min: Option<f32>,
        max: Option<f32>,
    ) -> Result<(), String> {
        let new = match column {
            None => None,
            Some(name) => {
                let c = self
                    .column_index(name)
                    .ok_or_else(|| format!("no measurement named {name:?}"))?;
                let all = crate::explore::CellSet::full(self.len());
                let (lo, hi) = crate::explore::robust_range(self, &all, c);
                let (lo, hi) = if is_counts(name) {
                    (0.0, hi.ceil().max(LEAST_TOP))
                } else {
                    (lo, hi)
                };
                let (min, max) = (min.unwrap_or(lo as f32), max.unwrap_or(hi as f32));
                if min.partial_cmp(&max) != Some(std::cmp::Ordering::Less) {
                    return Err(format!("the scale from {min} to {max} is empty"));
                }
                Some(ColorBy {
                    column: name.to_owned(),
                    min,
                    max,
                })
            }
        };
        if self.explore.color_by != new {
            self.explore.color_by = new;
            self.touch();
        }
        Ok(())
    }

    /// The scale the cells are coloured by, with the measurement's column.
    pub fn colored_by(&self) -> Option<(&ColorBy, usize)> {
        let by = self.explore.color_by.as_ref()?;
        Some((by, self.column_index(&by.column)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Detection;
    use serde_json::json;

    /// Four cells; of the third there are no counts.
    fn cells() -> Detections {
        let mut d = Detections::new();
        let ring = |x: f32| vec![[x, 0.0], [x + 4.0, 0.0], [x + 4.0, 4.0]];
        let row = |i: usize| {
            let nucleus = ring(i as f32 * 10.0);
            (
                Detection {
                    nucleus,
                    ..Default::default()
                },
                vec![i as f32],
            )
        };
        d.append(&["Area".to_owned()], (0..4).map(row).collect());
        let ids = |i: &[usize]| i.iter().map(|&i| d.items()[i].id).collect::<Vec<_>>();
        let f = |id: &str, name: &str, kind: &str| [id, name, kind].map(str::to_owned);
        let features = vec![
            f("ENSG1", "EPCAM", GENE),
            f("ENSG2", "PTPRC", GENE),
            f("NegControl1", "NegControl1", "Negative Control Probe"),
        ];
        let counts = [vec![(0, 3), (2, 300)], vec![], vec![(1, 1)]];
        let names = ["a-1", "b-1", "d-1"].map(str::to_owned).to_vec();
        let g = Genes::new(features, ids(&[0, 1, 3]), names, |f| counts[f].clone());
        d.runs.push(json!({ "genes": g.fingerprint() }));
        assert!(d.set_genes(Arc::new(g)));
        d
    }

    #[test]
    fn counts_come_back_as_they_were_and_damage_is_noticed() {
        let d = cells();
        let g = d.genes().unwrap();
        let bytes = g.encode();
        assert_eq!(&Genes::decode(&bytes).unwrap(), &**g);
        assert_eq!(g.features()[0].total, 303);
        assert_eq!(g.features()[0].cells, 2);
        for n in 0..bytes.len() {
            assert!(Genes::decode(&bytes[..n]).is_err(), "cut at {n}");
        }
    }

    #[test]
    fn a_gene_becomes_a_measurement_of_its_own_cells() {
        let mut d = cells();
        // The rows follow the cells, wherever they move in the list.
        d.remove_where(|c, _| c.id == 0);
        let g = d.genes().unwrap().clone();
        assert_eq!(
            d.show_gene(g.find("epcam").unwrap()).unwrap(),
            "Gene: EPCAM"
        );
        let c = d.column_index("Gene: EPCAM").unwrap();
        assert_eq!(d.value(0, c), 0.0);
        assert!(d.value(1, c).is_nan(), "not counted is not zero");
        assert_eq!(d.value(2, c), 300.0);
        d.show_gene(0).unwrap();
        assert_eq!(d.columns().len(), 2);
    }

    #[test]
    fn a_gene_can_be_read_on_its_own() {
        let d = cells();
        let all = d.genes().unwrap().clone();
        let bytes = all.encode_list();
        for n in 0..bytes.len() {
            assert!(Genes::decode_list(&bytes[..n]).is_err(), "cut at {n}");
        }
        let list = Genes::decode_list(&bytes).unwrap();
        assert!(list.listed_only() && !all.listed_only());
        assert_eq!(list.features(), all.features());
        // The cells know them by the same fingerprint.
        let mut far = Detections::decode(&d.encode_compact_outlines()).unwrap();
        assert!(far.set_genes(Arc::new(list)));
        assert!(far.show_gene(0).unwrap_err().contains("not here yet"));
        let counts = all.encoded_counts(0).unwrap();
        assert!(far.show_gene_from(0, &counts[..2]).is_err(), "half of them");
        assert!(far.show_gene_from(1, counts).is_err(), "another gene's");
        assert_eq!(far.show_gene_from(0, counts).unwrap(), "Gene: EPCAM");
        let mut near = d.clone();
        near.show_gene(0).unwrap();
        for i in 0..d.len() {
            let v = |d: &Detections| d.value(i, d.column_index("Gene: EPCAM").unwrap());
            assert_eq!(v(&far).to_bits(), v(&near).to_bits(), "cell {i}");
        }
    }

    #[test]
    fn genes_are_found_by_symbol_and_accession() {
        let d = cells();
        let g = d.genes().unwrap();
        assert_eq!(g.find("ENSG2"), Some(1));
        assert_eq!(g.find("CD8A"), None);
        assert_eq!(g.search("p", false, 9), [1, 0]);
        assert_eq!(g.search("neg", false, 9), [] as [usize; 0]);
        assert_eq!(g.search("neg", true, 9), [2]);
        assert_eq!(g.column(2), "Control: NegControl1");
        let twice =
            [["ENSG1", "TBCE", GENE], ["ENSG2", "TBCE", GENE]].map(|f| f.map(str::to_owned));
        let g = Genes::new(twice.to_vec(), vec![], vec![], |_| []);
        assert_eq!(g.column(1), "Gene: TBCE (ENSG2)");
    }

    #[test]
    fn the_scale_of_a_gene_begins_at_none() {
        let mut d = cells();
        d.show_gene(0).unwrap();
        d.color_by(Some("Gene: EPCAM"), None, None).unwrap();
        let (by, _) = d.colored_by().unwrap();
        assert_eq!(by.min, 0.0);
        assert_eq!(by.place(0.0), Some(0.0));
        assert_eq!(by.place(f32::NAN), None);
        assert!(d.color_by(Some("Gene: CD8A"), None, None).is_err());
        assert!(d.color_by(Some("Area"), Some(2.0), Some(1.0)).is_err());
        // Undo and the saved set know it.
        let marks = d.marks();
        d.color_by(None, None, None).unwrap();
        assert!(d.colored_by().is_none());
        assert!(d.set_marks(&marks));
        let back = Detections::decode(&d.encode()).unwrap();
        assert_eq!(back.explore.color_by, d.explore.color_by);
        assert!(back.explore.color_by.is_some());
    }

    /// One transcript, the most there is in any cell, is not the brightest.
    #[test]
    fn a_gene_is_found_by_its_proteins_name() {
        let f = |id: &str, name: &str| [id, name, GENE].map(str::to_owned);
        let names = ["CD274", "PECAM1", "MKI67", "EPCAM"];
        let features = names.iter().map(|n| f(&format!("ENSG_{n}"), n)).collect();
        let g = Genes::new(features, vec![], vec![], |_| []);
        let first = |part: &str| g.search(part, false, 8).first().map(|&i| names[i]);
        for (typed, gene) in [("CD31", "PECAM1"), ("pd-l1", "CD274"), ("Ki67", "MKI67")] {
            assert_eq!(first(typed), Some(gene), "{typed}");
        }
        assert_eq!(first("CD99"), None);
    }

    #[test]
    fn the_scale_of_a_rare_gene_leaves_room_above_one() {
        let mut d = Detections::new();
        let ring = vec![[0.0, 0.0], [4.0, 0.0], [4.0, 4.0]];
        let cell = || Detection {
            nucleus: ring.clone(),
            ..Default::default()
        };
        let rows = (0..300).map(|i| (cell(), vec![f32::from(u8::from(i % 9 == 0))]));
        d.append(&["Gene: EPCAM".to_owned()], rows.collect());
        d.color_by(Some("Gene: EPCAM"), None, None).unwrap();
        let (by, _) = d.colored_by().unwrap();
        assert_eq!(by.max, 3.0);
        assert!(by.place(1.0).unwrap() < 0.4);
        // Someone who wants it otherwise says so.
        d.color_by(Some("Gene: EPCAM"), None, Some(1.0)).unwrap();
        assert_eq!(d.colored_by().unwrap().0.max, 1.0);
    }

    #[test]
    fn counts_of_other_cells_are_not_taken() {
        let d = cells();
        let mut other = Detections::new();
        assert!(!other.set_genes(d.genes().unwrap().clone()));
        assert!(other.genes().is_none());
    }
}
