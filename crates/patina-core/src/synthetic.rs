//! A generated slide, so the viewer, tests and a future browser demo can run
//! without a slide file.

use async_trait::async_trait;

use crate::{
    ChannelInfo, Channels, LevelInfo, PatinaError, PixelType, Result, SlideInfo, Tile, TileData,
    TileKey, TileSource,
};

/// A procedurally drawn slide: H&E-like RGB, or a 16-bit multiplexed
/// fluorescence image with one channel per marker.
///
/// Every pixel is computed from its level-0 position, so all levels show the
/// same picture and zooming looks continuous.
pub struct SyntheticSource {
    info: SlideInfo,
    /// Level-0 pixel `p` shows the picture at `warp(p)`: a known
    /// misalignment, for testing registration.
    warp: Option<crate::transform::Affine>,
}

impl SyntheticSource {
    /// A slide `width` x `height` pixels at level 0, with levels every 4x
    /// down to about one tile.
    pub fn new(width: u64, height: u64, tile_size: u32) -> Self {
        let mut levels = Vec::new();
        let mut ds = 1.0f64;
        loop {
            let w = ((width as f64) / ds).ceil() as u64;
            let h = ((height as f64) / ds).ceil() as u64;
            levels.push(LevelInfo {
                width: w,
                height: h,
                downsample: ds,
            });
            if w <= u64::from(tile_size) && h <= u64::from(tile_size) {
                break;
            }
            ds *= 4.0;
        }
        Self {
            info: SlideInfo {
                name: "Synthetic slide".to_owned(),
                levels,
                tile_size,
                microns_per_pixel: Some(0.25),
                vendor: Some("patina-synthetic".to_owned()),
                associated: Vec::new(),
                channels: Channels::Rgb,
            },
            warp: None,
        }
    }

