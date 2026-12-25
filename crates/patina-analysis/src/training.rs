//! Tiles for training networks: a frozen list of them, and a stream in an
//! order that can be worked out for any step.
//!
//! A [`TrainingSet`] says which slides, where their tissue is and which
//! patients are held out for testing. Its id follows from what is in it, so a
//! trained model can name exactly what it learned from.
//!
//! [`Order`] gives the tile of step `i` directly, with no list to shuffle and
//! nothing to save: a run that was stopped goes on from its step number, also
//! on another number of GPUs.

use std::collections::{BTreeMap, HashMap};
use std::io::Write;
use std::path::Path;
use std::sync::mpsc::sync_channel;
use std::sync::{Arc, Mutex, PoisonError};

use patina_core::{Channels, TileSource};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::embed::tissue_tiles;
use crate::fluorescence::Fluorescence;
use crate::image::{Bands, read_region};

type Result<T> = std::result::Result<T, String>;

/// Changes when the same slides and settings would give another set.
pub const VERSION: u32 = 1;

/// Slides kept open while streaming.
const OPEN: usize = 256;
/// Tiles read together. Two such groups wait for the reader of the stream.
const TOGETHER: usize = 64;

/// How a set is cut from its slides.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Cut {
    /// Tile side, pixels.
    pub tile: usize,
    /// Microns per pixel the tiles are read at.
    pub pixel_size_um: f64,
    /// The part of a tile that has to be tissue.
    pub min_tissue: f64,
    /// Draw from every level of a slide's pyramid as it is stored, and at any
    /// place, as Midnight and OpenMidnight do. `runs` then only say where the
    /// tissue is, and a tile counts if it has the colours of [`stained`].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub every_level: bool,
    /// The channels to train on, of fluorescence slides.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fluorescence: Option<Fluorescence>,
}

impl Cut {
    /// Where a slide has the channels asked for: nowhere on a brightfield one.
    fn bands(&self, has: &Channels) -> Result<Vec<u32>> {
        match (&self.fluorescence, has) {
            (Some(f), _) => f.bands(has),
            (None, Channels::Rgb) => Ok(Vec::new()),
            (None, _) => Err("it has fluorescence channels: name those to train on".into()),
        }
    }
}

/// One slide to make a set of.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Entry {
    pub id: String,
    pub uri: String,
    /// Slides of one patient are all trained on or all held out.
    pub patient: Option<String>,
    /// What to balance by, such as the organ.
    pub group: Option<String>,
    /// Whether its patient is held out, where that is decided already, such
    /// as by a published test set.
    pub held_out: Option<bool>,
}

/// A slide of a set, with where its tissue is.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SetSlide {
    pub id: String,
    /// Where it was read from. Not part of the set's id, because a copy
    /// elsewhere is the same slide.
    pub uri: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub patient: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    pub held_out: bool,
    /// Width and height, level-0 pixels.
    pub size: [u64; 2],
    /// Tile side in level-0 pixels.
    pub side: f64,
    /// Tiles with tissue, as `[row, first column, how many]` of the grid of
    /// tiles that starts at the slide's corner.
    pub runs: Vec<[u32; 3]>,
    /// Level-0 pixels a pixel of each level covers, where tiles are drawn
    /// from every level.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub levels: Vec<f64>,
    /// Where this slide has the channels of the set, and after them the one
    /// that is taken away.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bands: Vec<u32>,
}

impl SetSlide {
    /// What is drawn from: its tiles, or its levels.
    pub fn tiles(&self) -> u64 {
        match self.levels.len() {
            0 => self.cells(),
            n => n as u64,
        }
    }

    /// Places of the grid that have tissue.
    fn cells(&self) -> u64 {
        self.runs.iter().map(|r| u64::from(r[2])).sum()
    }

    /// The corner of the `k`th place of the grid, level-0 pixels.
    fn grid_corner(&self, mut k: u64) -> Option<[f64; 2]> {
        for [row, from, n] in &self.runs {
            if k < u64::from(*n) {
                let col = f64::from(*from) + k as f64;
                return Some([
                    (col * self.side).round(),
                    (f64::from(*row) * self.side).round(),
                ]);
            }
            k -= u64::from(*n);
        }
        None
    }
}

/// A frozen list of tiles.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrainingSet {
    pub id: String,
    pub version: u32,
    pub cut: Cut,
    /// The strictest data tag of its slides. What is trained on them has it
    /// too.
    pub data: String,
    pub slides: Vec<SetSlide>,
    /// Mean and standard deviation of each fluorescence channel over tiles to
    /// train on, where 1 is its `white`. Networks are given intensities less
    /// the one, divided by the other.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub spread: Vec<[f64; 2]>,
}

/// Which patients to hold out: about `part` of them, the same ones whichever
/// others are in the set, and at least one of two or more.
fn held_out<'a>(patients: impl Iterator<Item = &'a str>, part: f64) -> Vec<&'a str> {
    let place = |p: &str| {
        let h = Sha256::digest(format!("patina held out\n{p}"));
        u64::from_be_bytes(std::array::from_fn(|i| h[i])) as f64 / 2f64.powi(64)
    };
    let all: BTreeMap<&str, f64> = patients.map(|p| (p, place(p))).collect();
    let mut order: Vec<_> = all.into_iter().collect();
    order.sort_by(|a, b| a.1.total_cmp(&b.1));
    let mut n = order.iter().filter(|(_, at)| *at < part).count();
    if part > 0.0 && order.len() > 1 {
        n = n.clamp(1, order.len() - 1);
    }
    order.into_iter().take(n).map(|(p, _)| p).collect()
}

