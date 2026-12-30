//! Slide QC of a multiplex slide: reads the pixels for the rules in
//! [`patina_core::multiplex_qc`].
//!
//! The rules are those of `e2e/mxif-qc-benchmark/rules.py`, which has their
//! scores; `parity.py` beside it compares the two. In short:
//!
//! - **tissue** is where the nuclear stain and the autofluorescence have
//!   texture at 4 µm per pixel. Glass, haze and glow are smooth. So is tissue
//!   far out of focus, but its nuclear stain keeps a coarse pattern at 16 µm
//!   per pixel, by which it is told from glass (`far.py` has the scores).
//! - brightness is measured against the slide itself: 0 is empty glass, 1 is
//!   the middle of the slide's tissue in that channel.
//! - the tissue is cut into **areas** of 333 µm. Each rule gives an area a
//!   number, less the middle of the slide's areas. So a fault that covers the
//!   whole slide, such as a marker that failed everywhere, is not found.

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use patina_core::multiplex_qc::{
    AREA_UM, FAR_BLUR, FAULTS, Found, Picked, SAMPLE, Settings, Summary, WIDE_BLUR, next,
};
use patina_core::{Channels, TileData, TileKey, TileSource, markers};
use serde::{Deserialize, Serialize};

use crate::qc::{Rings, outlines};

/// Pixel size the rules read, µm, and the coarsest that will do.
const FINE_UM: f64 = 0.5;
pub const COARSEST_UM: f64 = 0.75;
/// Pixels of an area at [`FINE_UM`] and at twice that, and of a block.
const SIDE: usize = 666;
const HALF: usize = SIDE / 2;
const CELL: usize = 37;
const BLOCKS: usize = HALF / CELL;
/// Tissue is found on pixels of about this size, then thinned by [`THIN`].
const LOW_UM: f64 = 4.0;
const THIN: usize = 4;
/// How strong the coarse pattern of tissue far out of focus is at least, as a
/// share of what is usual in the slide's tissue.
const SOFT: f32 = 0.35;
/// Share of an area that must be tissue for it to be looked at.
const MIN_COVER: f64 = 0.5;

/// A multiplex slide's channels, by what the rules need of them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Bands {
    pub names: Vec<String>,
    pub nuclear: usize,
    pub autofluorescence: Option<usize>,
}

fn is_autofluorescence(name: &str) -> bool {
    let name = name.to_lowercase();
    // "Sample AF", as Akoya's scanners name it.
    if name
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|w| w == "af")
    {
        return true;
    }
    let n: String = name.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    n.contains("autofluor") || (n.starts_with("af") && n[2..].parse::<u32>().is_ok())
}

impl Bands {
    /// From the slide's channel names, or as the settings name them.
    pub fn of(names: &[String], s: &Settings) -> Result<Self, String> {
        let named = |want: &str| {
            names
                .iter()
                .position(|n| n.eq_ignore_ascii_case(want))
                .ok_or_else(|| {
                    format!(
                        "the slide has no channel {want:?}; it has {}",
                        names.join(", ")
                    )
                })
        };
        let nuclear = if s.nuclear.is_empty() {
            let i = markers::nuclear_channel(names);
            if !names.get(i).is_some_and(|n| markers::parse_name(n).nuclear) {
                return Err(format!(
                    "no nuclear channel found among {}: name it in the settings",
                    names.join(", ")
                ));
            }
            i
        } else {
            named(&s.nuclear)?
        };
        let autofluorescence = if s.autofluorescence.is_empty() {
            names.iter().position(|n| is_autofluorescence(n))
        } else {
            Some(named(&s.autofluorescence)?)
        };
        if let Some(m) = s
            .markers
            .iter()
            .find(|m| !names.iter().any(|n| n.eq_ignore_ascii_case(m)))
        {
            named(m)?;
        }
        Ok(Self {
            names: names.to_vec(),
            nuclear,
            autofluorescence,
        })
    }

    /// The channels that are markers.
    pub fn markers(&self) -> impl Iterator<Item = usize> + '_ {
        (0..self.names.len()).filter(|i| *i != self.nuclear && Some(*i) != self.autofluorescence)
    }
}

/// How bright a channel is on glass, in the middle of the tissue (above
/// glass) and in bright tissue (above glass).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Level {
    pub glass: f32,
    pub middle: f32,
    pub bright: f32,
}

/// The rules' numbers for one area, and for each marker where the rule is
/// about one marker.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Numbers {
    /// By the fault's place in [`FAULTS`].
    pub all: [f64; 8],
    /// How little fine detail the area has as a whole. `all` compares its
    /// blocks with each other, so blur over most of the area shows here only.
    pub dull: f64,
    /// The same for blur so strong that `dull` has no detail left to go by:
    /// detail of 1.5 to 3 µm against 4 to 16 µm.
    pub far: f64,
    pub specks: Vec<(usize, f64)>,
    pub weak: Vec<(usize, f64)>,
}

/// What was found on a slide.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Report {
    pub summary: Summary,
    pub settings: Settings,
    /// Tissue outlines, level-0 pixels.
    pub tissue: Vec<Rings>,
    /// Outlines of a fault: its key, and its marker when it is one marker's.
    pub faults: Vec<(String, Option<String>, Rings)>,
}

// ---- small image tools, as in SciPy ----