    /// Marker names of the multiplex demo, in channel order.
    pub const MARKERS: [(&'static str, f64); 8] = [
        ("DAPI", 461.0),
        ("CD3", 520.0),
        ("CD8", 570.0),
        ("CD20", 620.0),
        ("PanCK", 670.0),
        ("CD68", 780.0),
        ("Ki67", 720.0),
        ("SMA", 750.0),
    ];

    /// Names of channels 9 to 32 of a larger synthetic multiplex panel,
    /// after [`SyntheticSource::MARKERS`]; channels past these repeat the
    /// whole list with a suffix.
    pub const MORE_MARKERS: [&'static str; 24] = [
        "CD4",
        "FOXP3",
        "CD163",
        "PD-1",
        "PD-L1",
        "CD45",
        "CD11c",
        "HLA-DR",
        "CD31",
        "Vimentin",
        "E-cadherin",
        "CD56",
        "Granzyme B",
        "CD45RO",
        "CD57",
        "CD15",
        "CD14",
        "CD11b",
        "LAG3",
        "TIM3",
        "ICOS",
        "CD138",
        "IgD",
        "Collagen IV",
    ];

    /// A 16-bit multiplexed fluorescence slide with `n` channels named
    /// after [`SyntheticSource::MARKERS`] then
    /// [`SyntheticSource::MORE_MARKERS`] (past 32 they repeat with a
    /// suffix), for testing multichannel paths without a file.
    pub fn multiplex(width: u64, height: u64, tile_size: u32, n: usize) -> Self {
        let mut s = Self::new(width, height, tile_size);
        s.info.name = format!("Synthetic multiplex ({n} channels)");
        s.info.channels = Channels::Multi {
            pixel_type: PixelType::U16,
            channels: (0..n)
                .map(|i| {
                    let (name, nm) = marker_name(i);
                    ChannelInfo {
                        name,
                        emission_nm: Some(nm),
                        ..Default::default()
                    }
                })
                .collect(),
        };
        s
    }

    /// The multiplex demo: 60,000 x 40,000 pixels, 6 channels.
    pub fn demo_multiplex() -> Self {
        Self::multiplex(60_000, 40_000, 512, 6)
    }

    /// Render some channels of a multiplex tile as little-endian u16 planes.
    pub fn render_channels(&self, key: TileKey, channels: &[u32]) -> Result<Tile> {
        let n = self.info.channels.count() as u32;
        if self.info.channels.is_rgb() {
            return Err(PatinaError::Unsupported(
                "RGB slide has no channel planes".into(),
            ));
        }
        if let Some(c) = channels.iter().find(|c| **c >= n) {
            return Err(PatinaError::NotFound(format!("channel {c}")));
        }
        self.info.check_key(key)?;
        let (x0, y0, w, h) = self.bounds(key)?;
        let ds = self.info.levels[key.level as usize].downsample;
        let mut planes = vec![Vec::with_capacity(w as usize * h as usize * 2); channels.len()];
        for j in 0..h {
            for i in 0..w {
                let gx = (x0 + u64::from(i)) as f64 * ds;
                let gy = (y0 + u64::from(j)) as f64 * ds;
                let (gx, gy) = self.position(gx, gy);
                for (plane, &c) in planes.iter_mut().zip(channels) {
                    plane.extend_from_slice(&marker(gx, gy, ds, c).to_le_bytes());
                }
            }
        }
        Ok(Tile {
            width: w,
            height: h,
            data: TileData::Channels {
                pixel_type: PixelType::U16,
                channels: channels.to_vec(),
                planes,
            },
        })
    }

    fn bounds(&self, key: TileKey) -> Result<(u64, u64, u32, u32)> {
        self.info
            .tile_bounds(key)
            .ok_or(PatinaError::TileOutOfRange {
                level: key.level,
                col: key.col,
                row: key.row,
            })
    }

    /// The default demo slide: 120,000 x 80,000 pixels, 512-pixel tiles.
    pub fn demo() -> Self {
        Self::new(120_000, 80_000, 512)
    }

    /// How [`SyntheticSource::demo_moved`] is misaligned: its level-0
    /// pixel `p` shows the demo slide's `apply(DEMO_MOVED, p)`, so this is
    /// also the true registration from it (moving) onto the demo (fixed).
    pub const DEMO_MOVED: crate::transform::Affine = [
        0.996_194_698_091_745_5,
        -0.087_155_742_747_658_17,
        6_000.0,
        0.087_155_742_747_658_17,
        0.996_194_698_091_745_5,
        -3_000.0,
    ];

    /// The demo slide rotated by 5 degrees and shifted, as if scanned again
    /// from a neighbouring section: a pair for trying registration and
    /// synced panes without slide files.
    pub fn demo_moved() -> Self {
        let mut s = Self::demo();
        s.info.name = "Synthetic slide (moved)".to_owned();
        s.warp = Some(Self::DEMO_MOVED);
        s
    }

    fn position(&self, gx: f64, gy: f64) -> (f64, f64) {
        match &self.warp {
            Some(m) => (m[0] * gx + m[1] * gy + m[2], m[3] * gx + m[4] * gy + m[5]),
            None => (gx, gy),
        }
    }

    /// Render a tile synchronously.
    pub fn render(&self, key: TileKey) -> Result<Tile> {
        self.info.check_key(key)?;
        let (x0, y0, w, h) = self
            .info
            .tile_bounds(key)
            .ok_or(PatinaError::TileOutOfRange {
                level: key.level,
                col: key.col,
                row: key.row,
            })?;
        let ds = self.info.levels[key.level as usize].downsample;
        let mut px = Vec::with_capacity(w as usize * h as usize * 4);
        for j in 0..h {
            for i in 0..w {
                let gx = (x0 + u64::from(i)) as f64 * ds;
                let gy = (y0 + u64::from(j)) as f64 * ds;
                let (gx, gy) = self.position(gx, gy);
                px.extend_from_slice(&pixel(gx, gy, ds));
            }
        }
        Ok(Tile::rgba(w, h, px))
    }
}

/// Name and emission wavelength of synthetic multiplex channel `i`.
fn marker_name(i: usize) -> (String, f64) {
    let first = SyntheticSource::MARKERS.len();
    let all = first + SyntheticSource::MORE_MARKERS.len();
    let k = i % all;
    let (name, nm) = if k < first {
        let (n, nm) = SyntheticSource::MARKERS[k];
        (n.to_owned(), nm)
    } else {
        // Spread the extra channels over the visible and near-IR range.
        let j = k - first;
        (
            SyntheticSource::MORE_MARKERS[j].to_owned(),
            450.0 + (j as f64 * 37.0) % 350.0,
        )
    };
    if i < all {
        (name, nm)
    } else {
        (format!("{name}-{}", i / all + 1), nm)
    }
}

/// The URI scheme of [`SyntheticSource::from_uri`].
pub const SYNTHETIC_URI: &str = "patina:synthetic";

/// Edge of the jittered grid the synthetic cells sit on, in level-0 pixels.
const CELL_GRID: f64 = 60.0;

/// One cell of a synthetic slide, where the picture draws it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SyntheticCell {
    /// Nucleus centre, level-0 pixels.
    pub x: f64,
    pub y: f64,
    /// Nucleus radius, level-0 pixels.
    pub radius: f64,
    /// Bit `c` is set when marker channel `c` (1 and up) is on in this cell.
    pub markers: u64,
    /// A hash of the cell's grid position, for deterministic variation.
    pub hash: u32,
}

