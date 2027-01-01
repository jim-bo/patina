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
use std::io;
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

/// Streaming 64-bit FNV-1a, matching [`Detections::fingerprint`] without
/// keeping a whole encoded copy in memory.
struct Fnv(u64);

impl Fnv {
    fn new() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }

    fn update(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 ^= u64::from(b);
            self.0 = self.0.wrapping_mul(0x0100_0000_01b3);
        }
    }

    fn finish(self) -> String {
        format!("{:016x}", self.0)
    }
}

impl io::Write for Fnv {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.update(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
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

fn varint_len(mut n: u64) -> usize {
    let mut len = 1;
    while n >= 0x80 {
        len += 1;
        n >>= 7;
    }
    len
}

fn write_num(w: &mut dyn io::Write, mut n: u64) -> io::Result<()> {
    let mut buf = [0u8; 10];
    let mut i = 0;
    while n >= 0x80 {
        buf[i] = n as u8 | 0x80;
        n >>= 7;
        i += 1;
    }
    buf[i] = n as u8;
    w.write_all(&buf[..=i])
}

fn write_text(w: &mut dyn io::Write, s: &str) -> io::Result<()> {
    write_num(w, s.len() as u64)?;
    w.write_all(s.as_bytes())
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

struct Stream<R> {
    from: R,
    hash: Fnv,
    /// Bytes still to read from `from` out of the declared `len`.
    rem: usize,
    /// Bytes not yet consumed by the caller (buffered + `rem`).
    left: usize,
    buf: [u8; 8192],
    pos: usize,
    end: usize,
}

impl<R: io::Read> Stream<R> {
    fn new(from: R, len: usize) -> Self {
        Self {
            from,
            hash: Fnv::new(),
            rem: len,
            left: len,
            buf: [0; 8192],
            pos: 0,
            end: 0,
        }
    }

    fn fill(&mut self) -> Result<bool, String> {
        if self.rem == 0 {
            self.pos = 0;
            self.end = 0;
            return Ok(false);
        }
        let want = self.buf.len().min(self.rem);
        let n = loop {
            match self.from.read(&mut self.buf[..want]) {
                Ok(n) => break n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(format!("could not read the gene counts: {e}")),
            }
        };
        if n == 0 {
            return Err("the gene counts are cut short".into());
        }
        self.hash.update(&self.buf[..n]);
        self.rem -= n;
        self.pos = 0;
        self.end = n;
        Ok(true)
    }

    fn byte(&mut self) -> Result<u8, String> {
        if self.pos == self.end && !self.fill()? {
            return Err("the gene counts are cut short".into());
        }
        let b = self.buf[self.pos];
        self.pos += 1;
        self.left -= 1;
        Ok(b)
    }

    fn number(&mut self) -> Result<u64, String> {
        let mut n = 0u64;
        for shift in (0..64).step_by(7) {
            let b = self.byte()?;
            n |= u64::from(b & 0x7f) << shift;
            if b < 0x80 {
                return Ok(n);
            }
        }
        Err("the gene counts are damaged".into())
    }

    /// A number of things that take a byte each at the least.
    fn count(&mut self) -> Result<usize, String> {
        let n = usize::try_from(self.number()?).map_err(|_| "the gene counts are cut short")?;
        if n > self.left {
            return Err("the gene counts are cut short".into());
        }
        Ok(n)
    }

    fn read_exact_into(&mut self, dst: &mut [u8]) -> Result<(), String> {
        if dst.len() > self.left {
            return Err("the gene counts are cut short".into());
        }
        let mut done = 0;
        let buffered = (self.end - self.pos).min(dst.len());
        if buffered > 0 {
            dst[..buffered].copy_from_slice(&self.buf[self.pos..self.pos + buffered]);
            self.pos += buffered;
            self.left -= buffered;
            done = buffered;
        }
        while done < dst.len() {
            let want = (dst.len() - done).min(self.rem);
            if want == 0 {
                return Err("the gene counts are cut short".into());
            }
            let n = loop {
                match self.from.read(&mut dst[done..done + want]) {
                    Ok(n) => break n,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(e) => return Err(format!("could not read the gene counts: {e}")),
                }
            };
            if n == 0 {
                return Err("the gene counts are cut short".into());
            }
            self.hash.update(&dst[done..done + n]);
            self.rem -= n;
            self.left -= n;
            done += n;
        }
        Ok(())
    }

    fn bytes(&mut self) -> Result<Vec<u8>, String> {
        let n = self.count()?;
        let mut out = Vec::new();
        out.try_reserve_exact(n)
            .map_err(|_| "not enough memory for these gene counts".to_owned())?;
        out.resize(n, 0);
        self.read_exact_into(&mut out)?;
        Ok(out)
    }

    fn text(&mut self) -> Result<String, String> {
        let b = self.bytes()?;
        String::from_utf8(b).map_err(|_| "the gene counts are damaged".into())
    }

    fn finish(mut self) -> Result<String, String> {
        while self.rem > 0 {
            if !self.fill()? {
                return Err("the gene counts are cut short".into());
            }
        }
        Ok(self.hash.finish())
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
        let mut fnv = Fnv::new();
        out.encode_into(&mut fnv).expect("in memory");
        out.fingerprint = fnv.finish();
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

    /// How many bytes [`Self::encode_into`] will write.
    pub fn encoded_len(&self) -> usize {
        let mut len = MAGIC.len() + varint_len(VERSION) + varint_len(self.rows.len() as u64);
        let mut last = 0u64;
        for id in &self.rows {
            len += varint_len(id.wrapping_sub(last));
            last = *id;
        }
        for n in &self.names {
            len += varint_len(n.len() as u64) + n.len();
        }
        len += varint_len(self.features.len() as u64);
        for (i, f) in self.features.iter().enumerate() {
            for t in [&f.id, &f.name, &f.kind] {
                len += varint_len(t.len() as u64) + t.len();
            }
            len += varint_len(u64::from(f.cells));
            len += varint_len(f.total);
            len += varint_len((self.starts[i + 1] - self.starts[i]) as u64);
        }
        len + varint_len(self.data.len() as u64) + self.data.len()
    }

    /// Write the form a project keeps straight to `w`, without making a second
    /// copy in memory.
    pub fn encode_into(&self, w: &mut dyn io::Write) -> io::Result<()> {
        w.write_all(MAGIC)?;
        write_num(w, VERSION)?;
        write_num(w, self.rows.len() as u64)?;
        let mut last = 0u64;
        for id in &self.rows {
            write_num(w, id.wrapping_sub(last))?;
            last = *id;
        }
        for n in &self.names {
            write_text(w, n)?;
        }
        write_num(w, self.features.len() as u64)?;
        for (i, f) in self.features.iter().enumerate() {
            for t in [&f.id, &f.name, &f.kind] {
                write_text(w, t)?;
            }
            write_num(w, u64::from(f.cells))?;
            write_num(w, f.total)?;
            write_num(w, (self.starts[i + 1] - self.starts[i]) as u64)?;
        }
        write_num(w, self.data.len() as u64)?;
        w.write_all(&self.data)
    }

    /// The form a project keeps.
    pub fn encode(&self) -> Vec<u8> {
        let mut w = Vec::with_capacity(self.encoded_len());
        self.encode_into(&mut w).expect("in memory");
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
        Self::decode_from(bytes, bytes.len())
    }

    /// Read stored gene counts of `len` bytes as they come, so a large panel
    /// needs no second copy in memory.
    pub fn decode_from(from: impl io::Read, len: usize) -> Result<Self, String> {
        let mut r = Stream::new(from, len);
        let mut magic = [0u8; 4];
        if r.read_exact_into(&mut magic).is_err() || &magic != MAGIC {
            return Err("not Patina's gene counts".into());
        }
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
            let step = usize::try_from(r.number()?).map_err(|_| "the gene counts are damaged")?;
            let end = starts.last().and_then(|s| s.checked_add(step));
            starts.push(end.ok_or("the gene counts are damaged")?);
        }
        let data = r.bytes()?;
        if starts.last() != Some(&data.len()) {
            return Err("the gene counts are damaged".into());
        }
        let fingerprint = r.finish()?;
        Ok(Self {
            features,
            rows,
            names,
            starts,
            data,
            fingerprint,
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
    /// The colour of this gene, by its place in the list of gene colours,
    /// while others are shown `with` it.
    #[serde(default)]
    pub color: usize,
    /// More genes on the same cells, each in a colour of its own. Without
    /// any, the colours go from dark to bright.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub with: Vec<GeneColor>,
    /// For a measurement that numbers groups, 1 for the first: the name and
    /// the colour of each. There is no scale then.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<(String, [u8; 3])>,
}

/// A gene that is shown at the same time as another.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GeneColor {
    /// The measurement column.
    pub column: String,
    /// The count at which a cell has the gene's full colour.
    pub max: f32,
    /// Its place in the list of gene colours.
    pub color: usize,
}

/// A cell needs at least this many transcripts for a gene's full colour among
/// others: one or two can be strays from the cell beside it.
const LEAST_FULL: f32 = 5.0;

/// Most genes shown at the same time: more colours are hard to tell apart.
pub const MOST_TOGETHER: usize = 5;

impl ColorBy {
    /// The genes shown together, the first one too; none when there is only
    /// one, or a measurement.
    pub fn together(&self) -> impl Iterator<Item = (&str, f32, usize)> {
        let first = (self.column.as_str(), self.max, self.color);
        let more = self
            .with
            .iter()
            .map(|g| (g.column.as_str(), g.max, g.color));
        let one = self.with.is_empty();
        std::iter::once(first).chain(more).skip(usize::from(one))
    }

    /// The colour of the group numbered `v`; none for a cell without one.
    pub fn group(&self, v: f32) -> Option<[u8; 3]> {
        let at = v.is_finite().then(|| (v as usize).checked_sub(1))??;
        self.groups.get(at).map(|g| g.1)
    }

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
            Some(name)
                if name == crate::spatial::groups::COLUMN && self.explore.groups.is_some() =>
            {
                let all = self.explore.groups.iter().flat_map(|g| &g.groups);
                let groups: Vec<_> = all.map(|g| (g.here(), g.color)).collect();
                Some(ColorBy {
                    column: name.to_owned(),
                    min: 1.0,
                    max: groups.len() as f32,
                    color: 0,
                    with: Vec::new(),
                    groups,
                })
            }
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
                    color: 0,
                    with: Vec::new(),
                    groups: Vec::new(),
                })
            }
        };
        if self.explore.color_by != new {
            self.explore.color_by = new;
            self.touch();
        }
        Ok(())
    }