/// Opens a slide by its address.
pub type Open<'a> = dyn Fn(&str) -> Result<Arc<dyn TileSource>> + Sync + 'a;

fn slide_of(entry: &Entry, cut: &Cut, open: &Open) -> Result<SetSlide> {
    let source = open(&entry.uri)?;
    let info = source.info();
    let bands = cut.bands(&info.channels)?;
    let um = info.microns_per_pixel.filter(|x| *x > 0.0);
    let um = um.ok_or("its pixel size is not known")?;
    let side = cut.tile as f64 * cut.pixel_size_um / um;
    let mut runs: Vec<[u32; 3]> = Vec::new();
    let found = match &cut.fluorescence {
        None => tissue_tiles(source.as_ref(), side, um, cut.min_tissue)?,
        Some(f) => f.tiles(source.as_ref(), side, &bands)?,
    };
    for [x, y] in found {
        let at = |v: i64| (v as f64 / side).round() as u32;
        let (col, row) = (at(x), at(y));
        match runs.last_mut() {
            Some([r, from, n]) if *r == row && *from + *n == col => *n += 1,
            _ => runs.push([row, col, 1]),
        }
    }
    if runs.is_empty() {
        return Err("no tissue found".into());
    }
    let mut levels = Vec::new();
    if cut.every_level {
        // A level that is smaller than a tile has nothing to choose from.
        let fits = |n: u64| n >= cut.tile as u64;
        let all = info.levels.iter();
        let all = all.filter(|l| fits(l.width) && fits(l.height));
        levels.extend(all.map(|l| l.downsample));
    }
    if cut.every_level && levels.is_empty() {
        return Err("it is smaller than a tile".into());
    }
    Ok(SetSlide {
        id: entry.id.clone(),
        uri: entry.uri.clone(),
        patient: entry.patient.clone(),
        group: entry.group.clone(),
        held_out: entry.held_out == Some(true),
        size: [info.width(), info.height()],
        side,
        runs,
        levels,
        bands,
    })
}

impl TrainingSet {
    /// Look for the tissue of each slide and hold out `part` of the patients.
    /// Slides that can't be used are left out and returned, with the reason.
    pub fn freeze(
        entries: &[Entry],
        cut: Cut,
        part: f64,
        data: &str,
        open: &Open,
        done: &(dyn Fn(usize) + Sync),
    ) -> Result<(Self, Vec<(String, String)>)> {
        if !(32..=2048).contains(&cut.tile)
            || !(0.05..=50.0).contains(&cut.pixel_size_um)
            || !(0.0..=1.0).contains(&cut.min_tissue)
            || !(0.0..=0.9).contains(&part)
        {
            return Err("a setting of the training set is out of range".into());
        }
        if let Some(f) = &cut.fluorescence {
            f.check()?;
            if cut.every_level {
                return Err("tiles of every level are for slides in stained colours".into());
            }
        }
        let mut ids: Vec<&str> = entries.iter().map(|e| e.id.as_str()).collect();
        ids.sort_unstable();
        if let Some(w) = ids.windows(2).find(|w| w[0] == w[1]) {
            return Err(format!("the slide {} is listed twice", w[0]));
        }
        let mut slides = Vec::new();
        let mut left = Vec::new();
        for (i, e) in entries.iter().enumerate() {
            match slide_of(e, &cut, open) {
                Ok(s) => slides.push(s),
                Err(why) => left.push((e.id.clone(), why)),
            }
            done(i + 1);
        }
        if slides.is_empty() {
            let why = left.first().map(|(id, w)| format!(": {id}: {w}"));
            return Err(format!("no slide can be used{}", why.unwrap_or_default()));
        }
        slides.sort_by(|a, b| a.id.cmp(&b.id));
        // A slide of nobody known counts as a patient of its own.
        let who = |s: &SetSlide| s.patient.clone().unwrap_or_else(|| format!("\0{}", s.id));
        let names: Vec<String> = slides.iter().map(who).collect();
        if entries.iter().any(|e| e.held_out.is_some()) {
            // Decided for all of them, so nobody is overlooked.
            if let Some(e) = entries.iter().find(|e| e.held_out.is_none()) {
                return Err(format!("say of {} too whether it is held out", e.id));
            }
            let mut sides = HashMap::new();
            for (s, name) in slides.iter().zip(&names) {
                if *sides.entry(name).or_insert(s.held_out) != s.held_out {
                    let who = "is of a patient who is both trained on and held out";
                    return Err(format!("the slide {} {who}", s.id));
                }
            }
        } else {
            let out = held_out(names.iter().map(String::as_str), part);
            for (s, name) in slides.iter_mut().zip(&names) {
                s.held_out = out.contains(&name.as_str());
            }
        }
        let mut set = Self {
            id: String::new(),
            version: VERSION,
            cut,
            data: data.to_owned(),
            slides,
            spread: Vec::new(),
        };
        set.spread = set.measure_spread(open)?;
        set.id = set.own_id();
        Ok((set, left))
    }