/// Whether there is tissue at level-0 position (`x`, `y`): the same rule
/// both pictures use.
fn tissue(x: f64, y: f64) -> f64 {
    (x / 9000.0).sin() * (y / 7000.0).cos() + ((x + 2.0 * y) / 23000.0).sin() * 0.8
}

/// Whether marker `c` (1 and up) is on in the cell at grid position
/// (`cx`, `cy`).
fn marker_on(cx: i64, cy: i64, c: u32) -> bool {
    hash(cx + i64::from(c) * 7919, cy - i64::from(c) * 104_729).is_multiple_of(4)
}

/// The nucleus at grid position (`cx`, `cy`), if that grid cell has one:
/// centre and radius.
fn nucleus_at(cx: i64, cy: i64) -> Option<(f64, f64, f64, u32)> {
    let hsh = hash(cx, cy);
    if hsh.is_multiple_of(3) {
        return None;
    }
    let ox = (cx as f64 + 0.25 + 0.5 * f64::from(hsh & 0xff) / 255.0) * CELL_GRID;
    let oy = (cy as f64 + 0.25 + 0.5 * f64::from((hsh >> 8) & 0xff) / 255.0) * CELL_GRID;
    let r = 9.0 + f64::from((hsh >> 16) & 0x7);
    Some((ox, oy, r, hsh))
}

impl SyntheticSource {
    /// A synthetic slide named by URI, so tests and seeded servers can use
    /// slides of any size and channel count without files:
    ///
    /// - `patina:synthetic?size=50000x50000`: H&E-like RGB;
    /// - `patina:synthetic?size=60000x40000&channels=20`: 16-bit multiplex
    ///   with 20 named marker channels.
    ///
    /// `tile=` sets the tile size (default 512). Every pixel is computed,
    /// so a slide of any size costs nothing on disk. Sizes are capped at
    /// 1,000,000 pixels a side and 64 channels. `None` when `uri` is not a
    /// synthetic URI or its parameters are wrong.
    pub fn from_uri(uri: &str) -> Option<Self> {
        let rest = uri.strip_prefix(SYNTHETIC_URI)?;
        let query = match rest {
            "" => "",
            q => q.strip_prefix('?')?,
        };
        let (mut w, mut h, mut channels, mut tile) = (50_000u64, 50_000u64, 0usize, 512u32);
        for part in query.split('&').filter(|p| !p.is_empty()) {
            let (k, v) = part.split_once('=')?;
            match k {
                "size" => {
                    let (a, b) = v.split_once('x')?;
                    w = a.parse().ok()?;
                    h = b.parse().ok()?;
                }
                "channels" => channels = v.parse().ok()?,
                "tile" => tile = v.parse().ok()?,
                _ => return None,
            }
        }
        let ok = (1..=1_000_000).contains(&w)
            && (1..=1_000_000).contains(&h)
            && channels <= 64
            && (64..=4096).contains(&tile);
        if !ok {
            return None;
        }
        let mut s = if channels == 0 {
            Self::new(w, h, tile)
        } else {
            Self::multiplex(w, h, tile, channels)
        };
        s.info.name = if channels == 0 {
            format!("Synthetic H&E {w} x {h}")
        } else {
            format!("Synthetic multiplex {w} x {h}, {channels} channels")
        };
        Some(s)
    }

    /// Whether `uri` names a synthetic slide [`SyntheticSource::from_uri`]
    /// can open.
    pub fn is_synthetic_uri(uri: &str) -> bool {
        Self::from_uri(uri).is_some()
    }

