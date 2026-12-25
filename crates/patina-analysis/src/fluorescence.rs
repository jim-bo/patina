//! The channels of a fluorescence slide that a network is given: which ones,
//! how bright counts as full, and where on the slide there is something.
//! Networks are trained ([`crate::training`]) and used ([`crate::embed`]) on
//! the same numbers.

use patina_core::multiplex::{AutoMethod, auto_threshold};
use patina_core::{Channels, TileSource};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::image::{Bands, read_region};

type Result<T> = std::result::Result<T, String>;

/// A fluorescence channel.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Channel {
    /// As the slides name it, whatever the case.
    pub name: String,
    /// The intensity that becomes 255. What is brighter is cut off there.
    pub white: f64,
}

/// The channels a network is given, in their order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Fluorescence {
    pub channels: Vec<Channel>,
    /// A channel to take away from each of them, pixel by pixel, such as the
    /// one of autofluorescence. What falls below zero is zero.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtract: Option<String>,
}

impl Fluorescence {
    pub fn check(&self) -> Result<()> {
        if self.channels.is_empty() {
            return Err("name the channels".into());
        }
        let dark = |c: &&Channel| c.white.is_nan() || c.white <= 0.0;
        match self.channels.iter().find(dark) {
            Some(c) => Err(format!("the full intensity of {} is above 0", c.name)),
            None => Ok(()),
        }
    }

    /// Where a slide has these channels, and after them the one that is
    /// taken away.
    pub fn bands(&self, has: &Channels) -> Result<Vec<u32>> {
        let Channels::Multi { channels: has, .. } = has else {
            return Err("it is brightfield: it has no channels".into());
        };
        let find = |name: &String| {
            let same = |h: &str| h.trim().eq_ignore_ascii_case(name.trim());
            let mut at = (0u32..).zip(has).filter(|(_, h)| same(&h.name));
            match (at.next(), at.next()) {
                (Some((i, _)), None) => Ok(i),
                (Some(_), Some(_)) => Err(format!("it has two channels {name}")),
                (None, _) => {
                    let all: Vec<&str> = has.iter().map(|h| h.name.as_str()).collect();
                    let all = all.join(", ");
                    Err(format!("it has no channel {name}, only {all}"))
                }
            }
        };
        let names = self.channels.iter().map(|c| &c.name);
        names.chain(&self.subtract).map(find).collect()
    }

    /// The grid of tiles with something on them, as level-0 corners. As
    /// AdvDINO has it (Su et al. 2025): in at least one channel the tile's
    /// mean is above Otsu's threshold over the slide's tiles, and in none is
    /// it next to nothing, as where the scanner saw nothing.
    pub(crate) fn tiles(
        &self,
        source: &dyn TileSource,
        side: f64,
        bands: &[u32],
    ) -> Result<Vec<[i64; 2]>> {
        /// Pixels a tile's side is read with, for its mean.
        const ACROSS: usize = 16;
        let info = source.info();
        let size = [info.width(), info.height()];
        let [cols, rows] = size.map(|n| (n as f64 / side).floor() as usize);
        let (down, n) = (side / ACROSS as f64, bands.len());
        let means: Result<Vec<Vec<f32>>> = (0..rows)
            .into_par_iter()
            .map(|r| {
                let (w, y) = (cols * ACROSS, r as f64 * side);
                let strip = read_region(source, 0.0, y, w, ACROSS, down, Bands::Some(bands), 0.0);
                let strip = strip.map_err(|e| e.to_string())?;
                let mut sums = vec![0.0f32; cols * n];
                for (i, v) in strip.data.iter().enumerate() {
                    sums[(i / n) % w / ACROSS * n + i % n] += v / (ACROSS * ACROSS) as f32;
                }
                Ok(sums)
            })
            .collect();
        let means = means?.concat();
        let limit = |c: usize| {
            let of = means.iter().skip(c).step_by(n).copied();
            let some: Vec<f32> = of.filter(|v| *v > 0.0).collect();
            // Tiles that are all alike have no threshold between them.
            auto_threshold(&some, AutoMethod::Otsu).unwrap_or(f32::INFINITY)
        };
        let limits: Vec<f32> = (0..n).map(limit).collect();
        // Theirs: below 1 where 200 is full.
        let whites = self.channels.iter().map(|c| c.white);
        let least = whites.fold(f64::INFINITY, f64::min) / 200.0;
        let bright = |tile: &[f32]| tile.iter().zip(&limits).any(|(v, l)| v > l);
        let seen = |tile: &[f32]| tile.iter().all(|v| f64::from(*v) >= least);
        let tiles = means.chunks_exact(n).enumerate();
        let tiles = tiles.filter(|(_, t)| bright(t) && seen(t));
        let corner = |k: usize| [k % cols, k / cols].map(|v| (v as f64 * side).round() as i64);
        Ok(tiles.map(|(k, _)| corner(k)).collect())
    }

    /// A tile's pixels, each with one number a channel.
    pub(crate) fn read(
        &self,
        source: &dyn TileSource,
        [x, y]: [f64; 2],
        tile: usize,
        down: f64,
        bands: &[u32],
    ) -> Result<Vec<u8>> {
        let image = read_region(source, x, y, tile, tile, down, Bands::Some(bands), 0.0);
        let image = image.map_err(|e| e.to_string())?;
        let n = self.channels.len();
        let mut out = Vec::with_capacity(tile * tile * n);
        for pixel in image.data.chunks_exact(bands.len()) {
            // The one that is taken away comes last, when there is one.
            let less = pixel.get(n).copied().unwrap_or(0.0);
            let of = |(v, c): (&f32, &Channel)| ((v - less) * 255.0 / c.white as f32).round() as u8;
            out.extend(pixel.iter().zip(&self.channels).map(of));
        }
        Ok(out)
    }
}