    /// Colour the cells by several genes at once: their columns, two to
    /// [`MOST_TOGETHER`]. They get `colors`, or else one that is shown
    /// already keeps its colour, and they are listed in the order of their
    /// colours. A cell has a gene's full colour from the count that one in
    /// ten of the cells with the gene reach, and from no less than
    /// [`LEAST_FULL`].
    pub fn color_by_genes(
        &mut self,
        columns: &[String],
        colors: Option<&[usize]>,
    ) -> Result<(), String> {
        if let Some(c) = colors
            && (c.len() != columns.len()
                || (0..c.len()).any(|k| c[k] >= MOST_TOGETHER || c[..k].contains(&c[k])))
        {
            let last = MOST_TOGETHER - 1;
            return Err(format!("each gene needs a colour of its own, 0 to {last}"));
        }
        let mut genes: Vec<GeneColor> = Vec::new();
        for name in columns {
            let c = self
                .column_index(name)
                .ok_or_else(|| format!("no measurement named {name:?}"))?;
            if !is_counts(name) {
                return Err(format!(
                    "{name} is not a gene: only genes are shown together"
                ));
            }
            if genes.iter().any(|g| g.column == *name) {
                continue;
            }
            let mut some: Vec<f32> = (0..self.len())
                .map(|i| self.value(i, c))
                .filter(|v| *v > 0.0)
                .collect();
            let at = some.len() * 9 / 10;
            let max = if some.is_empty() {
                0.0
            } else {
                *some.select_nth_unstable_by(at, f32::total_cmp).1
            };
            genes.push(GeneColor {
                column: name.clone(),
                max: max.max(LEAST_FULL),
                color: usize::MAX,
            });
        }
        if genes.len() < 2 {
            return self.color_by(columns.first().map(String::as_str), None, None);
        }
        if genes.len() > MOST_TOGETHER {
            return Err(format!(
                "at most {MOST_TOGETHER} genes can be shown at once"
            ));
        }
        if let Some(colors) = colors {
            for g in &mut genes {
                if let Some(k) = columns.iter().position(|c| *c == g.column) {
                    g.color = colors[k];
                }
            }
        } else if let Some(now) = &self.explore.color_by {
            let first = (now.column.as_str(), now.color);
            let more = now.with.iter().map(|g| (g.column.as_str(), g.color));
            for (column, color) in std::iter::once(first).chain(more) {
                if let Some(g) = genes.iter_mut().find(|g| g.column == column) {
                    g.color = color;
                }
            }
        }
        for k in 0..genes.len() {
            if genes[k].color == usize::MAX {
                let free = (0..).find(|c| genes.iter().all(|g| g.color != *c));
                genes[k].color = free.unwrap_or_default();
            }
        }
        genes.sort_by_key(|g| g.color);
        let first = genes.remove(0);
        let new = Some(ColorBy {
            column: first.column,
            min: 0.0,
            max: first.max,
            color: first.color,
            with: genes,
            groups: Vec::new(),
        });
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
    fn genes_shown_together_keep_their_colours() {
        let mut d = cells();
        let a = d.show_gene(0).unwrap();
        let b = d.show_gene(1).unwrap();
        let area = "Area".to_owned();
        d.color_by_genes(&[a.clone(), b.clone()], None).unwrap();
        let all = |d: &Detections| -> Vec<(String, f32, usize)> {
            let by = d.colored_by().unwrap().0;
            by.together()
                .map(|(c, m, k)| (c.to_owned(), m, k))
                .collect()
        };
        assert_eq!(all(&d), [(a.clone(), 300.0, 0), (b.clone(), 5.0, 1)]);
        // In another order, each has the colour and the place it had.
        d.color_by_genes(&[b.clone(), a.clone(), b.clone()], None)
            .unwrap();
        assert_eq!(all(&d), [(a.clone(), 300.0, 0), (b.clone(), 5.0, 1)]);
        // A link says the colours, with places left free by genes taken away.
        let two = [a.clone(), b.clone()];
        d.color_by_genes(&two, Some(&[3, 1])).unwrap();
        assert_eq!(all(&d), [(b.clone(), 5.0, 1), (a.clone(), 300.0, 3)]);
        assert!(d.color_by_genes(&two, Some(&[1, 1])).is_err());
        assert!(d.color_by_genes(&two, Some(&[1, 9])).is_err());
        assert!(d.color_by_genes(&[a.clone(), area], None).is_err());
        // One gene goes from dark to bright, as it always did.
        d.color_by_genes(std::slice::from_ref(&b), None).unwrap();
        assert!(all(&d).is_empty());
        // What an earlier version wrote still reads.
        let old: ColorBy =
            serde_json::from_value(json!({"column": a, "min": 0.0, "max": 7.0})).unwrap();
        assert!(old.with.is_empty());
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

    #[test]
    fn streaming_codec_matches_whole_encoding() {
        let features: Vec<_> = (0..25)
            .map(|i| [format!("ENSG{i:04}"), format!("G{i}"), GENE.to_owned()])
            .collect();
        let rows: Vec<u64> = (0..400).map(|i| (i as u64 + 1) * 3).collect();
        let names: Vec<String> = (0..400).map(|i| format!("cell-{i:04}")).collect();
        let g = Genes::new(features, rows, names, |f| {
            (0..400u32)
                .filter(move |&r| (r as usize + f).is_multiple_of(7))
                .map(move |r| (r, (r % 17) + 1))
        });
        let encoded = g.encode();
        assert_eq!(g.encoded_len(), encoded.len());
        assert_eq!(g.fingerprint(), Detections::fingerprint(&encoded));

        // Read back 7 bytes at a time, exercising buffer refills and direct reads.
        struct Trickle<'a>(&'a [u8]);
        impl io::Read for Trickle<'_> {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                let n = buf.len().min(7).min(self.0.len());
                buf[..n].copy_from_slice(&self.0[..n]);
                self.0 = &self.0[n..];
                Ok(n)
            }
        }
        let back = Genes::decode_from(Trickle(&encoded), encoded.len()).unwrap();
        assert_eq!(back, g);
        assert_eq!(back.fingerprint(), g.fingerprint());

        // Truncated stream fails cleanly.
        let cut = Genes::decode_from(Trickle(&encoded[..encoded.len() - 5]), encoded.len());
        assert!(cut.is_err());
    }
}