    /// Every cell the picture draws, in row order: the ground truth for
    /// detections on this slide. A 60,000 x 40,000 slide has about 300,000.
    pub fn cells(&self) -> Vec<SyntheticCell> {
        let (w, h) = (self.info.levels[0].width, self.info.levels[0].height);
        let n = self.info.channels.count() as u32;
        let multi = !self.info.channels.is_rgb();
        let mut out = Vec::new();
        for cy in 0..(h as f64 / CELL_GRID).ceil() as i64 {
            for cx in 0..(w as f64 / CELL_GRID).ceil() as i64 {
                let Some((x, y, radius, hash)) = nucleus_at(cx, cy) else {
                    continue;
                };
                // In the picture's own frame: a warped slide's cells are
                // not moved with it.
                if tissue(x, y) <= 0.25 || x >= w as f64 || y >= h as f64 {
                    continue;
                }
                let mut markers = 0u64;
                if multi {
                    for c in 1..n.min(64) {
                        if marker_on(cx, cy, c) {
                            markers |= 1 << c;
                        }
                    }
                }
                out.push(SyntheticCell {
                    x,
                    y,
                    radius,
                    markers,
                    hash,
                });
            }
        }
        out
    }

    /// Detections for every cell in [`SyntheticSource::cells`], as cell
    /// detection would find them: a nucleus and a cell outline, an area,
    /// a mean per channel (multiplex) or a stain value (RGB), and a class
    /// from the markers that are on.
    pub fn detections(&self) -> crate::Detections {
        let channel_names: Vec<String> = match &self.info.channels {
            Channels::Multi { channels, .. } => channels.iter().map(|c| c.name.clone()).collect(),
            _ => Vec::new(),
        };
        let mut columns = vec!["Nucleus: area".to_owned()];
        if channel_names.is_empty() {
            columns.push("Nucleus: hematoxylin mean".to_owned());
        } else {
            for (c, name) in channel_names.iter().enumerate() {
                let comp = if c == 0 { "Nucleus" } else { "Cell" };
                columns.push(format!("{comp}: {name} mean"));
            }
        }
        let on = |cell: &SyntheticCell, name: &str| {
            channel_names
                .iter()
                .position(|n| n == name)
                .is_some_and(|c| cell.markers & (1 << c) != 0)
        };
        let rows = self
            .cells()
            .into_iter()
            .map(|cell| {
                let jitter = |k: u32| f64::from((cell.hash >> k) & 0xff) / 255.0;
                let ring = |r: f64, n: usize, squash: f64| -> crate::Ring {
                    (0..n)
                        .map(|i| {
                            let a = i as f64 / n as f64 * std::f64::consts::TAU;
                            [
                                (cell.x + r * a.cos()) as f32,
                                (cell.y + r * squash * a.sin()) as f32,
                            ]
                        })
                        .collect()
                };
                let squash = 0.8 + 0.2 * jitter(24);
                let mut vals = vec![(std::f64::consts::PI * cell.radius.powi(2) * squash) as f32];
                if channel_names.is_empty() {
                    vals.push((0.4 + 0.4 * jitter(4)) as f32);
                } else {
                    for c in 0..channel_names.len() {
                        let bg = 1050.0 + 300.0 * jitter((c as u32 * 5) % 24);
                        let v = if c == 0 || (c < 64 && cell.markers & (1 << c) != 0) {
                            bg + 14_000.0 + 8_000.0 * jitter((c as u32 * 3 + 7) % 24)
                        } else {
                            bg
                        };
                        vals.push(v as f32);
                    }
                }
                let class = if channel_names.is_empty() {
                    match cell.hash % 10 {
                        0..=4 => "Tumor",
                        5..=7 => "Stroma",
                        _ => "Immune cells",
                    }
                } else if on(&cell, "PanCK") {
                    "Tumor"
                } else if on(&cell, "CD8") {
                    "CD8 T cell"
                } else if on(&cell, "CD3") {
                    "T cell"
                } else if on(&cell, "CD20") {
                    "B cell"
                } else if on(&cell, "CD68") {
                    "Macrophage"
                } else {
                    "Other"
                };
                let d = crate::Detection {
                    id: 0,
                    nucleus: ring(cell.radius, 12, squash),
                    cell: ring(cell.radius + 7.0, 16, squash),
                    class: Some(class.to_owned()),
                    parent: None,
                };
                (d, vals)
            })
            .collect();
        let mut out = crate::Detections::new();
        out.append(&columns, rows);
        out
    }