    /// How bright each fluorescence channel is, from some thousands of tiles.
    fn measure_spread(&self, open: &Open) -> Result<Vec<[f64; 2]>> {
        const TILES: u64 = 4096;
        let Some(f) = &self.cut.fluorescence else {
            return Ok(Vec::new());
        };
        let n = f.channels.len();
        let order = Order::new(self, false, Balance::Tiles, 0)?;
        let slides = Slides {
            set: self,
            open,
            kept: Mutex::default(),
        };
        // Whole numbers, so that their sum is the same in any order.
        let add = |mut a: Vec<[u64; 2]>, b: Vec<[u64; 2]>| {
            for (a, b) in a.iter_mut().zip(b) {
                *a = [a[0] + b[0], a[1] + b[1]];
            }
            a
        };
        let none = || vec![[0; 2]; n + 1];
        let sums = (0..order.total().min(TILES)).into_par_iter().map(|i| {
            let (slide, k) = order.at(i);
            let mut sums = none();
            // One that can't be read is skipped in training too.
            for (j, v) in slides
                .pixels(slide, k)
                .unwrap_or_default()
                .iter()
                .enumerate()
            {
                let v = u64::from(*v);
                sums[j % n][0] += v;
                sums[j % n][1] += v * v;
                sums[n][0] += u64::from(j % n == 0);
            }
            sums
        });
        let sums = sums.reduce(none, add);
        let count = sums[n][0] as f64;
        if count == 0.0 {
            return Err("none of the tiles could be read".into());
        }
        let of = |[sum, squares]: &[u64; 2]| {
            let mean = *sum as f64 / count;
            let var = (*squares as f64 / count - mean * mean).max(0.0);
            [mean / 255.0, var.sqrt() / 255.0]
        };
        Ok(sums[..n].iter().map(of).collect())
    }

    /// The id that follows from what is in it.
    fn own_id(&self) -> String {
        let mut bare = self.clone();
        bare.id.clear();
        for s in &mut bare.slides {
            s.uri.clear();
        }
        let hash = Sha256::digest(json!(bare).to_string());
        let hex: String = hash.iter().take(12).map(|b| format!("{b:02x}")).collect();
        format!("ts-{hex}")
    }

    pub fn read(path: &Path) -> Result<Self> {
        let e = |e: String| format!("{}: {e}", path.display());
        let text = std::fs::read_to_string(path).map_err(|x| e(x.to_string()))?;
        let set: Self = serde_json::from_str(&text).map_err(|x| e(x.to_string()))?;
        if set.version != VERSION {
            return Err(e("made by another version of Patina".into()));
        }
        if set.id != set.own_id() {
            return Err(e("it was changed after it was frozen".into()));
        }
        Ok(set)
    }

    pub fn write(&self, path: &Path) -> Result<()> {
        let e = |e: std::io::Error| format!("{}: {e}", path.display());
        let part = path.with_extension(format!("part-{}", std::process::id()));
        std::fs::write(&part, json!(self).to_string()).map_err(e)?;
        std::fs::rename(&part, path).map_err(e)
    }

    pub fn tiles(&self, held_out: bool) -> u64 {
        let part = self.slides.iter().filter(|s| s.held_out == held_out);
        part.map(SetSlide::tiles).sum()
    }
}

/// What is drawn equally often.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Balance {
    /// Every tile: large slides are seen more.
    Tiles,
    /// Every slide, however much tissue it has.
    Slides,
    /// Every group, and in a group every slide.
    Groups,
}

impl std::str::FromStr for Balance {
    type Err = String;
    fn from_str(s: &str) -> Result<Self> {
        match s {
            "tiles" => Ok(Self::Tiles),
            "slides" => Ok(Self::Slides),
            "groups" => Ok(Self::Groups),
            _ => Err("balance is tiles, slides or groups".into()),
        }
    }
}