/// Gaussian blur of a `w`-wide image; edges are mirrored (SciPy's `reflect`).
fn gauss(a: &[f32], w: usize, sigma: f64) -> Vec<f32> {
    let r = (4.0 * sigma + 0.5) as usize;
    let mut k: Vec<f32> = (0..=r)
        .map(|i| (-0.5 * (i as f64 / sigma).powi(2)).exp() as f32)
        .collect();
    let sum = k[0] + 2.0 * k[1..].iter().sum::<f32>();
    k.iter_mut().for_each(|v| *v /= sum);
    let h = a.len() / w;
    let mirror = |i: isize, n: usize| -> usize {
        let n = n as isize;
        let m = i.rem_euclid(2 * n);
        (if m < n { m } else { 2 * n - 1 - m }) as usize
    };
    // Down the columns, a row at a time, so the memory is read in order.
    let mut mid = vec![0f32; a.len()];
    for y in 0..h {
        let out = &mut mid[y * w..][..w];
        for (o, v) in out.iter_mut().zip(&a[y * w..][..w]) {
            *o = v * k[0];
        }
        for (d, kd) in k.iter().enumerate().skip(1) {
            let up = &a[mirror(y as isize - d as isize, h) * w..][..w];
            let down = &a[mirror((y + d) as isize, h) * w..][..w];
            for ((o, u), v) in out.iter_mut().zip(up).zip(down) {
                *o += (u + v) * kd;
            }
        }
    }
    // Along the rows, over a copy with its mirrored ends.
    let mut out = vec![0f32; a.len()];
    let mut line = vec![0f32; w + 2 * r];
    for (row, o) in mid.chunks_exact(w).zip(out.chunks_exact_mut(w)) {
        for (i, v) in line.iter_mut().enumerate() {
            *v = row[mirror(i as isize - r as isize, w)];
        }
        for (v, x) in o.iter_mut().zip(&line[r..]) {
            *v = x * k[0];
        }
        for (d, kd) in k.iter().enumerate().skip(1) {
            let (left, right) = (&line[r - d..], &line[r + d..]);
            for ((v, l), x) in o.iter_mut().zip(left).zip(right) {
                *v += (l + x) * kd;
            }
        }
    }
    out
}

fn minus(a: &[f32], b: &[f32]) -> Vec<f32> {
    a.iter().zip(b).map(|(x, y)| x - y).collect()
}

/// NumPy's percentile (linear); reorders `v`.
fn percentile(v: &mut [f32], q: f64) -> f32 {
    if v.is_empty() {
        return 0.0;
    }
    let at = (v.len() - 1) as f64 * q / 100.0;
    let lo = at as usize;
    let (_, a, rest) = v.select_nth_unstable_by(lo, f32::total_cmp);
    let a = *a;
    let b = rest.iter().copied().min_by(f32::total_cmp).unwrap_or(a);
    a + (b - a) * (at - lo as f64) as f32
}

fn median(v: &[f32]) -> f32 {
    let mut v: Vec<f32> = v.iter().copied().filter(|x| x.is_finite()).collect();
    if v.is_empty() {
        return f32::NAN;
    }
    percentile(&mut v, 50.0)
}

/// A value for each block of an image [`HALF`] wide.
fn blocks(a: &[f32], f: &mut dyn FnMut(&mut [f32]) -> f32) -> Vec<f32> {
    let mut out = Vec::with_capacity(BLOCKS * BLOCKS);
    let mut buf = Vec::with_capacity(CELL * CELL);
    for by in 0..BLOCKS {
        for bx in 0..BLOCKS {
            buf.clear();
            for y in 0..CELL {
                buf.extend_from_slice(&a[(by * CELL + y) * HALF + bx * CELL..][..CELL]);
            }
            out.push(f(&mut buf));
        }
    }
    out
}

fn mean(v: &mut [f32]) -> f32 {
    v.iter().sum::<f32>() / v.len() as f32
}

fn spread(v: &mut [f32]) -> f32 {
    let m = mean(v);
    (v.iter().map(|x| (x - m).powi(2)).sum::<f32>() / v.len() as f32).sqrt()
}

/// The `k`th highest of the blocks that count, so that one odd block is not a
/// finding.
fn top(v: &[f32], on: &[bool], k: usize) -> f64 {
    let mut v: Vec<f32> = v
        .iter()
        .zip(on)
        .filter(|(x, on)| **on && x.is_finite())
        .map(|(x, _)| *x)
        .collect();
    if v.len() < k {
        return 0.0;
    }
    v.sort_by(|a, b| b.total_cmp(a));
    f64::from(v[k - 1])
}

/// Takes the median of the blocks that are tissue from all, and returns it.
fn less_median(v: &mut [f32], on: &[bool]) -> f32 {
    let inside: Vec<f32> = v.iter().zip(on).filter(|x| *x.1).map(|x| *x.0).collect();
    let m = median(&inside);
    if m.is_finite() {
        v.iter_mut().for_each(|x| *x -= m);
    }
    m
}

/// A block darker than this share of ordinary tissue, in the nuclear stain and
/// autofluorescence both, may be glass.
const GLASS: f32 = 0.25;

