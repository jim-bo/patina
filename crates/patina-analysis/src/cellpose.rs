//! Cellpose: from the network's flows and cell probability to labelled
//! masks, ported from the `cellpose` Python package (3.x) step by step so
//! the masks match it: tiling with tapered averaging (`core.run_net`),
//! following the flows (`dynamics.steps_interp`), seeding and growing masks
//! from where pixels converge (`dynamics.get_masks_torch`), dropping masks
//! whose flows disagree with the network's (`dynamics.remove_bad_flow_masks`)
//! and filling holes and dropping small masks
//! (`utils.fill_holes_and_remove_small_masks`).
//!
//! Images here are planar: `c` planes of `ly * lx` values, row-major.

use crate::image::Image;
use crate::net::Network;

/// Smallest tile size `_taper_mask` assumes.
const TAPER_MIN: usize = 224;

/// A planar float image.
#[derive(Debug, Clone, PartialEq)]
pub struct Planes {
    pub c: usize,
    pub ly: usize,
    pub lx: usize,
    pub data: Vec<f32>,
}

impl Planes {
    pub fn new(c: usize, ly: usize, lx: usize) -> Self {
        Self {
            c,
            ly,
            lx,
            data: vec![0.0; c * ly * lx],
        }
    }

    #[inline]
    pub fn at(&self, c: usize, y: usize, x: usize) -> f32 {
        self.data[(c * self.ly + y) * self.lx + x]
    }

    #[inline]
    pub fn set(&mut self, c: usize, y: usize, x: usize, v: f32) {
        self.data[(c * self.ly + y) * self.lx + x] = v;
    }

    pub fn plane(&self, c: usize) -> &[f32] {
        &self.data[c * self.ly * self.lx..(c + 1) * self.ly * self.lx]
    }
}

// ---- running the network ----

/// `transforms._taper_mask`: weights that fade a tile's edges.
pub fn taper_mask(ly: usize, lx: usize) -> Vec<f32> {
    let sig = 7.5f64;
    let bsize = TAPER_MIN.max(ly.max(lx));
    let mean = (bsize as f64 - 1.0) / 2.0;
    let m1: Vec<f64> = (0..bsize)
        .map(|i| {
            let xm = (i as f64 - mean).abs();
            1.0 / (1.0 + ((xm - (bsize as f64 / 2.0 - 20.0)) / sig).exp())
        })
        .collect();
    let y0 = bsize / 2 - ly / 2;
    let x0 = bsize / 2 - lx / 2;
    let mut out = Vec::with_capacity(ly * lx);
    for y in 0..ly {
        for x in 0..lx {
            out.push((m1[y0 + y] * m1[x0 + x]) as f32);
        }
    }
    out
}

/// `transforms.get_pad_yx` with `div=16, extra=1, min_size=(tile, tile)`
/// (Cellpose 4): pad to a multiple of 16, or up to `tile` when smaller,
/// plus 8 on each side.
pub fn pad_yx(ly: usize, lx: usize, tile: usize) -> (usize, usize, usize, usize) {
    let f = |l: usize| {
        let lpad = if l >= tile {
            l.div_ceil(16) * 16 - l
        } else {
            tile - l
        };
        (8 + lpad / 2, 8 + lpad - lpad / 2)
    };
    let (y1, y2) = f(ly);
    let (x1, x2) = f(lx);
    (y1, y2, x1, x2)
}

/// Tile starts along one axis, as `make_tiles` (no augmentation).
pub fn tile_starts(l: usize, bsize: usize, overlap: f64) -> Vec<usize> {
    let overlap = overlap.clamp(0.05, 0.5);
    let b = bsize.min(l);
    let n = if l <= bsize {
        1
    } else {
        ((1.0 + 2.0 * overlap) * l as f64 / bsize as f64).ceil() as usize
    };
    if n == 1 {
        return vec![0];
    }
    // np.linspace(0, l - b, n).astype(int)
    let span = (l - b) as f64;
    (0..n)
        .map(|i| {
            let v = if i == n - 1 {
                span
            } else {
                span * i as f64 / (n - 1) as f64
            };
            v as usize
        })
        .collect()
}