/// SplitMix64's mixing step.
fn mix(x: u64) -> u64 {
    let x = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    let x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

/// Where `i` goes when `0..n` is shuffled by `key`: a small Feistel cipher
/// on the next even number of bits, repeated until it lands inside.
fn shuffled(n: u64, key: u64, mut i: u64) -> u64 {
    debug_assert!(i < n);
    let bits = (64 - n.saturating_sub(1).leading_zeros()).max(2);
    let half = bits.div_ceil(2);
    let mask = (1u64 << half) - 1;
    loop {
        let (mut a, mut b) = (i >> half, i & mask);
        for round in 0..6 {
            (a, b) = (b, a ^ (mix(key ^ mix(b ^ (round << 40))) & mask));
        }
        i = (a << half) | b;
        if i < n {
            return i;
        }
    }
}

/// Whether more than 60% of a tile has the colours of stained tissue: hue 180
/// to 360 degrees, a saturation of at least 8 and a brightness of at least 103
/// of 255. The numbers are Midnight's (Karasikov et al. 2025), counted as
/// OpenCV does.
fn stained(rgb: &[u8]) -> bool {
    let is = |p: &&[u8; 3]| {
        let [r, g, b] = [p[0], p[1], p[2]].map(i32::from);
        let (most, least) = (r.max(g).max(b), r.min(g).min(b));
        let range = most - least;
        if most < 103 || (255.0 * f64::from(range) / f64::from(most)).round() < 8.0 {
            return false;
        }
        let part = |a: i32, b: i32| 30.0 * f64::from(a - b) / f64::from(range);
        let half = if most == r {
            part(g, b)
        } else if most == g {
            60.0 + part(b, r)
        } else {
            120.0 + part(r, g)
        };
        let half = half.round();
        half < 0.0 || half >= 90.0
    };
    let tissue = rgb.as_chunks::<3>().0.iter().filter(is).count();
    tissue as f64 > 0.6 * (rgb.len() / 3) as f64
}

/// Which tile each step draws. Nothing is drawn a second time before all
/// others of its kind were drawn once.
pub struct Order {
    seed: u64,
    balance: Balance,
    /// Slides by group: numbers in the set.
    groups: Vec<Vec<u32>>,
    /// Tiles of each slide of the set.
    tiles: Vec<u64>,
    /// Tiles before each slide that is used, for [`Balance::Tiles`].
    before: Vec<(u64, u32)>,
    total: u64,
}

impl Order {
    pub fn new(set: &TrainingSet, held_out: bool, balance: Balance, seed: u64) -> Result<Self> {
        let mut groups: BTreeMap<Option<&str>, Vec<u32>> = BTreeMap::new();
        let mut before = Vec::new();
        let mut total = 0;
        for (i, s) in set.slides.iter().enumerate() {
            if s.held_out == held_out && s.tiles() > 0 {
                let group = match balance {
                    Balance::Groups => s.group.as_deref(),
                    _ => None,
                };
                groups.entry(group).or_default().push(i as u32);
                before.push((total, i as u32));
                total += s.tiles();
            }
        }
        if total == 0 {
            return Err("this part of the set has no tiles".into());
        }
        Ok(Self {
            seed,
            balance,
            groups: groups.into_values().collect(),
            tiles: set.slides.iter().map(SetSlide::tiles).collect(),
            before,
            total,
        })
    }

    /// Tiles in this part of the set.
    pub fn total(&self) -> u64 {
        self.total
    }

    /// The `k`th tile of all, one slide after another.
    fn nth(&self, k: u64) -> (u32, u64) {
        let at = self.before.partition_point(|(b, _)| *b <= k) - 1;
        let (before, slide) = self.before[at];
        (slide, k - before)
    }

    /// Slide and tile of step `i`.
    pub fn at(&self, i: u64) -> (u32, u64) {
        let key = |what: u64, round: u64| mix(self.seed ^ mix(what ^ mix(round)));
        if self.balance == Balance::Tiles {
            return self.nth(shuffled(self.total, key(1, i / self.total), i % self.total));
        }
        let n = self.groups.len() as u64;
        let g = shuffled(n, key(2, i / n), i % n);
        let slides = &self.groups[g as usize];
        let (i, n) = (i / n, slides.len() as u64);
        let slide = slides[shuffled(n, key(3 + (g << 8), i / n), i % n) as usize];
        let (i, n) = (i / n, self.tiles[slide as usize]);
        let k = shuffled(n, key(4 + (u64::from(slide) << 8), i / n), i % n);
        (slide, k)
    }
}

/// Which steps to stream.
#[derive(Debug, Clone, Copy)]
pub struct Steps {
    /// The first step of all processes together.
    pub start: u64,
    /// Steps of all processes together to stop at.
    pub end: Option<u64>,
    /// This process, and how many there are.
    pub rank: u64,
    pub world: u64,
}

/// Write the tiles of `steps` to `out` until the reader closes it.
///
/// First a line of JSON about the stream. Then for each tile its step (u64),
/// slide number in the set (u32), tile number (u32; the level, where tiles
/// are drawn from every level), whether it was read
/// (u32, 1 or 0) and a length (u32), little-endian, and as many bytes: the
/// pixels, row by row as RGB or the channels of the set, or why they could not be read. Trainers skip
/// those tiles, so one damaged slide doesn't end a run of days.
///
/// `in_turn` gives each tile of this part once, one slide after another,
/// instead of in the order drawn.
pub fn stream(
    set: &TrainingSet,
    order: &Order,
    in_turn: bool,
    steps: Steps,
    open: &Open,
    out: &mut dyn Write,
) -> Result<()> {
    if steps.world == 0 || steps.rank >= steps.world {
        return Err("the rank has to be below the number of processes".into());
    }
    let end = match (steps.end, in_turn) {
        (e, true) => Some(e.unwrap_or(u64::MAX).min(order.total())),
        (e, false) => e,
    };
    let tile = set.cut.tile;
    let fluorescence = set.cut.fluorescence.as_ref();
    let channels = fluorescence.map_or(3, |f| f.channels.len());
    let head = json!({
        "set": set.id, "data": set.data, "tile": tile, "channels": channels,
        "pixel_size_um": (!set.cut.every_level).then_some(set.cut.pixel_size_um),
        "tiles": order.total(),
        "fluorescence": set.cut.fluorescence,
        "spread": set.spread,
        "slides": set.slides.iter().map(|s| json!({
            "id": s.id, "group": s.group, "held_out": s.held_out,
        })).collect::<Vec<_>>(),
    });
    let slides = Slides {
        set,
        open,
        kept: Mutex::default(),
    };
    let read = |step: u64| {
        let (slide, k) = if in_turn {
            order.nth(step)
        } else {
            order.at(step)
        };
        let made = if set.cut.every_level {
            slides.anywhere(slide, k, mix(order.seed ^ mix(step)))
        } else {
            slides.pixels(slide, k)
        };
        let (ok, bytes) = match made {
            Ok(b) => (1u32, b),
            Err(why) => (0, why.into_bytes()),
        };
        let mut record = Vec::with_capacity(24 + bytes.len());
        record.extend(step.to_le_bytes());
        for v in [slide, k as u32, ok, bytes.len() as u32] {
            record.extend(v.to_le_bytes());
        }
        record.extend(bytes);
        record
    };
    // Ends quietly when the trainer has gone.
    let gone = |e: &std::io::Error| e.kind() == std::io::ErrorKind::BrokenPipe;
    let mut put = |bytes: &[u8]| match out.write_all(bytes).and_then(|()| out.flush()) {
        Err(e) if gone(&e) => Ok(false),
        r => r.map(|()| true).map_err(|e| e.to_string()),
    };
    if !put(format!("{head}\n").as_bytes())? {
        return Ok(());
    }
    let (send, made) = sync_channel::<Vec<Vec<u8>>>(2);
    std::thread::scope(|s| {
        s.spawn(|| {
            let send = send;
            let mut mine = (0..)
                .map(|n: u64| steps.start + steps.rank + n * steps.world)
                .take_while(|i| end.is_none_or(|e| *i < e));
            loop {
                let next: Vec<u64> = mine.by_ref().take(TOGETHER).collect();
                if next.is_empty() || send.send(next.into_par_iter().map(read).collect()).is_err() {
                    return;
                }
            }
        });
        for records in made {
            if !put(&records.concat())? {
                break;
            }
        }
        Ok(())
    })
}

/// The slides being read, the ones used last kept open.
struct Slides<'a> {
    set: &'a TrainingSet,
    open: &'a Open<'a>,
    #[allow(clippy::type_complexity)]
    kept: Mutex<(u64, HashMap<u32, (u64, Arc<dyn TileSource>)>)>,
}