/// The eight rules on one area: every channel, [`SIDE`] pixels square at 0.5 µm.
/// `on` says which blocks are tissue.
pub fn measure(px: &[Vec<f32>], levels: &[Level], bands: &Bands, on: &[bool]) -> Numbers {
    let n = px.len();
    let above: Vec<Vec<f32>> = px
        .iter()
        .zip(levels)
        .map(|(p, l)| p.iter().map(|v| v - l.glass).collect())
        .collect();
    let a: Vec<Vec<f32>> = above
        .iter()
        .map(|p| {
            let mut out = vec![0f32; HALF * HALF];
            for (y, row) in p.as_chunks::<SIDE>().0.iter().enumerate() {
                let line = &mut out[y / 2 * HALF..][..HALF];
                for (o, two) in line.iter_mut().zip(row.as_chunks::<2>().0) {
                    *o += (two[0] + two[1]) / 4.0;
                }
            }
            out
        })
        .collect();
    let mut r = Numbers::default();
    let d = bands.nuclear;
    let dense: Vec<usize> = std::iter::once(d).chain(bands.autofluorescence).collect();
    // Each channel's brightness in a block.
    let here: Vec<Vec<f32>> = a
        .iter()
        .zip(levels)
        .map(|(p, l)| blocks(p, &mut |v| ((mean(v) / l.middle).max(0.0) + 0.1).ln()))
        .collect();
    // Glass beside the tissue is neither dim nor out of focus, and the tissue's
    // edge has a coarse step without fine detail. Both are left out of those two.
    let lit: Vec<bool> = (0..BLOCKS * BLOCKS)
        .map(|i| on[i] && dense.iter().any(|b| here[*b][i] > (GLASS + 0.1).ln()))
        .collect();
    let inside: Vec<bool> = (0..BLOCKS * BLOCKS)
        .map(|i| {
            let (x, y) = (i % BLOCKS, i / BLOCKS);
            lit[i]
                && (x == 0 || lit[i - 1])
                && (x + 1 == BLOCKS || lit[i + 1])
                && (y == 0 || lit[i - BLOCKS])
                && (y + 1 == BLOCKS || lit[i + BLOCKS])
        })
        .collect();

    // Blur: fine detail against coarse, where there is any detail.
    let mut sharp: Vec<Vec<f32>> = Vec::new();
    let mut whole: Vec<f64> = Vec::new();
    let mut far: Vec<f64> = Vec::new();
    for &b in &dense {
        let x = gauss(&a[b], HALF, 0.6);
        let fine = blocks(&minus(&x, &gauss(&x, HALF, 1.2)), &mut spread);
        let coarse = blocks(
            &minus(&gauss(&x, HALF, 2.0), &gauss(&x, HALF, 8.0)),
            &mut spread,
        );
        let mut v: Vec<f32> = fine
            .iter()
            .zip(&coarse)
            .map(|(f, c)| {
                if *c < 0.06 * levels[b].bright {
                    f32::NAN
                } else {
                    (f + 0.02).ln() - (c + 0.1).ln()
                }
            })
            .collect();
        let m = less_median(&mut v, &inside);
        if m.is_finite() {
            whole.push(f64::from(m));
        }
        sharp.push(v);

        let detail = |s: f64, t: f64| minus(&gauss(&a[b], HALF, s), &gauss(&a[b], HALF, t));
        let mid = blocks(&detail(1.5, 3.0), &mut spread);
        let coarse = blocks(&detail(4.0, 16.0), &mut spread);
        let v: Vec<f32> = (0..BLOCKS * BLOCKS)
            .filter(|i| inside[*i] && coarse[*i] >= 0.015 * levels[b].bright)
            .map(|i| (mid[i] + 0.1).ln() - (coarse[i] + 0.1).ln())
            .collect();
        if v.len() > BLOCKS {
            far.push(f64::from(median(&v)));
        }
    }
    let dull: Vec<f32> = (0..BLOCKS * BLOCKS)
        .map(|i| {
            let v: Vec<f32> = sharp
                .iter()
                .map(|s| s[i])
                .filter(|x| x.is_finite())
                .collect();
            -v.iter().sum::<f32>() / v.len() as f32
        })
        .collect();
    r.all[0] = top(&dull, &inside, 5);
    r.dull = -whole.iter().sum::<f64>() / whole.len() as f64;
    r.far = -far.iter().sum::<f64>() / far.len() as f64;

    // Brightness against the area's middle.
    let step: Vec<Vec<f32>> = here
        .iter()
        .map(|h| {
            let mut s = h.clone();
            less_median(&mut s, on);
            s
        })
        .collect();
    let per_block =
        |f: &dyn Fn(usize) -> f32| -> Vec<f32> { (0..BLOCKS * BLOCKS).map(f).collect() };
    if let Some(af) = bands.autofluorescence {
        r.all[1] = top(&per_block(&|i| step[d][i].min(step[af][i])), on, 3);
        r.all[6] = top(&per_block(&|i| -here[af][i]), on, 3);
    }

    // Debris: bright in the channel where it is least bright.
    let mut least = vec![f32::MAX; HALF * HALF];
    for (p, l) in a.iter().zip(levels) {
        for (o, v) in least.iter_mut().zip(p) {
            *o = o.min(v.max(0.0) / l.bright);
        }
    }
    r.all[2] = top(&blocks(&least, &mut |v| percentile(v, 95.0)), on, 3);

    // Glow.
    let wide = gauss(&a[d], HALF, 12.0);
    let highest = &mut |v: &mut [f32]| v.iter().copied().fold(f32::MIN, f32::max);
    let glow: Vec<f32> = blocks(&wide, highest)
        .iter()
        .map(|v| v / levels[d].bright)
        .collect();
    r.all[3] = top(&glow, on, 3);

    // Specks: small peaks in one marker and in no other channel.
    let (mut small, mut large) = (Vec::new(), Vec::new());
    for (p, l) in above.iter().zip(levels) {
        let g3 = gauss(p, SIDE, 3.0);
        let over = |v: Vec<f32>| -> Vec<f32> { v.into_iter().map(|x| x / l.bright).collect() };
        small.push(over(minus(&gauss(p, SIDE, 1.2), &g3)));
        large.push(over(minus(&g3, &gauss(p, SIDE, 12.0))));
    }
    for b in bands.markers() {
        let s = &small[b];
        let mut spots = 0usize;
        for y in 0..SIDE {
            for x in 0..SIDE {
                let i = y * SIDE + x;
                let v = s[i];
                if v <= 0.1 || v <= large[b][i] {
                    continue;
                }
                let block =
                    (y / 2 / CELL).min(BLOCKS - 1) * BLOCKS + (x / 2 / CELL).min(BLOCKS - 1);
                if !on[block] {
                    continue;
                }
                let peak = (y.saturating_sub(3)..(y + 4).min(SIDE)).all(|yy| {
                    s[yy * SIDE + x.saturating_sub(3)..yy * SIDE + (x + 4).min(SIDE)]
                        .iter()
                        .all(|o| *o <= v)
                });
                if peak && (0..n).all(|o| o == b || small[o][i] < 0.3 * v) {
                    spots += 1;
                }
            }
        }
        r.specks.push((b, (spots as f64).ln_1p()));
    }
    r.all[4] = r.specks.iter().map(|s| s.1).fold(0.0, f64::max);

    // Dim: every channel but one is darker than around it.
    if n > 1 {
        let dim = per_block(&|i| {
            let mut v: Vec<f32> = step.iter().map(|s| s[i]).collect();
            v.sort_by(f32::total_cmp);
            -v[n - 2]
        });
        r.all[5] = top(&dim, &inside, 5);
    }

    // Weak stain: a marker's background falls and the autofluorescence doesn't.
    if let Some(af) = bands.autofluorescence {
        let floor = |b: usize| {
            let unit = levels[b].middle;
            let mut v = blocks(&a[b], &mut |v| {
                ((percentile(v, 25.0) / unit).max(0.0) + 0.1).ln()
            });
            less_median(&mut v, on);
            v
        };
        let still = floor(af);
        for b in bands.markers() {
            let low = floor(b);
            r.weak
                .push((b, top(&per_block(&|i| still[i] - low[i]), on, 5)));
        }
        r.all[7] = r.weak.iter().map(|w| w.1).fold(f64::MIN, f64::max);
    }
    r
}