    /// `n` annotations spread over the tissue, as a GeoJSON
    /// FeatureCollection a slide's annotations can be saved from: polygons
    /// of up to a few hundred vertices, rectangles, ellipses, lines and
    /// point sets, with classes, and names and descriptions of very
    /// different lengths, so lists and labels are tested with long text.
    pub fn annotations(&self, n: usize) -> serde_json::Value {
        let (w, h) = (
            self.info.levels[0].width as f64,
            self.info.levels[0].height as f64,
        );
        let classes = [
            "Tumor",
            "Stroma",
            "Immune cells",
            "Necrosis",
            "Other",
            "Region*",
        ];
        let names = [
            "ROI",
            "Tumour core",
            "Invasive margin, upper left, reviewed twice",
            "Tertiary lymphoid structure with germinal centre (needs second opinion before sign-off)",
            "Area excluded from analysis because of a fold and out-of-focus scanning across the whole strip",
        ];
        let mut set = crate::Annotations::new(0x5eed);
        let mut i = 0usize;
        let mut k = 0i64;
        while i < n && k < (n as i64) * 50 {
            k += 1;
            let hsh = hash(k, 7);
            let f = |s: u32| f64::from((hsh >> s) & 0xff) / 255.0;
            let (cx, cy) = (f(0) * w, f(8) * h);
            if tissue(cx, cy) <= 0.25 {
                continue;
            }
            let size = (200.0 + 4000.0 * f(16).powi(2)).min(w / 4.0).min(h / 4.0);
            let shape = match i % 8 {
                0 => crate::Shape::Rectangle {
                    x: cx - size / 2.0,
                    y: cy - size / 3.0,
                    w: size,
                    h: size / 1.5,
                },
                1 => crate::Shape::Ellipse {
                    x: cx - size / 2.0,
                    y: cy - size / 2.0,
                    w: size,
                    h: size * 0.7,
                },
                2 => crate::Shape::Line {
                    a: [cx, cy],
                    b: [cx + size, cy + size / 3.0],
                },
                3 => crate::Shape::Points(
                    (0..40)
                        .map(|j| {
                            let a = j as f64 * 2.4;
                            let r = size / 2.0 * (j as f64 / 40.0).sqrt();
                            [cx + r * a.cos(), cy + r * a.sin()]
                        })
                        .collect(),
                ),
                _ => {
                    // A wobbly outline, like a hand-drawn or brushed area.
                    let m = 24 + (hsh as usize % 300);
                    let ring: Vec<crate::annotation::Pt> = (0..m)
                        .map(|j| {
                            let a = j as f64 / m as f64 * std::f64::consts::TAU;
                            let r = size / 2.0 * (1.0 + 0.15 * (a * 5.0 + f(24) * 6.0).sin());
                            [cx + r * a.cos(), cy + r * 0.8 * a.sin()]
                        })
                        .collect();
                    crate::Shape::polygon(&ring)
                }
            };
            let mut a = crate::Annotation::new(String::new(), shape);
            a.class = Some(classes[i % classes.len()].to_owned());
            if i % 3 != 2 {
                a.name = Some(format!("{} {}", names[i % names.len()], i + 1));
            }
            if i.is_multiple_of(4) {
                a.description = Some(
                    "Drawn for layout tests: a long free-text note that wraps over several lines \
                     in any panel that shows it, with no natural break for a good while."
                        .to_owned(),
                );
            }
            a.author = Some(
                if i.is_multiple_of(5) {
                    "agent"
                } else {
                    "synthetic"
                }
                .to_owned(),
            );
            set.add(a);
            i += 1;
        }
        crate::geojson::export(&set)
    }
}