impl Slides<'_> {
    fn source(&self, n: u32) -> Result<Arc<dyn TileSource>> {
        let lock = || self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        {
            let (clock, kept) = &mut *lock();
            *clock += 1;
            if let Some((used, s)) = kept.get_mut(&n) {
                *used = *clock;
                return Ok(s.clone());
            }
        }
        let slide = &self.set.slides[n as usize];
        let source = (self.open)(&slide.uri)?;
        let info = source.info();
        if [info.width(), info.height()] != slide.size
            || self.set.cut.bands(&info.channels)? != slide.bands
        {
            return Err("not the slide that was frozen: its size or channels differ".into());
        }
        let (clock, kept) = &mut *lock();
        if kept.len() >= OPEN
            && let Some(oldest) = kept.iter().min_by_key(|(_, v)| v.0).map(|(k, _)| *k)
        {
            kept.remove(&oldest);
        }
        kept.insert(n, (*clock, source.clone()));
        Ok(source)
    }

    fn pixels(&self, n: u32, k: u64) -> Result<Vec<u8>> {
        let slide = &self.set.slides[n as usize];
        let e = |e: String| format!("{}: {e}", slide.id);
        let source = self.source(n).map_err(e)?;
        let [x, y] = slide.grid_corner(k).ok_or("no such tile")?;
        let tile = self.set.cut.tile;
        let down = slide.side / tile as f64;
        if let Some(f) = &self.set.cut.fluorescence {
            return f
                .read(source.as_ref(), [x, y], tile, down, &slide.bands)
                .map_err(e);
        }
        let image = read_region(source.as_ref(), x, y, tile, tile, down, Bands::All, 255.0);
        let image = image.map_err(|x| e(x.to_string()))?;
        Ok(image.data.iter().map(|v| v.round() as u8).collect())
    }

    /// A tile at a place that follows from `key`, from level `k` as it is
    /// stored. Where that level has no place with enough tissue, from the
    /// next one.
    fn anywhere(&self, n: u32, k: u64, mut key: u64) -> Result<Vec<u8>> {
        /// Places to try in a level.
        const TRIES: usize = 50;
        let slide = &self.set.slides[n as usize];
        let e = |e: String| format!("{}: {e}", slide.id);
        let source = self.source(n).map_err(e)?;
        let tile = self.set.cut.tile;
        let mut draw = || {
            key = mix(key);
            key as f64 / 2f64.powi(64)
        };
        for l in 0..slide.levels.len() {
            let down = slide.levels[(k as usize + l) % slide.levels.len()];
            // Whole pixels of that level, all of them on the slide.
            let most = slide.size.map(|v| (v as f64 / down).floor() - tile as f64);
            for _ in 0..TRIES {
                let cell = (draw() * slide.cells() as f64) as u64;
                let corner = slide.grid_corner(cell).ok_or("no such place")?;
                let at: [f64; 2] = std::array::from_fn(|i| {
                    let middle = (corner[i] + draw() * slide.side) / down;
                    let from = (middle - tile as f64 / 2.0).round();
                    from.min(most[i]).max(0.0) * down
                });
                let [x, y] = at;
                let image = read_region(source.as_ref(), x, y, tile, tile, down, Bands::All, 255.0);
                let image = image.map_err(|x| e(x.to_string()))?;
                let pixels: Vec<u8> = image.data.iter().map(|v| v.round() as u8).collect();
                if stained(&pixels) {
                    return Ok(pixels);
                }
            }
        }
        Err(e("no place with enough stained tissue found".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use patina_core::SyntheticSource;

    fn slide(id: &str, patient: &str, group: &str, tiles: [u32; 2]) -> SetSlide {
        SetSlide {
            id: id.into(),
            uri: String::new(),
            patient: Some(patient.into()),
            group: Some(group.into()),
            held_out: false,
            size: [1000, 1000],
            side: 10.0,
            runs: vec![[0, 2, tiles[0]], [3, 0, tiles[1]]],
            levels: Vec::new(),
            bands: Vec::new(),
        }
    }

    fn set(slides: Vec<SetSlide>) -> TrainingSet {
        let mut set = TrainingSet {
            id: String::new(),
            version: VERSION,
            cut: Cut {
                tile: 64,
                pixel_size_um: 4.0,
                min_tissue: 0.25,
                every_level: false,
                fluorescence: None,
            },
            data: "public".into(),
            slides,
            spread: Vec::new(),
        };
        set.id = set.own_id();
        set
    }

    #[test]
    fn shuffling_moves_each_number_to_a_place_of_its_own() {
        for n in [1, 2, 3, 7, 64, 1000, 4097] {
            let mut seen: Vec<u64> = (0..n).map(|i| shuffled(n, 9, i)).collect();
            if n >= 64 {
                let stayed = seen.iter().enumerate().filter(|(i, v)| *i as u64 == **v);
                assert!(stayed.count() < 12, "{n}");
                assert_ne!(seen[..20], [1, 2].map(|k| shuffled(n, k, 0)));
            }
            seen.sort_unstable();
            assert!(seen.into_iter().eq(0..n), "{n}");
        }
    }

    #[test]
    fn every_kind_is_drawn_equally_often() {
        let s = set(vec![
            slide("a", "1", "lung", [100, 200]),
            slide("b", "2", "lung", [3, 7]),
            slide("c", "3", "colon", [5, 6]),
        ]);
        let count = |balance, steps: u64| {
            let order = Order::new(&s, false, balance, 5).unwrap();
            let mut n = [0; 3];
            let mut each = HashMap::new();
            for i in 0..steps {
                let (slide, k) = order.at(i);
                assert!(k < s.slides[slide as usize].tiles());
                n[slide as usize] += 1;
                *each.entry((slide, k)).or_insert(0) += 1;
            }
            (n, each)
        };
        // One round of every tile, each once.
        let (n, each) = count(Balance::Tiles, 321);
        assert_eq!((n, each.len()), ([300, 10, 11], 321));
        let (n, each) = count(Balance::Slides, 330);
        assert_eq!(n, [110; 3]);
        // Tiles of a slide are used up before any comes again.
        assert!(
            each.iter()
                .all(|((s, _), n)| [1, 11, 10][*s as usize] == *n)
        );
        assert_eq!(count(Balance::Groups, 400).0, [100, 100, 200]);
    }

    #[test]
    fn patients_stay_on_one_side() {
        let source = |_: &str| -> Result<Arc<dyn TileSource>> {
            Ok(Arc::new(SyntheticSource::new(4000, 3000, 512)))
        };
        let entries: Vec<Entry> = (0..12)
            .map(|i| Entry {
                id: format!("s{i}"),
                uri: "x".into(),
                patient: Some(format!("p{}", i / 2)),
                ..Entry::default()
            })
            .collect();
        let cut = Cut {
            tile: 64,
            pixel_size_um: 4.0,
            min_tissue: 0.25,
            every_level: false,
            fluorescence: None,
        };
        let make = |e: &[Entry]| {
            TrainingSet::freeze(e, cut.clone(), 0.3, "public", &source, &|_| {})
                .unwrap()
                .0
        };
        let all = make(&entries);
        let side = |set: &TrainingSet| -> BTreeMap<String, bool> {
            let mut out = BTreeMap::new();
            for s in &set.slides {
                let p = s.patient.clone().unwrap();
                assert_eq!(*out.entry(p).or_insert(s.held_out), s.held_out);
            }
            out
        };
        let sides = side(&all);
        assert!(sides.values().any(|h| *h) && sides.values().any(|h| !*h));
        // The same slides elsewhere are the same set; other slides are not.
        let mut moved = entries.clone();
        moved.iter_mut().for_each(|e| e.uri = "y".into());
        moved.reverse();
        assert_eq!(make(&moved).id, all.id);
        assert_ne!(make(&entries[2..]).id, all.id);

        // A split someone else made is kept, unless it divides a patient.
        let mut told = entries.clone();
        for (i, e) in told.iter_mut().enumerate() {
            e.held_out = Some(i >= 10);
        }
        let held = make(&told).slides.into_iter().filter(|s| s.held_out);
        assert_eq!(held.map(|s| s.id).collect::<Vec<_>>(), ["s10", "s11"]);
        told[9].held_out = Some(true);
        let r = TrainingSet::freeze(&told, cut, 0.3, "public", &source, &|_| {});
        assert!(r.unwrap_err().contains("both"));

        // Changing it afterwards shows.
        let dir = std::env::temp_dir().join(format!("patina-set-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("set.json");
        all.write(&path).unwrap();
        assert_eq!(TrainingSet::read(&path).unwrap(), all);
        let mut other = all.clone();
        other.slides[0].held_out ^= true;
        other.write(&path).unwrap();
        assert!(TrainingSet::read(&path).unwrap_err().contains("changed"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn fluorescence_channels_are_found_by_name_and_scaled() {
        // Tissue in the middle columns of a dim slide. The scanner saw
        // nothing in the last ones.
        const SIDE: u32 = 64;
        let plane = |dim: f32, bright: f32| -> Vec<f32> {
            let of = |i: u32| match i % (SIDE * 8) / SIDE {
                2..=4 => bright,
                7 => 0.0,
                _ => dim,
            };
            (0..SIDE * 8 * SIDE * 4).map(of).collect()
        };
        let slide = |order: &[usize]| {
            let all = [
                ("DAPI", plane(12.0, 150.0)),
                ("Autofluorescence", plane(10.0, 50.0)),
                ("CD8", plane(10.0, 850.0)),
            ];
            let planes = order
                .iter()
                .map(|i| (all[*i].0.to_owned(), all[*i].1.clone()));
            crate::memory::MemorySource::channels(SIDE * 8, SIDE * 4, planes.collect(), Some(0.5))
        };
        // The same channels in another order, and one that has too few.
        let source = |uri: &str| -> Result<Arc<dyn TileSource>> {
            Ok(match uri {
                "a" => Arc::new(slide(&[0, 1, 2])),
                "b" => Arc::new(slide(&[2, 0, 1])),
                "few" => Arc::new(slide(&[0, 1])),
                _ => Arc::new(SyntheticSource::new(4000, 3000, 512)),
            })
        };
        let entries = ["a", "b", "few", "stained"].map(|id| Entry {
            id: id.into(),
            uri: id.into(),
            ..Entry::default()
        });
        let channel = |name: &str, white: f64| crate::fluorescence::Channel {
            name: name.into(),
            white,
        };
        let cut = Cut {
            tile: SIDE as usize,
            pixel_size_um: 0.5,
            min_tissue: 0.25,
            every_level: false,
            fluorescence: Some(Fluorescence {
                channels: vec![channel("cd8", 1000.0), channel("DAPI", 200.0)],
                subtract: Some("Autofluorescence".into()),
            }),
        };
        let freeze = |cut: &Cut, e: &[Entry]| {
            TrainingSet::freeze(e, cut.clone(), 0.0, "public", &source, &|_| {})
        };
        let (set, left) = freeze(&cut, &entries).unwrap();
        let why = [
            ("few", "it has no channel cd8, only DAPI, Autofluorescence"),
            ("stained", "it is brightfield: it has no channels"),
        ];
        assert_eq!(left, why.map(|(a, b)| (a.to_owned(), b.to_owned())));
        assert_eq!(set.slides[0].bands, [2, 0, 1]);
        assert_eq!(set.slides[1].bands, [0, 1, 2]);
        for s in &set.slides {
            assert_eq!(s.runs, [0, 1, 2, 3].map(|row| [row, 2, 3]));
        }
        // (850 - 50) of 1000 and (150 - 50) of 200, as bytes.
        for (got, want) in set.spread.iter().zip([204.0, 128.0]) {
            assert!(
                (got[0] - want / 255.0).abs() < 1e-9 && got[1] < 1e-6,
                "{got:?}"
            );
        }
        let order = Order::new(&set, false, Balance::Slides, 0).unwrap();
        let steps = Steps {
            start: 0,
            end: Some(4),
            rank: 0,
            world: 1,
        };
        let mut out = Vec::new();
        stream(&set, &order, false, steps, &source, &mut out).unwrap();
        let at = out.iter().position(|b| *b == b'\n').unwrap();
        let head: serde_json::Value = serde_json::from_slice(&out[..at]).unwrap();
        assert_eq!(head["channels"], 2);
        assert_eq!(head["fluorescence"]["channels"][1]["name"], "DAPI");
        let body = &out[at + 1..];
        let size = (SIDE * SIDE * 2) as usize;
        assert_eq!(body.len(), 4 * (24 + size));
        for tile in body.chunks_exact(24 + size) {
            assert!(
                tile[24..]
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .all(|p| *p == [204, 128])
            );
        }
        // Without channels these slides are not guessed at.
        let plain = Cut {
            fluorescence: None,
            ..cut.clone()
        };
        let none = freeze(&plain, &entries[..1]).unwrap_err();
        assert!(none.ends_with("name those to train on"), "{none}");
        let every = Cut {
            every_level: true,
            ..cut
        };
        assert!(freeze(&every, &entries).is_err());
    }

    #[test]
    fn stained_tissue_is_told_as_opencv_does() {
        let all = |c: [u8; 3]| stained(&c.repeat(100));
        assert!(all([215, 130, 175]) && all([150, 110, 190]));
        // Glass, a brown pigment (hue 13), a green pen, and too dark.
        assert!(!all([243, 243, 243]) && !all([150, 90, 60]));
        assert!(!all([60, 160, 80]) && !all([60, 30, 90]));
        let mut part = [215, 130, 175].repeat(60);
        part.extend([243u8; 3].repeat(40));
        assert!(!stained(&part), "60% is not more than 60%");
        part[180..183].copy_from_slice(&[215, 130, 175]);
        assert!(stained(&part));
    }

    #[test]
    fn every_level_is_drawn_from_equally_and_where_there_is_tissue() {
        let open = |_: &str| -> Result<Arc<dyn TileSource>> {
            Ok(Arc::new(SyntheticSource::new(12_000, 9_000, 512)))
        };
        let entries = ["a", "b"].map(|id| Entry {
            id: id.into(),
            uri: "x".into(),
            ..Entry::default()
        });
        let cut = Cut {
            tile: 64,
            pixel_size_um: 4.0,
            min_tissue: 0.25,
            every_level: true,
            fluorescence: None,
        };
        let freeze = |cut| {
            let made = TrainingSet::freeze(&entries, cut, 0.0, "public", &open, &|_| {});
            made.unwrap().0
        };
        let set = freeze(cut.clone());
        let levels = set.slides[0].levels.len() as u64;
        assert!(levels >= 3 && set.tiles(false) == 2 * levels);
        // Sets of one pixel size keep the ids they had before levels existed.
        let plain = json!(freeze(Cut {
            every_level: false,
            fluorescence: None,
            ..cut
        }))
        .to_string();
        assert!(!plain.contains("level"));

        let read = |start, end| {
            let order = Order::new(&set, false, Balance::Tiles, 3).unwrap();
            let mut out = Vec::new();
            let steps = Steps {
                start,
                end: Some(end),
                rank: 0,
                world: 1,
            };
            stream(&set, &order, false, steps, &open, &mut out).unwrap();
            let head = out.iter().position(|b| *b == b'\n').unwrap() + 1;
            let (records, rest) = out[head..].as_chunks::<{ 24 + 64 * 64 * 3 }>();
            assert!(rest.is_empty());
            records.iter().map(|r| r.to_vec()).collect::<Vec<_>>()
        };
        let n = 10 * 2 * levels;
        let all = read(0, n);
        assert_eq!(read(17, n), all[17..], "it goes on where it was");
        let mut drawn = HashMap::new();
        for r in &all {
            *drawn.entry(r[8..16].to_vec()).or_insert(0) += 1;
            assert!(stained(&r[24..]));
        }
        assert!(drawn.len() as u64 == 2 * levels && drawn.values().all(|n| *n == 10));
        let mut places: Vec<_> = all.iter().map(|r| &r[24..]).collect();
        places.sort_unstable();
        places.dedup();
        assert!(places.len() as u64 > n * 9 / 10, "{} places", places.len());
    }

    #[test]
    fn a_stream_goes_on_where_it_was_and_splits_between_processes() {
        let real = SyntheticSource::new(4000, 3000, 512);
        let open = |uri: &str| -> Result<Arc<dyn TileSource>> {
            if uri == "gone" {
                return Err("no such file".into());
            }
            Ok(Arc::new(SyntheticSource::new(4000, 3000, 512)))
        };
        let entries = ["a", "b"].map(|id| Entry {
            id: id.into(),
            uri: "x".into(),
            ..Entry::default()
        });
        let cut = Cut {
            tile: 64,
            pixel_size_um: 4.0,
            min_tissue: 0.25,
            every_level: false,
            fluorescence: None,
        };
        let (mut set, _) =
            TrainingSet::freeze(&entries, cut, 0.0, "public", &open, &|_| {}).unwrap();
        let read = |set: &TrainingSet, start, end, rank, world| {
            let order = Order::new(set, false, Balance::Slides, 3).unwrap();
            let mut out = Vec::new();
            let steps = Steps {
                start,
                end: Some(end),
                rank,
                world,
            };
            stream(set, &order, false, steps, &open, &mut out).unwrap();
            let head = out.iter().position(|b| *b == b'\n').unwrap() + 1;
            let mut rest = &out[head..];
            let mut records = Vec::new();
            while !rest.is_empty() {
                let n = |i: usize| u32::from_le_bytes(rest[i..i + 4].try_into().unwrap());
                let len = 24 + n(20) as usize;
                records.push((n(0), n(8), n(12), n(16), rest[24..len].to_vec()));
                rest = &rest[len..];
            }
            records
        };
        let all = read(&set, 0, 150, 0, 1);
        assert_eq!(all.len(), 150);
        assert_eq!(read(&set, 70, 150, 0, 1), all[70..]);
        let mut both = read(&set, 0, 150, 0, 2);
        both.extend(read(&set, 0, 150, 1, 2));
        both.sort_by_key(|r| r.0);
        assert_eq!(both, all);
        // The pixels are the slide's.
        let (_, slide, tile, ok, pixels) = &all[10];
        let [x, y] = set.slides[*slide as usize]
            .grid_corner(u64::from(*tile))
            .unwrap();
        let down = set.slides[0].side / 64.0;
        let t = read_region(&real, x, y, 64, 64, down, Bands::All, 255.0).unwrap();
        assert_eq!(*ok, 1);
        assert!(
            t.data
                .iter()
                .map(|v| v.round() as u8)
                .eq(pixels.iter().copied())
        );
        // A slide that is gone costs its tiles and no others.
        set.slides[1].uri = "gone".into();
        let some = read(&set, 0, 40, 0, 1);
        for (a, b) in some.iter().zip(&all) {
            assert_eq!(a.3, u32::from(a.1 == 0));
            assert!(a.3 == 0 || a == b);
        }
        assert_eq!(some.iter().filter(|r| r.3 == 0).count(), 20);
    }
}