/// The channels' brightness and the tissue at low power.
struct Low {
    /// One flag per [`THIN`]th low-power pixel.
    tissue: Vec<bool>,
    width: usize,
    height: usize,
    /// Level-0 pixels per flag.
    down: f64,
    levels: Vec<Level>,
}

fn grow_or_shrink(m: &[bool], w: usize, times: usize, grow: bool) -> Vec<bool> {
    let mut m = m.to_vec();
    let h = m.len() / w;
    for _ in 0..times {
        let was = m.clone();
        // Outside the image counts as empty, as in SciPy.
        let at = |x: isize, y: isize| {
            x >= 0
                && y >= 0
                && (x as usize) < w
                && (y as usize) < h
                && was[y as usize * w + x as usize]
        };
        for y in 0..h as isize {
            for x in 0..w as isize {
                let five =
                    [(0, 0), (1, 0), (-1, 0), (0, 1), (0, -1)].map(|(a, b)| at(x + a, y + b));
                m[y as usize * w + x as usize] = if grow {
                    five.contains(&true)
                } else {
                    !five.contains(&false)
                };
            }
        }
    }
    m
}

fn opened(m: &[bool], w: usize, times: usize) -> Vec<bool> {
    grow_or_shrink(&grow_or_shrink(m, w, times, false), w, times, true)
}

/// Otsu's threshold over 256 bins.
fn otsu(v: &[f32]) -> f32 {
    let (lo, hi) = v
        .iter()
        .fold((f32::MAX, f32::MIN), |(a, b), x| (a.min(*x), b.max(*x)));
    if hi <= lo {
        return hi;
    }
    let width = f64::from(hi - lo) / 256.0;
    let mut n = [0f64; 256];
    for x in v {
        n[((f64::from(x - lo) / width) as usize).min(255)] += 1.0;
    }
    let mid = |i: usize| f64::from(lo) + (i as f64 + 0.5) * width;
    let total: f64 = n.iter().sum();
    let sum: f64 = (0..256).map(|i| n[i] * mid(i)).sum();
    let (mut w1, mut s1, mut best, mut at) = (0.0, 0.0, -1.0, 0);
    for (i, k) in n.iter().enumerate().take(255) {
        w1 += k;
        s1 += k * mid(i);
        let w2 = total - w1;
        if w1 > 0.0 && w2 > 0.0 {
            let v = w1 * w2 * (s1 / w1 - (sum - s1) / w2).powi(2);
            if v > best {
                (best, at) = (v, i);
            }
        }
    }
    mid(at) as f32
}

