//! Shared helpers for the registration tests.
#![allow(dead_code)]

use std::path::PathBuf;

use async_trait::async_trait;
use patina_register::fit::Rng;
use patina_types::{
    Channels, LevelInfo, PatinaError, Result, SlideInfo, Tile, TileKey, TileSource, Vec2,
};

/// An RGB slide held in memory, one level.
pub struct MemorySlide {
    info: SlideInfo,
    rgb: Vec<[u8; 3]>,
}

impl MemorySlide {
    pub fn new(width: usize, height: usize, mpp: f64, f: impl Fn(f64, f64) -> [u8; 3]) -> Self {
        let mut rgb = Vec::with_capacity(width * height);
        for y in 0..height {
            for x in 0..width {
                rgb.push(f(x as f64, y as f64));
            }
        }
        Self {
            info: SlideInfo {
                name: "memory".into(),
                levels: vec![LevelInfo {
                    width: width as u64,
                    height: height as u64,
                    downsample: 1.0,
                }],
                tile_size: 256,
                microns_per_pixel: Some(mpp),
                vendor: None,
                associated: Vec::new(),
                channels: Channels::Rgb,
            },
            rgb,
        }
    }
}

#[async_trait]
impl TileSource for MemorySlide {
    fn info(&self) -> &SlideInfo {
        &self.info
    }

    async fn tile(&self, key: TileKey) -> Result<Tile> {
        self.info.check_key(key)?;
        let (x0, y0, w, h) = self
            .info
            .tile_bounds(key)
            .ok_or_else(|| PatinaError::NotFound("tile".into()))?;
        let width = self.info.width() as usize;
        let mut px = Vec::with_capacity(w as usize * h as usize * 4);
        for y in 0..h as usize {
            for x in 0..w as usize {
                let c = self.rgb[(y0 as usize + y) * width + x0 as usize + x];
                px.extend([c[0], c[1], c[2], 255]);
            }
        }
        Ok(Tile::rgba(w, h, px))
    }

    async fn associated(&self, name: &str) -> Result<Tile> {
        Err(PatinaError::NotFound(name.into()))
    }
}

/// H&E-like tissue: purple nuclei on pink stroma, inside a rounded blob,
/// on white glass. `at(x, y)` is evaluated in "tissue coordinates".
pub struct Tissue {
    nuclei: Vec<(f64, f64, f64)>,
    pub width: f64,
    pub height: f64,
}

impl Tissue {
    pub fn new(width: f64, height: f64, seed: u64) -> Self {
        let mut r = Rng::new(seed);
        let n = (width * height / 900.0) as usize;
        let nuclei = (0..n)
            .map(|_| (r.unit() * width, r.unit() * height, 3.0 + r.unit() * 4.0))
            .collect();
        Self {
            nuclei,
            width,
            height,
        }
    }

    pub fn at(&self, x: f64, y: f64) -> [u8; 3] {
        let (cx, cy) = (self.width / 2.0, self.height / 2.0);
        let e = ((x - cx) / (0.42 * self.width)).powi(2) + ((y - cy) / (0.4 * self.height)).powi(2);
        if e > 1.0 {
            return [245, 245, 245];
        }
        let mut v = 0.0f64;
        // Only nearby nuclei matter; a coarse scan keeps this fast enough.
        for (nx, ny, rad) in &self.nuclei {
            let (dx, dy) = (x - nx, y - ny);
            if dx.abs() > 12.0 || dy.abs() > 12.0 {
                continue;
            }
            v += (-(dx * dx + dy * dy) / (2.0 * rad * rad)).exp();
        }
        let v = v.min(1.0);
        let stroma = [230.0, 160.0, 200.0];
        let nucleus = [90.0, 60.0, 150.0];
        let mix = |a: f64, b: f64| (a * (1.0 - v) + b * v) as u8;
        [
            mix(stroma[0], nucleus[0]),
            mix(stroma[1], nucleus[1]),
            mix(stroma[2], nucleus[2]),
        ]
    }
}

/// Where the Orion registration pairs live, if they are on this machine
/// (`scripts/make-registration-pairs.py` writes them; they are not
/// committed because the images' licence is not stated).
pub fn orion_dir() -> Option<PathBuf> {
    let candidates = [
        std::env::var("PATINA_REGISTRATION_DATA")
            .ok()
            .map(PathBuf::from),
        Some(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../test-data/registration")),
    ];
    candidates
        .into_iter()
        .flatten()
        .find(|d| d.join("orion-crc01-tile/he.ome.tif").exists())
}

/// Landmark pairs from a `moving_x,moving_y,fixed_x,fixed_y` CSV.
pub fn landmarks(path: &std::path::Path) -> Vec<(Vec2, Vec2)> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .skip(1)
        .filter_map(|l| {
            let v: Vec<f64> = l.split(',').filter_map(|s| s.trim().parse().ok()).collect();
            (v.len() == 4).then(|| (Vec2::new(v[0], v[1]), Vec2::new(v[2], v[3])))
        })
        .collect()
}