fn hash(a: i64, b: i64) -> u32 {
    let mut x = (a as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ (b as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F);
    x ^= x >> 31;
    x = x.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    (x >> 32) as u32
}

/// Colour at level-0 position (`x`, `y`), drawn for a pixel covering `ds`
/// level-0 pixels.
fn pixel(x: f64, y: f64, ds: f64) -> [u8; 4] {
    // Large tissue blobs.
    let t = (x / 9000.0).sin() * (y / 7000.0).cos() + ((x + 2.0 * y) / 23000.0).sin() * 0.8;
    let mut c = [244.0f64, 242.0, 246.0];
    if t > 0.25 {
        // Eosin-pink stroma, darker towards the middle of a blob.
        let k = ((t - 0.25) * 1.5).min(1.0);
        c = [240.0 - 40.0 * k, 190.0 - 70.0 * k, 215.0 - 35.0 * k];
        // Haematoxylin-purple nuclei on a jittered 60-pixel grid. Fade them
        // when zoomed far out so coarse levels average sensibly.
        let cell = 60.0;
        let (cx, cy) = ((x / cell).floor() as i64, (y / cell).floor() as i64);
        let hsh = hash(cx, cy);
        if !hsh.is_multiple_of(3) {
            let ox = (cx as f64 + 0.25 + 0.5 * f64::from(hsh & 0xff) / 255.0) * cell;
            let oy = (cy as f64 + 0.25 + 0.5 * f64::from((hsh >> 8) & 0xff) / 255.0) * cell;
            let r = 9.0 + f64::from((hsh >> 16) & 0x7);
            let d = ((x - ox).powi(2) + (y - oy).powi(2)).sqrt();
            let cover = if ds <= 4.0 {
                ((r - d) / ds.max(1.0)).clamp(0.0, 1.0)
            } else {
                // About a quarter of each cell is nucleus.
                0.25
            };
            let n = [95.0, 60.0, 150.0];
            for i in 0..3 {
                c[i] = c[i] * (1.0 - cover) + n[i] * cover;
            }
        }
    }
    // A faint 10,000-pixel grid so panning is easy to follow.
    let line = 10_000.0;
    let width = (2.0 * ds).max(4.0);
    if x % line < width || y % line < width {
        c = [c[0] * 0.8, c[1] * 0.8, c[2] * 0.85];
    }
    [c[0] as u8, c[1] as u8, c[2] as u8, 255]
}

/// 16-bit intensity of marker channel `c` at level-0 position (`x`, `y`).
/// Cells sit on the same jittered grid as the RGB demo's nuclei; channel 0 is
/// a nuclear stain, the others mark a hashed subset of cells, some on the
/// membrane and some in the cytoplasm.
fn marker(x: f64, y: f64, ds: f64, c: u32) -> u16 {
    let tissue = (x / 9000.0).sin() * (y / 7000.0).cos() + ((x + 2.0 * y) / 23000.0).sin() * 0.8;
    let background =
        600.0 + 200.0 * f64::from(hash(x as i64 / 7, y as i64 / 7 + i64::from(c)) & 0xff) / 255.0;
    if tissue <= 0.25 {
        return background as u16;
    }
    let cell = 60.0;
    let (cx, cy) = ((x / cell).floor() as i64, (y / cell).floor() as i64);
    let hsh = hash(cx, cy);
    if hsh.is_multiple_of(3) {
        return (background * 1.5) as u16;
    }
    let ox = (cx as f64 + 0.25 + 0.5 * f64::from(hsh & 0xff) / 255.0) * cell;
    let oy = (cy as f64 + 0.25 + 0.5 * f64::from((hsh >> 8) & 0xff) / 255.0) * cell;
    let r = 9.0 + f64::from((hsh >> 16) & 0x7);
    let d = ((x - ox).powi(2) + (y - oy).powi(2)).sqrt();
    let soft = |edge: f64| ((edge) / ds.max(1.0)).clamp(0.0, 1.0);
    let v = if c == 0 {
        if ds > 4.0 { 0.3 } else { soft(r - d) }
    } else {
        // Each marker is on in about a quarter of cells.
        let on = hash(cx + i64::from(c) * 7919, cy - i64::from(c) * 104_729).is_multiple_of(4);
        if !on {
            0.0
        } else if ds > 4.0 {
            0.2
        } else if c % 2 == 1 {
            // Membrane: a ring just outside the nucleus.
            soft(2.5 - (d - r - 4.0).abs())
        } else {
            // Cytoplasm: a disc around the nucleus.
            soft(r + 7.0 - d) * 0.8
        }
    };
    (background * 1.5 + v * 40_000.0).min(65_535.0) as u16
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl TileSource for SyntheticSource {
    fn info(&self) -> &SlideInfo {
        &self.info
    }

    async fn tile(&self, key: TileKey) -> Result<Tile> {
        if self.info.channels.is_rgb() {
            self.render(key)
        } else {
            let all: Vec<u32> = (0..self.info.channels.count() as u32).collect();
            self.render_channels(key, &all)
        }
    }

    async fn tile_channels(&self, key: TileKey, channels: &[u32]) -> Result<Tile> {
        if self.info.channels.is_rgb() {
            self.render(key)
        } else {
            self.render_channels(key, channels)
        }
    }

    async fn associated(&self, name: &str) -> Result<Tile> {
        Err(PatinaError::NotFound(format!("associated image {name}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pyramid_ends_at_one_tile() {
        let s = SyntheticSource::new(10_000, 6_000, 256);
        let info = s.info();
        assert_eq!(info.levels[0].width, 10_000);
        let last = info.levels.last().unwrap();
        assert!(last.width <= 256 && last.height <= 256);
        assert_eq!(info.tile_grid(0), Some((40, 24)));
    }

    #[test]
    fn multiplex_reads_only_requested_channels() {
        let s = SyntheticSource::multiplex(2000, 2000, 256, 10);
        assert_eq!(s.info().channels.count(), 10);
        let t = pollster::block_on(s.tile_channels(TileKey::new(0, 1, 1), &[0, 4])).unwrap();
        let TileData::Channels {
            pixel_type,
            channels,
            planes,
        } = &t.data
        else {
            panic!("expected planes");
        };
        assert_eq!(
            (*pixel_type, channels.as_slice()),
            (PixelType::U16, &[0u32, 4][..])
        );
        assert_eq!(planes.len(), 2);
        assert_eq!(planes[0].len(), 256 * 256 * 2);
        // Nuclei make channel 0 vary.
        assert!(planes[0].chunks(2).any(|p| p != &planes[0][..2]));
        assert!(pollster::block_on(s.tile_channels(TileKey::new(0, 0, 0), &[10])).is_err());
    }

    #[test]
    fn synthetic_uris() {
        let s = SyntheticSource::from_uri("patina:synthetic?size=60000x40000&channels=20").unwrap();
        assert_eq!(s.info().levels[0].width, 60_000);
        assert_eq!(s.info().channels.count(), 20);
        let Channels::Multi { channels, .. } = &s.info().channels else {
            panic!("expected channels");
        };
        assert_eq!(channels[8].name, "CD4");
        assert_eq!(channels[16].name, "CD31");
        let rgb = SyntheticSource::from_uri("patina:synthetic?size=1000x800").unwrap();
        assert!(rgb.info().channels.is_rgb());
        assert!(SyntheticSource::from_uri("patina:synthetic").is_some());
        for bad in [
            "patina:demo",
            "patina:synthetic?size=10",
            "patina:synthetic?colour=red",
            "patina:synthetic?size=0x10",
            "patina:synthetic?channels=500",
            "patina:syntheticx",
        ] {
            assert!(SyntheticSource::from_uri(bad).is_none(), "{bad}");
        }
        // Past the 32 named markers, names repeat with a suffix.
        assert_eq!(marker_name(32).0, "DAPI-2");
    }

    #[test]
    fn cells_are_where_the_picture_draws_them() {
        let s = SyntheticSource::from_uri("patina:synthetic?size=6000x4000&channels=8").unwrap();
        let cells = s.cells();
        assert!(cells.len() > 1000, "{}", cells.len());
        // The DAPI channel is bright at every nucleus centre.
        for c in cells.iter().step_by(97) {
            let v = marker(c.x, c.y, 1.0, 0);
            assert!(v > 20_000, "dim nucleus at {c:?}: {v}");
        }
        let d = s.detections();
        assert_eq!(d.len(), cells.len());
        assert_eq!(d.columns().len(), 1 + 8);
        assert_eq!(d.columns()[2], "Cell: CD3 mean");
        assert!(d.items().iter().all(|i| i.is_cell() && i.class.is_some()));
        let back = crate::Detections::decode(&d.encode()).unwrap();
        assert_eq!(back.len(), d.len());
    }

    #[test]
    fn annotations_have_long_names_and_every_shape() {
        let s = SyntheticSource::from_uri("patina:synthetic?size=50000x50000").unwrap();
        let fc = s.annotations(200);
        let features = fc["features"].as_array().unwrap();
        assert_eq!(features.len(), 200);
        let text = fc.to_string();
        for kind in ["Polygon", "LineString", "MultiPoint"] {
            assert!(text.contains(kind), "no {kind}");
        }
        assert!(text.contains("needs second opinion"));
    }

    #[test]
    fn edge_tiles_are_clipped() {
        let s = SyntheticSource::new(1000, 700, 512);
        let t = pollster::block_on(s.tile(TileKey::new(0, 1, 1))).unwrap();
        assert_eq!((t.width, t.height), (488, 188));
        assert!(pollster::block_on(s.tile(TileKey::new(0, 2, 0))).is_err());
    }
}