fn um(src: &dyn TileSource) -> Result<f64, String> {
    src.info()
        .microns_per_pixel
        .filter(|m| *m > 0.0)
        .ok_or_else(|| "the slide states no pixel size, which these checks need".into())
}

/// One tile's planes, by channel, as numbers.
fn tile(
    src: &dyn TileSource,
    key: TileKey,
    channels: usize,
) -> Result<(usize, Vec<Vec<f32>>), String> {
    let t = pollster::block_on(src.tile(key)).map_err(|e| e.to_string())?;
    let TileData::Channels {
        pixel_type,
        channels: have,
        planes,
    } = &t.data
    else {
        return Err("a tile that is not multichannel".into());
    };
    let size = (t.width * t.height) as usize;
    let mut out = vec![Vec::new(); channels];
    for (c, p) in have.iter().zip(planes) {
        if let Some(o) = out.get_mut(*c as usize) {
            *o = (0..size).map(|i| pixel_type.sample(p, i)).collect();
        }
    }
    if out.iter().any(Vec::is_empty) {
        return Err("a tile that lacks a channel".into());
    }
    Ok((t.width as usize, out))
}

/// Run `f` on every item of `0..n` on several threads, until one fails.
fn each<T: Send>(
    n: usize,
    f: &(dyn Fn(usize) -> Result<T, String> + Sync),
) -> Result<Vec<T>, String> {
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(8));
    let (at, stop) = (AtomicUsize::new(0), AtomicBool::new(false));
    let done: Mutex<Vec<(usize, T)>> = Mutex::new(Vec::with_capacity(n));
    let failed = Mutex::new(None);
    std::thread::scope(|s| {
        for _ in 0..threads.min(n.max(1)) {
            s.spawn(|| {
                while !stop.load(Ordering::Relaxed) {
                    let i = at.fetch_add(1, Ordering::Relaxed);
                    if i >= n {
                        return;
                    }
                    match f(i) {
                        Ok(v) => done.lock().unwrap_or_else(|e| e.into_inner()).push((i, v)),
                        Err(e) => {
                            stop.store(true, Ordering::Relaxed);
                            *failed.lock().unwrap_or_else(|e| e.into_inner()) = Some(e);
                        }
                    }
                }
            });
        }
    });
    if let Some(e) = failed.into_inner().unwrap_or_else(|e| e.into_inner()) {
        return Err(e);
    }
    let mut done = done.into_inner().unwrap_or_else(|e| e.into_inner());
    done.sort_by_key(|d| d.0);
    Ok(done.into_iter().map(|d| d.1).collect())
}

/// The mean of each [`THIN`] x [`THIN`] pixels; at the far edges, of those there are.
fn thinned(p: &[f32], w: usize, tw: usize, th: usize) -> Vec<f32> {
    let (mut sum, mut n) = (vec![0f32; tw * th], vec![0f32; tw * th]);
    for (y, line) in p.chunks_exact(w).enumerate() {
        for (x, v) in line.iter().enumerate() {
            let i = y / THIN * tw + x / THIN;
            sum[i] += v;
            n[i] += 1.0;
        }
    }
    sum.iter().zip(&n).map(|(s, n)| s / n.max(1.0)).collect()
}

/// The values of `v` where `m` holds.
fn pick(v: &[f32], m: &[bool]) -> Vec<f32> {
    v.iter().zip(m).filter(|x| *x.1).map(|x| *x.0).collect()
}