/// Run the network over a normalised image (`Planes`, any number of
/// channels the network takes) as `core.run_net` does: pad, cut
/// overlapping `tile`-pixel tiles, average them with tapered weights and
/// crop the padding. Returns Y flow, X flow and cell probability planes.
/// Tiles run on `threads` worker threads.
pub fn run_tiled(
    img: &Planes,
    tile: usize,
    overlap: f64,
    net: &(dyn Network + '_),
    threads: usize,
    cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<Planes, String> {
    if img.ly == 0 || img.lx == 0 {
        return Err("empty image".into());
    }
    let (py1, py2, px1, px2) = pad_yx(img.ly, img.lx, tile);
    let (ly, lx) = (img.ly + py1 + py2, img.lx + px1 + px2);
    let ys = tile_starts(ly, tile, overlap);
    let xs = tile_starts(lx, tile, overlap);
    let tiles: Vec<(usize, usize)> = ys
        .iter()
        .flat_map(|&y| xs.iter().map(move |&x| (y, x)))
        .collect();
    let mask = taper_mask(tile, tile);
    let nc = img.c;
    let get = |c: usize, y: usize, x: usize| -> f32 {
        // Padded coordinates; the padding is zero.
        if y < py1 || x < px1 || y >= py1 + img.ly || x >= px1 + img.lx {
            0.0
        } else {
            img.at(c, y - py1, x - px1)
        }
    };
    let outputs: std::sync::Mutex<Vec<Option<Vec<f32>>>> =
        std::sync::Mutex::new(vec![None; tiles.len()]);
    let next = std::sync::atomic::AtomicUsize::new(0);
    let failure: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
    std::thread::scope(|s| {
        for _ in 0..threads.clamp(1, tiles.len()) {
            s.spawn(|| {
                loop {
                    if cancelled() || failure.lock().expect("lock").is_some() {
                        return;
                    }
                    let k = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(&(ty, tx)) = tiles.get(k) else {
                        return;
                    };
                    let mut input = Image::new(tile, tile, nc, 0.0);
                    for y in 0..tile {
                        for x in 0..tile {
                            for c in 0..nc {
                                input.data[(y * tile + x) * nc + c] = get(c, ty + y, tx + x);
                            }
                        }
                    }
                    match net.run(&input) {
                        Ok(mut out) if !out.is_empty() => {
                            let (v, shape) = out.swap_remove(0);
                            if v.len() != tile * tile * 3 {
                                *failure.lock().expect("lock") =
                                    Some(format!("unexpected Cellpose output shape {shape:?}"));
                                return;
                            }
                            outputs.lock().expect("lock")[k] = Some(v);
                        }
                        Ok(_) => {
                            *failure.lock().expect("lock") = Some("no network output".into());
                            return;
                        }
                        Err(e) => {
                            *failure.lock().expect("lock") = Some(e);
                            return;
                        }
                    }
                }
            });
        }
    });
    if let Some(e) = failure.into_inner().expect("lock") {
        return Err(e);
    }
    if cancelled() {
        return Err(patina_core::analysis::CANCELLED.into());
    }
    let outputs = outputs.into_inner().expect("lock");
    let mut acc = vec![0.0f32; 3 * ly * lx];
    let mut navg = vec![0.0f64; ly * lx];
    for (k, &(ty, tx)) in tiles.iter().enumerate() {
        let v = outputs[k].as_ref().expect("every tile ran");
        for y in 0..tile {
            for x in 0..tile {
                let m = mask[y * tile + x];
                let o = (ty + y) * lx + tx + x;
                for c in 0..3 {
                    acc[c * ly * lx + o] += v[(y * tile + x) * 3 + c] * m;
                }
                navg[o] += f64::from(m);
            }
        }
    }
    let mut out = Planes::new(3, img.ly, img.lx);
    for c in 0..3 {
        for y in 0..img.ly {
            for x in 0..img.lx {
                let o = (y + py1) * lx + x + px1;
                out.set(c, y, x, (f64::from(acc[c * ly * lx + o]) / navg[o]) as f32);
            }
        }
    }
    Ok(out)
}

// ---- masks from flows ----

/// Settings for [`compute_masks`].
#[derive(Debug, Clone, Copy)]
pub struct MaskParams {
    pub cellprob_threshold: f32,
    pub flow_threshold: f32,
    pub niter: usize,
    pub min_size: usize,
    pub max_size_fraction: f64,
}

impl Default for MaskParams {
    fn default() -> Self {
        Self {
            cellprob_threshold: 0.0,
            flow_threshold: 0.4,
            niter: 200,
            min_size: 15,
            max_size_fraction: 0.4,
        }
    }
}

/// Labelled masks (0 = background, 1..=n) from `flows` (Y flow, X flow,
/// cell probability), as `dynamics.resize_and_compute_masks` without
/// resizing.
pub fn compute_masks(flows: &Planes, p: &MaskParams) -> Vec<u32> {
    let (ly, lx) = (flows.ly, flows.lx);
    let cp = flows.plane(2);
    let inds: Vec<usize> = (0..ly * lx)
        .filter(|&i| cp[i] > p.cellprob_threshold)
        .collect();
    let mut masks = vec![0u32; ly * lx];
    if inds.is_empty() {
        return masks;
    }
    // dP * (cellprob > threshold) / 5
    let mut dp = vec![0.0f32; 2 * ly * lx];
    for &i in &inds {
        dp[i] = flows.data[i] / 5.0;
        dp[ly * lx + i] = flows.data[ly * lx + i] / 5.0;
    }
    let pts = follow_flows(&dp, ly, lx, &inds, p.niter);
    let labels = get_masks(&pts, ly, lx, p.max_size_fraction);
    for (k, &i) in inds.iter().enumerate() {
        masks[i] = labels[k];
    }
    renumber(&mut masks);
    if p.flow_threshold > 0.0 && masks.iter().any(|&m| m > 0) {
        remove_bad_flow_masks(&mut masks, flows, ly, lx, p.flow_threshold);
    }
    fill_holes_and_remove_small(&mut masks, ly, lx, p.min_size);
    masks
}

/// Euler integration of the flows from each pixel, as `steps_interp` in
/// Cellpose 4: positions in grid_sample's normalised coordinates
/// (`align_corners=False`, zero outside the image), clamped to [-1, 1].
/// Returns final integer positions (truncated, as `.int()`), y then x.
pub fn follow_flows(
    dp: &[f32],
    ly: usize,
    lx: usize,
    inds: &[usize],
    niter: usize,
) -> Vec<(i32, i32)> {
    let n = ly * lx;
    let (sy, sx) = ((ly - 1) as f32, (lx - 1) as f32);
    // Flows scaled to normalised units.
    let im_y: Vec<f32> = dp[..n].iter().map(|v| v * (2.0 / sy)).collect();
    let im_x: Vec<f32> = dp[n..2 * n].iter().map(|v| v * (2.0 / sx)).collect();
    let sample = |im: &[f32], ix: f32, iy: f32| -> f32 {
        let x0 = ix.floor();
        let y0 = iy.floor();
        let (fx, fy) = (ix - x0, iy - y0);
        let (x0, y0) = (x0 as i64, y0 as i64);
        let get = |y: i64, x: i64| -> f32 {
            if y < 0 || x < 0 || y >= ly as i64 || x >= lx as i64 {
                0.0
            } else {
                im[y as usize * lx + x as usize]
            }
        };
        let nw = (1.0 - fx) * (1.0 - fy);
        let ne = fx * (1.0 - fy);
        let sw = (1.0 - fx) * fy;
        let se = fx * fy;
        get(y0, x0) * nw + get(y0, x0 + 1) * ne + get(y0 + 1, x0) * sw + get(y0 + 1, x0 + 1) * se
    };
    let (lyf, lxf) = (ly as f32, lx as f32);
    inds.iter()
        .map(|&i| {
            let mut py = (i / lx) as f32 / sy * 2.0 - 1.0;
            let mut px = (i % lx) as f32 / sx * 2.0 - 1.0;
            for _ in 0..niter {
                // grid_sample's unnormalise with align_corners=False.
                let ix = ((px + 1.0) * lxf - 1.0) / 2.0;
                let iy = ((py + 1.0) * lyf - 1.0) / 2.0;
                let dx = sample(&im_x, ix, iy);
                let dy = sample(&im_y, ix, iy);
                px = (px + dx).clamp(-1.0, 1.0);
                py = (py + dy).clamp(-1.0, 1.0);
            }
            let fy = (py + 1.0) * 0.5 * sy;
            let fx = (px + 1.0) * 0.5 * sx;
            (fy as i32, fx as i32)
        })
        .collect()
}

/// Max over a `k` x `k` window (clipped at the edges), separable.
fn max_pool(h: &[i32], ly: usize, lx: usize, k: usize) -> Vec<i32> {
    let r = (k / 2) as isize;
    let mut tmp = h.to_vec();
    for y in 0..ly {
        for x in 0..lx {
            let mut m = i32::MIN;
            for d in -r..=r {
                let xx = x as isize + d;
                if xx >= 0 && (xx as usize) < lx {
                    m = m.max(h[y * lx + xx as usize]);
                }
            }
            tmp[y * lx + x] = m;
        }
    }
    let mut out = tmp.clone();
    for y in 0..ly {
        for x in 0..lx {
            let mut m = i32::MIN;
            for d in -r..=r {
                let yy = y as isize + d;
                if yy >= 0 && (yy as usize) < ly {
                    m = m.max(tmp[yy as usize * lx + x]);
                }
            }
            out[y * lx + x] = m;
        }
    }
    out
}

/// `get_masks_torch`: a label per input point from where points converge.
pub fn get_masks(pts: &[(i32, i32)], ly: usize, lx: usize, max_size_fraction: f64) -> Vec<u32> {
    const RPAD: i32 = 20;
    let (hy, hx) = (ly + 2 * RPAD as usize, lx + 2 * RPAD as usize);
    let pts: Vec<(usize, usize)> = pts
        .iter()
        .map(|&(y, x)| {
            (
                (y + RPAD).clamp(0, ly as i32 + RPAD - 1) as usize,
                (x + RPAD).clamp(0, lx as i32 + RPAD - 1) as usize,
            )
        })
        .collect();
    let mut h = vec![0i32; hy * hx];
    for &(y, x) in &pts {
        h[y * hx + x] += 1;
    }
    let hmax = max_pool(&h, hy, hx, 5);
    let mut seeds: Vec<(usize, usize)> = (0..hy * hx)
        .filter(|&i| h[i] - hmax[i] > -1 && h[i] > 10)
        .map(|i| (i / hx, i % hx))
        .collect();
    let mut labels = vec![0u32; pts.len()];
    if seeds.is_empty() {
        return labels;
    }
    // Fewest points first, so bigger seeds win where they overlap.
    seeds.sort_by_key(|&(y, x)| h[y * hx + x]);
    let mut m1 = vec![0u32; hy * hx];
    for (k, &(sy, sx)) in seeds.iter().enumerate() {
        // Grow inside an 11 x 11 window over pixels with more than 2 points.
        let mut sm = vec![0i32; 121];
        sm[5 * 11 + 5] = 1;
        let hs = |wy: usize, wx: usize| -> bool {
            let y = sy as isize + wy as isize - 5;
            let x = sx as isize + wx as isize - 5;
            y >= 0
                && x >= 0
                && (y as usize) < hy
                && (x as usize) < hx
                && h[y as usize * hx + x as usize] > 2
        };
        for _ in 0..5 {
            let grown = max_pool(&sm, 11, 11, 3);
            for wy in 0..11 {
                for wx in 0..11 {
                    sm[wy * 11 + wx] = if grown[wy * 11 + wx] > 0 && hs(wy, wx) {
                        1
                    } else {
                        0
                    };
                }
            }
        }
        for wy in 0..11 {
            for wx in 0..11 {
                if sm[wy * 11 + wx] > 0 {
                    let y = sy + wy - 5;
                    let x = sx + wx - 5;
                    m1[y * hx + x] = k as u32 + 1;
                }
            }
        }
    }
    for (k, &(y, x)) in pts.iter().enumerate() {
        labels[k] = m1[y * hx + x];
    }
    // Masks larger than a fraction of the image are not cells.
    let big = (ly * lx) as f64 * max_size_fraction;
    let mut counts = vec![0usize; seeds.len() + 1];
    for &l in &labels {
        counts[l as usize] += 1;
    }
    for l in &mut labels {
        if *l > 0 && counts[*l as usize] as f64 > big {
            *l = 0;
        }
    }
    labels
}

/// Relabel 1..=n in order of first appearance (row-major), as
/// `fastremap.renumber`. Returns n.
pub fn renumber(masks: &mut [u32]) -> u32 {
    let mut map = std::collections::HashMap::new();
    let mut n = 0u32;
    for m in masks.iter_mut() {
        if *m == 0 {
            continue;
        }
        *m = *map.entry(*m).or_insert_with(|| {
            n += 1;
            n
        });
    }
    n
}

/// Bounding boxes `[y0, y1, x0, x1)` per label (`scipy.ndimage.find_objects`).
pub fn find_objects(masks: &[u32], ly: usize, lx: usize, n: usize) -> Vec<Option<[usize; 4]>> {
    let mut b: Vec<Option<[usize; 4]>> = vec![None; n];
    for y in 0..ly {
        for x in 0..lx {
            let m = masks[y * lx + x] as usize;
            if m == 0 {
                continue;
            }
            let e = b[m - 1].get_or_insert([y, y + 1, x, x + 1]);
            e[0] = e[0].min(y);
            e[1] = e[1].max(y + 1);
            e[2] = e[2].min(x);
            e[3] = e[3].max(x + 1);
        }
    }
    b
}

/// Flows from masks by diffusion from each mask's centre, as
/// `masks_to_flows_gpu` in Cellpose 4: one heat map over the whole image,
/// each pixel averaging the 3 x 3 neighbours of its own mask, with the
/// same number of steps for every mask; then unit-length gradients.
/// Only mask pixels are set.
pub fn masks_to_flows(masks: &[u32], ly: usize, lx: usize) -> Vec<f64> {
    let n = masks.iter().copied().max().unwrap_or(0) as usize;
    let mut mu = vec![0.0f64; 2 * ly * lx];
    if n == 0 {
        return mu;
    }
    // Padded by one pixel.
    let (py, px) = (ly + 2, lx + 2);
    let lab = |y: usize, x: usize| -> u32 {
        if y == 0 || x == 0 || y > ly || x > lx {
            0
        } else {
            masks[(y - 1) * lx + x - 1]
        }
    };
    let pix: Vec<(usize, usize)> = (0..ly)
        .flat_map(|y| (0..lx).map(move |x| (y + 1, x + 1)))
        .filter(|&(y, x)| lab(y, x) > 0)
        .collect();
    const NB: [(isize, isize); 9] = [
        (0, 0),
        (-1, 0),
        (1, 0),
        (0, -1),
        (0, 1),
        (-1, -1),
        (-1, 1),
        (1, -1),
        (1, 1),
    ];
    let at = |y: usize, x: usize, d: (isize, isize)| -> usize {
        (y as isize + d.0) as usize * px + (x as isize + d.1) as usize
    };
    let isn: Vec<[bool; 9]> = pix
        .iter()
        .map(|&(y, x)| {
            let m = lab(y, x);
            std::array::from_fn(|k| {
                let (yy, xx) = (
                    (y as isize + NB[k].0) as usize,
                    (x as isize + NB[k].1) as usize,
                );
                lab(yy, xx) == m
            })
        })
        .collect();
    // Centres: the rounded mean (half to even, as numpy) if inside the
    // mask, else the mask pixel closest to it.
    let boxes = find_objects(masks, ly, lx, n);
    let mut meds = Vec::new();
    let mut ext_max = 0usize;
    for (i, bb) in boxes.iter().enumerate() {
        let Some([y0, y1, x0, x1]) = *bb else {
            continue;
        };
        ext_max = ext_max.max((y1 - y0) + (x1 - x0) + 2);
        let mut ys = Vec::new();
        let mut xs = Vec::new();
        for y in y0..y1 {
            for x in x0..x1 {
                if masks[y * lx + x] as usize == i + 1 {
                    ys.push((y - y0) as i64);
                    xs.push((x - x0) as i64);
                }
            }
        }
        let k = ys.len() as f64;
        let ym = (ys.iter().sum::<i64>() as f64 / k).round_ties_even() as i64;
        let xm = (xs.iter().sum::<i64>() as f64 / k).round_ties_even() as i64;
        let inside = ys.iter().zip(&xs).any(|(&y, &x)| y == ym && x == xm);
        let (cy, cx) = if inside {
            (ym, xm)
        } else {
            let j = (0..ys.len())
                .min_by_key(|&j| (xs[j] - xm).pow(2) + (ys[j] - ym).pow(2))
                .expect("mask has pixels");
            (ys[j], xs[j])
        };
        meds.push((cy as usize + y0 + 1) * px + cx as usize + x0 + 1);
    }
    let niter = 2 * ext_max;
    let mut t = vec![0.0f64; py * px];
    let mut new = vec![0.0f64; pix.len()];
    for _ in 0..niter {
        for &m in &meds {
            t[m] += 1.0;
        }
        for (j, &(y, x)) in pix.iter().enumerate() {
            let mut s = 0.0;
            for k in 0..9 {
                if isn[j][k] {
                    s += t[at(y, x, NB[k])];
                }
            }
            new[j] = s / 9.0;
        }
        for (j, &(y, x)) in pix.iter().enumerate() {
            t[y * px + x] = new[j];
        }
    }
    for &(y, x) in &pix {
        let dy = t[(y + 1) * px + x] - t[(y - 1) * px + x];
        let dx = t[y * px + x + 1] - t[y * px + x - 1];
        let norm = 1e-60 + (dy * dy + dx * dx).sqrt();
        let o = (y - 1) * lx + x - 1;
        mu[o] = dy / norm;
        mu[ly * lx + o] = dx / norm;
    }
    mu
}

/// Drop masks whose flows (from the masks) differ from the network's by a
/// mean squared error above `threshold` (`metrics.flow_error`).
pub fn remove_bad_flow_masks(
    masks: &mut [u32],
    flows: &Planes,
    ly: usize,
    lx: usize,
    threshold: f32,
) {
    let n = masks.iter().copied().max().unwrap_or(0) as usize;
    let mu = masks_to_flows(masks, ly, lx);
    let mut err = vec![0.0f64; n];
    let mut cnt = vec![0usize; n];
    for o in 0..ly * lx {
        let m = masks[o] as usize;
        if m == 0 {
            continue;
        }
        cnt[m - 1] += 1;
        for c in 0..2 {
            let d = mu[c * ly * lx + o] - f64::from(flows.data[c * ly * lx + o] / 5.0);
            err[m - 1] += d * d;
        }
    }
    let bad: Vec<bool> = (0..n)
        .map(|i| cnt[i] > 0 && err[i] / cnt[i] as f64 > f64::from(threshold))
        .collect();
    for m in masks.iter_mut() {
        if *m > 0 && bad[*m as usize - 1] {
            *m = 0;
        }
    }
}

/// `fill_holes_and_remove_small_masks`.
pub fn fill_holes_and_remove_small(masks: &mut [u32], ly: usize, lx: usize, min_size: usize) {
    let drop_small = |masks: &mut [u32]| {
        let n = masks.iter().copied().max().unwrap_or(0) as usize;
        let mut counts = vec![0usize; n + 1];
        for &m in masks.iter() {
            counts[m as usize] += 1;
        }
        for m in masks.iter_mut() {
            if *m > 0 && counts[*m as usize] < min_size {
                *m = 0;
            }
        }
        renumber(masks);
    };
    if min_size > 0 {
        drop_small(masks);
    }
    let n = masks.iter().copied().max().unwrap_or(0) as usize;
    let objects = find_objects(masks, ly, lx, n);
    let mut j = 0u32;
    for (i, bb) in objects.into_iter().enumerate() {
        let Some([y0, y1, x0, x1]) = bb else { continue };
        let (h, w) = (y1 - y0, x1 - x0);
        // Background inside the box not reachable from its border is a hole.
        let inside: Vec<bool> = (0..h * w)
            .map(|k| masks[(y0 + k / w) * lx + x0 + k % w] as usize == i + 1)
            .collect();
        let mut outside = vec![false; h * w];
        let mut stack: Vec<usize> = Vec::new();
        for k in 0..h * w {
            let (y, x) = (k / w, k % w);
            if (y == 0 || x == 0 || y == h - 1 || x == w - 1) && !inside[k] {
                outside[k] = true;
                stack.push(k);
            }
        }
        while let Some(k) = stack.pop() {
            let (y, x) = (k / w, k % w);
            let mut visit = |yy: usize, xx: usize| {
                let q = yy * w + xx;
                if !inside[q] && !outside[q] {
                    outside[q] = true;
                    stack.push(q);
                }
            };
            if y > 0 {
                visit(y - 1, x);
            }
            if y + 1 < h {
                visit(y + 1, x);
            }
            if x > 0 {
                visit(y, x - 1);
            }
            if x + 1 < w {
                visit(y, x + 1);
            }
        }
        j += 1;
        for k in 0..h * w {
            if !outside[k] {
                masks[(y0 + k / w) * lx + x0 + k % w] = j;
            }
        }
    }
    if min_size > 0 {
        drop_small(masks);
    }
}

// ---- outlines ----

/// The outer boundary of label `label` inside box `[y0, y1, x0, x1)`, as a
/// polygon along pixel edges (corners at integer coordinates), counter-
/// clockwise in image coordinates. The largest loop is returned when the
/// mask has several parts.
pub fn outline(masks: &[u32], lx: usize, bb: [usize; 4], label: u32) -> Vec<[f32; 2]> {
    let [y0, y1, x0, x1] = bb;
    let inside = |y: isize, x: isize| -> bool {
        y >= y0 as isize
            && y < y1 as isize
            && x >= x0 as isize
            && x < x1 as isize
            && masks[y as usize * lx + x as usize] == label
    };
    // Directed edges with the mask on the left (y down): key = start corner.
    let mut next: std::collections::HashMap<(isize, isize), Vec<(isize, isize)>> =
        std::collections::HashMap::new();
    for y in y0 as isize..y1 as isize {
        for x in x0 as isize..x1 as isize {
            if !inside(y, x) {
                continue;
            }
            // Corners (x, y) of the pixel's edges, going round it so the
            // pixel is on the left.
            if !inside(y - 1, x) {
                next.entry((x + 1, y)).or_default().push((x, y));
            }
            if !inside(y, x - 1) {
                next.entry((x, y)).or_default().push((x, y + 1));
            }
            if !inside(y + 1, x) {
                next.entry((x, y + 1)).or_default().push((x + 1, y + 1));
            }
            if !inside(y, x + 1) {
                next.entry((x + 1, y + 1)).or_default().push((x + 1, y));
            }
        }
    }
    let mut best: Vec<[f32; 2]> = Vec::new();
    let mut best_area = 0.0f64;
    while let Some((&start, _)) = next.iter().find(|(_, v)| !v.is_empty()) {
        let mut ring = vec![start];
        let mut cur = start;
        let mut prev_dir = (0isize, 0isize);
        loop {
            let outs = next.get_mut(&cur).expect("edge");
            // At a corner touched diagonally, keep the turn that stays on
            // this pixel (turn left first), so loops never cross.
            let pick = if outs.len() > 1 {
                let left = (prev_dir.1, -prev_dir.0);
                outs.iter()
                    .position(|&(nx, ny)| (nx - cur.0, ny - cur.1) == left)
                    .unwrap_or(0)
            } else {
                0
            };
            let to = outs.swap_remove(pick);
            prev_dir = (to.0 - cur.0, to.1 - cur.1);
            cur = to;
            if cur == start {
                break;
            }
            ring.push(cur);
        }
        next.retain(|_, v| !v.is_empty());
        // Drop collinear points.
        let n = ring.len();
        let simplified: Vec<[f32; 2]> = (0..n)
            .filter(|&i| {
                let a = ring[(i + n - 1) % n];
                let b = ring[i];
                let c = ring[(i + 1) % n];
                (b.0 - a.0) * (c.1 - b.1) != (b.1 - a.1) * (c.0 - b.0)
            })
            .map(|i| [ring[i].0 as f32, ring[i].1 as f32])
            .collect();
        let area = patina_core::detection::ring_area(&simplified);
        if area.abs() > best_area {
            best_area = area.abs();
            best = simplified;
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiles_match_cellpose() {
        // np.linspace(0, 400 - 224, ceil(1.2 * 400 / 224) = 3).astype(int)
        assert_eq!(tile_starts(400, 224, 0.1), vec![0, 88, 176]);
        assert_eq!(tile_starts(224, 224, 0.1), vec![0]);
        assert_eq!(pad_yx(300, 224, 224), (10, 10, 8, 8));
        // Smaller than a tile: padded up to it.
        assert_eq!(pad_yx(100, 300, 256), (86, 86, 10, 10));
        let m = taper_mask(224, 224);
        assert!((m[112 * 224 + 112] - 1.0).abs() < 1e-3);
        assert!(m[0] < 0.01);
    }

    /// Flows that point at the centre of each of two disks give two masks.
    #[test]
    fn masks_from_converging_flows() {
        let (ly, lx) = (64, 96);
        let mut f = Planes::new(3, ly, lx);
        for (cy, cx) in [(30.0f32, 25.0f32), (32.0, 70.0)] {
            for y in 0..ly {
                for x in 0..lx {
                    let (dy, dx) = (cy - y as f32, cx - x as f32);
                    let r = (dy * dy + dx * dx).sqrt();
                    if r <= 12.0 {
                        let n = r.max(1e-3);
                        f.set(0, y, x, 5.0 * dy / n);
                        f.set(1, y, x, 5.0 * dx / n);
                        f.set(2, y, x, 5.0);
                    }
                }
            }
        }
        for v in f.data[2 * ly * lx..].iter_mut() {
            if *v == 0.0 {
                *v = -5.0;
            }
        }
        let masks = compute_masks(&f, &MaskParams::default());
        let n = masks.iter().copied().max().unwrap();
        assert_eq!(n, 2, "two cells");
        let area = masks.iter().filter(|&&m| m == 1).count();
        assert!((400..=480).contains(&area), "area {area}");
        let bb = find_objects(&masks, ly, lx, 2)[0].unwrap();
        let ring = outline(&masks, lx, bb, 1);
        let a = patina_core::detection::ring_area(&ring).abs();
        assert!(
            (a - area as f64).abs() < 1e-6,
            "outline area {a} vs {area} pixels"
        );
    }

    #[test]
    fn holes_are_filled_and_small_masks_dropped() {
        let (ly, lx) = (10, 10);
        let mut m = vec![0u32; 100];
        for y in 2..8 {
            for x in 2..8 {
                m[y * lx + x] = 3;
            }
        }
        m[5 * lx + 5] = 0; // a hole
        m[0] = 7; // too small
        fill_holes_and_remove_small(&mut m, ly, lx, 15);
        assert_eq!(m[5 * lx + 5], 1);
        assert_eq!(m[0], 0);
        assert_eq!(m.iter().filter(|&&v| v == 1).count(), 36);
    }
}