fn low(src: &dyn TileSource, bands: &Bands) -> Result<Low, String> {
    let (info, um) = (src.info(), um(src)?);
    let n = bands.names.len();
    let level = info.best_level_for_downsample(LOW_UM / um);
    let lv = info
        .levels
        .get(level as usize)
        .ok_or("a slide with no pixels")?;
    let k = ((LOW_UM / um / lv.downsample).round() as usize).max(1);
    let (w, h) = (lv.width as usize / k, lv.height as usize / k);
    let (tw, th) = (w.div_ceil(THIN), h.div_ceil(THIN));
    if tw < 8 || th < 8 {
        return Err("too small a slide to check".into());
    }
    // Two channels whole, for their texture, and every THINth pixel of all.
    let keep: Vec<usize> = std::iter::once(bands.nuclear)
        .chain(bands.autofluorescence)
        .collect();
    let mut whole = vec![vec![0f32; w * h]; keep.len()];
    let mut thin = vec![vec![0f32; tw * th]; n];
    let (cols, rows) = info.tile_grid(level).ok_or("a slide with no tiles")?;
    let area = (k * k) as f32;
    // Row by row of tiles, so that only one row is in memory at a time.
    for row in 0..rows {
        let tiles = each(cols as usize, &|c| {
            tile(src, TileKey::new(level, c as u64, row), n)
        })?;
        for (c, (wide, planes)) in tiles.iter().enumerate() {
            let key = TileKey::new(level, c as u64, row);
            let (x0, y0, _, _) = info.tile_bounds(key).ok_or("a tile off the slide")?;
            for (b, p) in planes.iter().enumerate() {
                let full = keep.iter().position(|q| *q == b);
                for (ty, line) in p.chunks_exact(*wide).enumerate() {
                    let y = (y0 as usize + ty) / k;
                    if y >= h || (full.is_none() && !y.is_multiple_of(THIN)) {
                        continue;
                    }
                    for (tx, v) in line.iter().enumerate() {
                        let x = (x0 as usize + tx) / k;
                        if x >= w {
                            break;
                        }
                        if let Some(f) = full {
                            whole[f][y * w + x] += v / area;
                        }
                        if y.is_multiple_of(THIN) && x.is_multiple_of(THIN) {
                            thin[b][y / THIN * tw + x / THIN] += v / area;
                        }
                    }
                }
            }
        }
    }
    // Where the scanner took pictures: elsewhere the file says 0.
    let any: Vec<bool> = (0..tw * th)
        .map(|i| thin.iter().any(|p| p[i] > 0.0))
        .collect();
    let scan = grow_or_shrink(&opened(&any, tw, 2), tw, 4, false);
    let step = lv.downsample * k as f64;
    let sharper = LOW_UM / (um * step);
    // How bright the kept channels are, and the nuclear stain's coarse pattern.
    let wide = 2.0 * sharper;
    let mean: Vec<Vec<f32>> = whole.iter().map(|p| thinned(p, w, tw, th)).collect();
    let light: Vec<Vec<f32>> = mean.iter().map(|p| gauss(p, tw, wide)).collect();
    let mut coarse = minus(&mean[0], &light[0]);
    coarse.iter_mut().for_each(|v| *v = v.abs());
    let coarse = gauss(&coarse, tw, wide);
    let mut sum = vec![0f32; tw * th];
    for p in whole {
        let mut s = minus(&p, &gauss(&p, w, 2.0 * sharper));
        s.iter_mut().for_each(|v| *v = v.abs());
        let s = gauss(&s, w, 6.0 * sharper);
        let s: Vec<f32> = (0..tw * th)
            .map(|i| s[i / tw * THIN * w + i % tw * THIN])
            .collect();
        let mut inside: Vec<f32> = s.iter().zip(&scan).filter(|x| *x.1).map(|x| *x.0).collect();
        let (lo, hi) = (percentile(&mut inside, 5.0), percentile(&mut inside, 99.5));
        for (o, v) in sum.iter_mut().zip(&s) {
            *o += ((v - lo) / (hi - lo).max(f32::EPSILON)).clamp(0.0, 1.0);
        }
    }
    sum.iter_mut().for_each(|v| *v = v.sqrt());
    let inside: Vec<f32> = sum
        .iter()
        .zip(&scan)
        .filter(|x| *x.1)
        .map(|x| *x.0)
        .collect();
    let cut = otsu(&inside);
    let m: Vec<bool> = sum.iter().zip(&scan).map(|(v, s)| *s && *v > cut).collect();
    let tissue = opened(&m, tw, 3);
    let levels: Vec<Level> = thin
        .iter()
        .map(|p| {
            let mut seen: Vec<f32> = p.iter().copied().filter(|v| *v > 0.0).collect();
            let mut t: Vec<f32> = p
                .iter()
                .zip(&tissue)
                .filter(|x| *x.1)
                .map(|x| *x.0)
                .collect();
            let glass = percentile(&mut seen, 5.0);
            let bright = percentile(&mut t, 99.0);
            // On 8-bit slides the least differences are 1 and 5 grey levels.
            Level {
                glass,
                middle: (percentile(&mut t, 50.0) - glass)
                    .max(bright / 255.0)
                    .max(f32::MIN_POSITIVE),
                bright: (bright - glass)
                    .max(bright * 5.0 / 255.0)
                    .max(f32::MIN_POSITIVE),
            }
        })
        .collect();
    // The levels above are those of tissue in focus. Tissue far out of focus
    // joins it here, or it would be left out without a word (#894). Glowing
    // drops and dirt on the glass have a coarse pattern too, but are brighter
    // than tissue or lack its autofluorescence.
    let among = |v: &[f32], q: f64| percentile(&mut pick(v, &tissue), q);
    let least = SOFT * among(&coarse, 50.0);
    let limits: Vec<(f32, f32)> = keep
        .iter()
        .zip(&light)
        .enumerate()
        .map(|(i, (b, l))| {
            let glass = levels[*b].glass;
            let dim = match i {
                0 => f32::MIN,
                _ => glass + GLASS * (among(l, 50.0) - glass),
            };
            (dim, among(l, 99.0))
        })
        .collect();
    let like_tissue = |i: usize| {
        let mut each = light.iter().zip(&limits);
        scan[i] && coarse[i] > least && each.all(|(l, (a, b))| (*a..*b).contains(&l[i]))
    };
    let m: Vec<bool> = (0..tw * th).map(|i| tissue[i] || like_tissue(i)).collect();
    let soft = opened(&m, tw, 3);
    let tissue = tissue.iter().zip(&soft).map(|(a, b)| *a || *b).collect();
    Ok(Low {
        tissue,
        width: tw,
        height: th,
        down: step * THIN as f64,
        levels,
    })
}

/// An area's pixels in every channel at [`FINE_UM`], from its corner in
/// level-0 pixels.
fn area(src: &dyn TileSource, n: usize, x: f64, y: f64) -> Result<Vec<Vec<f32>>, String> {
    let (info, um) = (src.info(), um(src)?);
    let level = info.best_level_for_downsample(FINE_UM / um);
    let down = info
        .levels
        .get(level as usize)
        .ok_or("no level")?
        .downsample;
    // Level pixels to a pixel of the area.
    let f = FINE_UM / um / down;
    let (x, y) = (x / down, y / down);
    let of = |i: usize, from: f64| -> usize { ((i as f64 + 0.5) * f + from) as usize };
    let ts = info.tile_size as usize;
    let mut out = vec![vec![0f32; SIDE * SIDE]; n];
    let mut count = vec![0u16; SIDE * SIDE];
    // Each level pixel goes to the area's pixel it lies in; with coarser
    // pixels than the rules read, each is used more than once.
    let (x1, y1) = (of(SIDE - 1, x), of(SIDE - 1, y));
    for row in y as usize / ts..=y1 / ts {
        for col in x as usize / ts..=x1 / ts {
            let key = TileKey::new(level, col as u64, row as u64);
            if info.tile_bounds(key).is_none() {
                continue;
            }
            let (wide, planes) = tile(src, key, n)?;
            let high = planes[0].len() / wide;
            if f <= 1.0001 {
                for oy in 0..SIDE {
                    let ty = of(oy, y).wrapping_sub(row * ts);
                    if ty >= high {
                        continue;
                    }
                    for ox in 0..SIDE {
                        let tx = of(ox, x).wrapping_sub(col * ts);
                        if tx < wide {
                            for (o, p) in out.iter_mut().zip(&planes) {
                                o[oy * SIDE + ox] = p[ty * wide + tx];
                            }
                            count[oy * SIDE + ox] = 1;
                        }
                    }
                }
            } else {
                let to = |i: usize, from: f64| ((i as f64 + 0.5 - from) / f).floor();
                for ty in 0..high {
                    let oy = to(row * ts + ty, y);
                    if oy < 0.0 || oy >= SIDE as f64 {
                        continue;
                    }
                    for tx in 0..wide {
                        let ox = to(col * ts + tx, x);
                        if ox < 0.0 || ox >= SIDE as f64 {
                            continue;
                        }
                        let i = oy as usize * SIDE + ox as usize;
                        for (o, p) in out.iter_mut().zip(&planes) {
                            o[i] += p[ty * wide + tx];
                        }
                        count[i] += 1;
                    }
                }
            }
        }
    }
    for o in &mut out {
        for (v, c) in o.iter_mut().zip(&count) {
            *v /= f32::from((*c).max(1));
        }
    }
    Ok(out)
}

/// The channels' names, when the slide is one these checks can read.
fn names(src: &dyn TileSource) -> Result<Vec<String>, String> {
    let info = src.info();
    let Channels::Multi { channels, .. } = &info.channels else {
        return Err("these checks read multiplex slides only".into());
    };
    if channels.len() < 2 {
        return Err("these checks need a nuclear stain and at least one marker".into());
    }
    let um = um(src)?;
    if um > COARSEST_UM {
        return Err(format!(
            "these checks need pixels of {COARSEST_UM} µm or less; the slide's are {um:.2} µm"
        ));
    }
    Ok(channels.iter().map(|c| c.name.clone()).collect())
}

/// Check a slide. `progress` hears the share done and may say to stop.
pub fn check(
    src: &dyn TileSource,
    settings: &Settings,
    progress: &(dyn Fn(f32) -> bool + Sync),
) -> Result<Report, String> {
    let names = names(src)?;
    let bands = Bands::of(&names, settings)?;
    let um = um(src)?;
    let low = low(src, &bands)?;
    if !progress(0.1) {
        return Err("stopped".into());
    }
    let side = AREA_UM / um;
    let (w, h) = (src.info().width() as f64, src.info().height() as f64);
    let (cols, rows) = ((w / side) as usize, (h / side) as usize);
    // Areas with enough tissue, and which of their blocks are tissue.
    let mut areas: Vec<(usize, usize, Vec<bool>)> = Vec::new();
    for row in 0..rows {
        for col in 0..cols {
            let on: Vec<bool> = (0..BLOCKS * BLOCKS)
                .map(|i| {
                    let at = |k: usize, i: usize| {
                        ((k as f64 + (i as f64 + 0.5) / BLOCKS as f64) * side / low.down) as usize
                    };
                    let (x, y) = (at(col, i % BLOCKS), at(row, i / BLOCKS));
                    x < low.width && y < low.height && low.tissue[y * low.width + x]
                })
                .collect();
            let cover = on.iter().filter(|o| **o).count() as f64 / on.len() as f64;
            if cover >= MIN_COVER {
                areas.push((col, row, on));
            }
        }
    }
    if areas.is_empty() {
        return Err("no tissue found on the slide".into());
    }
    let done = AtomicUsize::new(0);
    let numbers = each(areas.len(), &|i| {
        let (col, row, on) = &areas[i];
        let px = area(src, names.len(), *col as f64 * side, *row as f64 * side)?;
        let r = measure(&px, &low.levels, &bands, on);
        let n = done.fetch_add(1, Ordering::Relaxed) + 1;
        if progress(0.1 + 0.9 * n as f32 / areas.len() as f32) {
            Ok(r)
        } else {
            Err("stopped".into())
        }
    })?;
    let found = judge(&numbers, &bands, settings);
    let mut s = Summary {
        made_with: settings.fingerprint(),
        tissue_mm2: {
            let n = low.tissue.iter().filter(|t| **t).count() as f64;
            let v = n * (low.down * um / 1000.0).powi(2);
            (v * 100.0).round() / 100.0
        },
        areas: areas.len(),
        flagged: found.iter().filter(|f| !f.is_empty()).count(),
        side,
        ..Summary::default()
    };
    for f in found.iter().flatten() {
        *s.faults.entry(f.fault.clone()).or_default() += 1;
    }
    let cared: Vec<usize> = bands
        .markers()
        .filter(|b| settings.cares_for(&names[*b]))
        .collect();
    for b in &cared {
        let spoilt = |f: &Found| f.markers.is_empty() || f.markers.contains(&names[*b]);
        let n = found.iter().filter(|a| !a.iter().any(spoilt)).count();
        s.usable.insert(names[*b].clone(), n);
    }
    if bands.autofluorescence.is_none() {
        for f in FAULTS.iter().filter(|f| f.needs_autofluorescence) {
            if settings.faults.contains_key(f.key) {
                let why = "the slide has no autofluorescence channel".to_owned();
                s.not_checked.insert(f.key.into(), why);
            }
        }
    }
    s.sample = sample(&areas, &found, side);

    let mut faults = Vec::new();
    let mut masks: BTreeMap<(usize, Option<&str>), Vec<bool>> = BTreeMap::new();
    // Each area as 4 x 4 cells, so that simplifying keeps its corners.
    let (gw, gh) = (cols * 4, rows * 4);
    for ((col, row, _), fs) in areas.iter().zip(&found) {
        for f in fs {
            let i = FAULTS.iter().position(|x| x.key == f.fault).unwrap_or(0);
            let of: Vec<Option<&str>> = if f.markers.is_empty() {
                vec![None]
            } else {
                f.markers.iter().map(|m| Some(m.as_str())).collect()
            };
            for m in of {
                let mask = masks.entry((i, m)).or_insert_with(|| vec![false; gw * gh]);
                for y in row * 4..row * 4 + 4 {
                    mask[y * gw + col * 4..][..4].fill(true);
                }
            }
        }
    }
    for ((i, m), mask) in &masks {
        for o in outlines(mask, gw, gh, side / 4.0, 0.0) {
            faults.push((FAULTS[*i].key.to_owned(), m.map(str::to_owned), o));
        }
    }
    Ok(Report {
        summary: s,
        settings: settings.clone(),
        tissue: outlines(&low.tissue, low.width, low.height, low.down, 40.0),
        faults,
    })
}

/// Which faults each area has: its number, less the middle of the slide's
/// areas, is above the limit.
fn judge(numbers: &[Numbers], bands: &Bands, settings: &Settings) -> Vec<Vec<Found>> {
    let middle: Vec<f64> = (0..FAULTS.len())
        .map(|k| {
            let v: Vec<f32> = numbers.iter().map(|n| n.all[k] as f32).collect();
            f64::from(median(&v))
        })
        .collect();
    let usual = |of: fn(&Numbers) -> f64| {
        let v: Vec<f32> = numbers.iter().map(|n| of(n) as f32).collect();
        f64::from(median(&v))
    };
    let (dull, far) = (usual(|n| n.dull), usual(|n| n.far));
    numbers
        .iter()
        .map(|n| {
            let mut out = Vec::new();
            for (k, f) in FAULTS.iter().enumerate() {
                let Some(how) = settings.faults.get(f.key) else {
                    continue;
                };
                if f.needs_autofluorescence && bands.autofluorescence.is_none() {
                    continue;
                }
                let over = middle[k] + f.cuts[*how as usize];
                let markers: Vec<String> = match f.key {
                    "specks" => &n.specks[..],
                    "weak-stain" => &n.weak[..],
                    _ => &[],
                }
                .iter()
                .filter(|(_, v)| *v > over)
                .map(|(b, _)| bands.names[*b].clone())
                .filter(|m| settings.cares_for(m))
                .collect();
                let wide = || {
                    let how = *how as usize;
                    n.dull - dull > WIDE_BLUR[how] || n.far - far > FAR_BLUR[how]
                };
                if if f.one_marker {
                    !markers.is_empty()
                } else {
                    n.all[k] > over || (f.key == "blur" && wide())
                } {
                    out.push(Found {
                        fault: f.key.to_owned(),
                        markers,
                    });
                }
            }
            out
        })
        .collect()
}

/// Areas for a person to judge, in an order that says nothing: half flagged
/// where there are enough. The same areas each time for the same slide and
/// settings.
fn sample(areas: &[(usize, usize, Vec<bool>)], found: &[Vec<Found>], side: f64) -> Vec<Picked> {
    let mut seed = areas.len() as u64;
    let mut order: Vec<(u64, usize)> = (0..areas.len()).map(|i| (next(&mut seed), i)).collect();
    order.sort_unstable();
    let bad = found.iter().filter(|f| !f.is_empty()).count();
    let of_bad = bad.min(SAMPLE / 2);
    let of_good = SAMPLE - of_bad;
    let (mut b, mut g) = (0, 0);
    order
        .into_iter()
        .filter(|(_, i)| {
            let (n, most) = if found[*i].is_empty() {
                (&mut g, of_good)
            } else {
                (&mut b, of_bad)
            };
            *n += 1;
            *n <= most
        })
        .map(|(_, i)| Picked {
            x: (areas[i].0 as f64 * side).round(),
            y: (areas[i].1 as f64 * side).round(),
            found: found[i].clone(),
        })
        .collect()
}
