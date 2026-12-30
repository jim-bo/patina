//! A whole slide in numbers: its tissue cut into tiles, and each tile
//! described by a pretrained image network. Slide-level models learn from
//! these instead of from pixels.
//!
//! The file has the layout that Trident and tools around it read: `features`
//! (tiles x numbers) and `coords` (each tile's top-left corner in level-0
//! pixels), with the tiles' size in the attributes of `coords`.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::sync_channel;

use patina_core::{Channels, Progress, TileSource};
use patina_stats::Rng;
use rayon::prelude::*;
use serde_json::{Value, json};

use crate::ModelCard;
use crate::fluorescence::Fluorescence;
use crate::hdf5::{self, Attribute, Dataset, Numbers};
use crate::image::{Bands, read_region};

type Result<T> = std::result::Result<T, String>;

/// Changes when the same slide and settings would give other numbers.
pub const VERSION: u32 = 1;

/// Tiles read ahead, and given to the network, at once.
const BATCH: usize = 32;
/// Microns per pixel of the picture that tissue is looked for in.
const OVERVIEW_UM: f64 = 16.0;
/// A pixel is tissue when its strongest and weakest colour differ by this
/// much. Glass is grey; stained tissue is not.
const COLOUR: f32 = 15.0;

/// A network that describes whole tiles.
pub trait TileEncoder: Send + Sync {
    fn id(&self) -> &str;
    /// Side of the tiles it is given, pixels. It may shrink them itself.
    fn tile(&self) -> usize;
    /// Numbers per tile.
    fn dim(&self) -> usize;
    /// The channels it reads, if it is for fluorescence slides.
    fn fluorescence(&self) -> Option<&Fluorescence> {
        None
    }
    /// Describe tiles of RGB pixels (0 to 255), or of those channels, one
    /// after another.
    fn encode(&self, pixels: &[f32], tiles: usize) -> Result<Vec<f32>>;
}

/// The model cards of the networks that can describe tiles, among the models
/// in `dirs`.
pub fn installed(dirs: &[PathBuf]) -> Vec<ModelCard> {
    let mut cards = crate::find_models(dirs);
    cards.retain(|c| [crate::dinov2::KIND, crate::timm::KIND].contains(&c.kind.as_str()));
    cards
}

/// The network named `id` from the models in `dirs`.
pub fn open(id: &str, dirs: &[PathBuf]) -> Result<Arc<dyn TileEncoder>> {
    let card = installed(dirs).into_iter().find(|c| c.name == id);
    match card {
        Some(c) if c.kind == crate::timm::KIND => Ok(crate::timm::open(&c)?),
        _ => Ok(crate::dinov2::open(id, dirs)?),
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Params {
    /// Microns per pixel the tiles are read at.
    pub pixel_size_um: f64,
    /// The part of a tile that has to be tissue. Of fluorescence slides,
    /// tiles are found by how bright they are instead.
    pub min_tissue: f64,
    /// At most this many tiles, drawn by chance from all that are tissue. The
    /// same slide gives the same ones. All of them when `None`.
    pub tiles: Option<usize>,
}

impl Params {
    pub fn from_value(v: &Value) -> Result<Self> {
        let number = |key: &str, default: f64, min: f64, max: f64| match &v[key] {
            Value::Null => Ok(default),
            x => x
                .as_f64()
                .filter(|x| (min..=max).contains(x))
                .ok_or_else(|| format!("{key}: a number from {min} to {max}")),
        };
        let tiles = match &v["tiles"] {
            Value::Null => None,
            x => Some(
                x.as_u64()
                    .filter(|n| *n > 0)
                    .ok_or("tiles: a whole number from 1")? as usize,
            ),
        };
        Ok(Self {
            tiles,
            pixel_size_um: number("pixel_size_um", 0.5, 0.1, 20.0)?,
            min_tissue: number("min_tissue", 0.25, 0.0, 1.0)?,
        })
    }

    /// With every setting said.
    pub fn to_value(self) -> Value {
        let mut all = json!({
            "pixel_size_um": self.pixel_size_um, "min_tissue": self.min_tissue,
            "version": VERSION,
        });
        if let Some(n) = self.tiles {
            all["tiles"] = n.into();
        }
        all
    }

    /// The tiles to describe, in the order they lie on the slide.
    fn some(&self, mut coords: Vec<[i64; 2]>) -> Vec<[i64; 2]> {
        let Some(n) = self.tiles.filter(|n| *n < coords.len()) else {
            return coords;
        };
        let mut rng = Rng::new(1);
        for i in 0..n {
            let j = i + rng.below(coords.len() - i);
            coords.swap(i, j);
        }
        coords.truncate(n);
        coords.sort_by_key(|[x, y]| (*y, *x));
        coords
    }
}

/// A slide's tiles in numbers.
#[derive(Debug, Clone, PartialEq)]
pub struct Embedded {
    pub encoder: String,
    pub dim: usize,
    pub features: Vec<f32>,
    /// Top-left corners in level-0 pixels.
    pub coords: Vec<[i64; 2]>,
    /// Tile side, in pixels as read and in level-0 pixels.
    pub tile: usize,
    pub tile_level0: f64,
    pub pixel_size_um: f64,
    pub slide_size: [u64; 2],
}

/// The grid of tiles with enough tissue, as level-0 corners.
pub(crate) fn tissue_tiles(
    source: &dyn TileSource,
    side: f64,
    um0: f64,
    min: f64,
) -> Result<Vec<[i64; 2]>> {
    let info = source.info();
    let (w, h) = (info.width() as f64, info.height() as f64);
    // At least four overview pixels a tile side.
    let down = (OVERVIEW_UM / um0).min(side / 4.0).max(1.0);
    let (cols, rows) = ((w / side).floor() as usize, (h / side).floor() as usize);
    let across = (w / down).ceil() as usize;
    let per_row: Vec<Result<Vec<[i64; 2]>>> = (0..rows)
        .into_par_iter()
        .map(|r| {
            let y0 = r as f64 * side;
            let high = (side / down).ceil() as usize;
            let strip = read_region(source, 0.0, y0, across, high, down, Bands::All, 255.0)
                .map_err(|e| e.to_string())?;
            let is = |x: usize, y: usize| {
                let c = [0, 1, 2].map(|c| strip.get(x, y, c));
                let (lo, hi) = (c[0].min(c[1]).min(c[2]), c[0].max(c[1]).max(c[2]));
                hi - lo >= COLOUR
            };
            let tiles = (0..cols).filter_map(|c| {
                let x0 = c as f64 * side;
                let from = (x0 / down).floor() as usize;
                let to = (((x0 + side) / down).ceil() as usize).min(across);
                let found = (0..high)
                    .flat_map(|y| (from..to).map(move |x| (x, y)))
                    .filter(|(x, y)| is(*x, *y))
                    .count();
                let part = found as f64 / (high * (to - from)).max(1) as f64;
                (part >= min && part > 0.0).then(|| [x0.round() as i64, y0.round() as i64])
            });
            Ok(tiles.collect())
        })
        .collect();
    let mut out = Vec::new();
    for row in per_row {
        out.extend(row?);
    }
    Ok(out)
}

/// Describe the tissue of a slide. The next tiles are read while the network
/// works on the last ones.
pub fn embed(
    source: &dyn TileSource,
    encoder: &dyn TileEncoder,
    params: &Params,
    progress: &Progress,
) -> Result<Embedded> {
    let info = source.info();
    let glow = match (encoder.fluorescence(), &info.channels) {
        (None, Channels::Rgb) => None,
        (None, _) => {
            return Err("the encoder reads brightfield slides, and this one has channels".into());
        }
        (Some(f), has) => {
            let bands = f.bands(has);
            Some((
                f,
                bands.map_err(|e| format!("the slide can't be read by this encoder: {e}"))?,
            ))
        }
    };
    let um0 = info.microns_per_pixel.filter(|x| *x > 0.0);
    let um0 = um0.ok_or("the slide's pixel size is not known: set it first")?;
    let down = params.pixel_size_um / um0;
    let (tile, dim) = (encoder.tile(), encoder.dim());
    let side = tile as f64 * down;
    progress.set_message("Finding tissue");
    let coords = match &glow {
        None => tissue_tiles(source, side, um0, params.min_tissue)?,
        Some((f, bands)) => f.tiles(source, side, bands)?,
    };
    if coords.is_empty() {
        return Err("no tissue found on the slide".into());
    }
    let coords = params.some(coords);
    progress.set_total(coords.len());
    progress.set_message("Describing tiles");
    let mut features = Vec::with_capacity(coords.len() * dim);
    let (send, read) = sync_channel::<Result<(Vec<f32>, usize)>>(2);
    std::thread::scope(|s| {
        s.spawn(|| {
            let send = send;
            for batch in coords.chunks(BATCH) {
                if progress.cancelled() {
                    return;
                }
                let tiles: Result<Vec<Vec<f32>>> = batch
                    .par_iter()
                    .map(|[x, y]| {
                        let (x, y) = (*x as f64, *y as f64);
                        if let Some((f, bands)) = &glow {
                            let pixels = f.read(source, [x, y], tile, down, bands)?;
                            return Ok(pixels.into_iter().map(f32::from).collect());
                        }
                        read_region(source, x, y, tile, tile, down, Bands::All, 255.0)
                            .map(|i| i.data)
                            .map_err(|e| e.to_string())
                    })
                    .collect();
                let failed = tiles.is_err();
                let sent = send.send(tiles.map(|t| (t.concat(), batch.len())));
                if sent.is_err() || failed {
                    return;
                }
            }
        });
        // Dropped at the end, or on an error, so that the reader stops.
        for batch in read {
            let (pixels, n) = batch?;
            if progress.cancelled() {
                break;
            }
            features.extend(encoder.encode(&pixels, n)?);
            progress.set_done(features.len() / dim);
        }
        Ok::<_, String>(())
    })?;
    if progress.cancelled() {
        return Err(patina_core::analysis::CANCELLED.into());
    }
    if features.len() != coords.len() * dim {
        return Err("the network described other tiles than it was given".into());
    }
    Ok(Embedded {
        encoder: encoder.id().to_owned(),
        dim,
        features,
        coords,
        tile,
        tile_level0: side,
        pixel_size_um: params.pixel_size_um,
        slide_size: [info.width(), info.height()],
    })
}

impl Embedded {
    /// Write the file at `path`, whole or not at all. `name` is what it calls
    /// the slide, and `data` the slide's data tag.
    pub fn save(&self, path: &Path, name: &str, data: &str) -> Result<()> {
        let e = |e: std::io::Error| format!("{}: {e}", path.display());
        let text = |s: &str| Attribute::Text(s.to_owned());
        // Trident gives magnifications; a pixel is 10 microns at 1x. The
        // slide's own is a round number there, and the tiles' is not: their
        // ratio says how much of the slide a tile covers.
        let level0 = (10.0 / (self.pixel_size_um * self.tile as f64 / self.tile_level0)).round();
        let target = level0 * self.tile as f64 / self.tile_level0;
        let coords: Vec<i64> = self.coords.iter().flatten().copied().collect();
        let n = self.coords.len();
        let datasets = [
            Dataset {
                name: "features",
                shape: vec![n, self.dim],
                data: Numbers::F32(&self.features),
                attributes: vec![("name", text(name)), ("encoder", text(&self.encoder))],
            },
            Dataset {
                name: "coords",
                shape: vec![n, 2],
                data: Numbers::I64(&coords),
                attributes: vec![
                    ("name", text(name)),
                    ("patch_size", Attribute::Int(self.tile as i64)),
                    (
                        "patch_size_level0",
                        Attribute::Int(self.tile_level0.round() as i64),
                    ),
                    ("overlap", Attribute::Int(0)),
                    ("level0_magnification", Attribute::Int(level0 as i64)),
                    ("target_magnification", Attribute::Float(target)),
                    ("level0_width", Attribute::Int(self.slide_size[0] as i64)),
                    ("level0_height", Attribute::Int(self.slide_size[1] as i64)),
                    ("pixel_size_um", Attribute::Float(self.pixel_size_um)),
                    ("data_tag", text(data)),
                    (
                        "made_by",
                        text(concat!("Patina ", env!("CARGO_PKG_VERSION"))),
                    ),
                ],
            },
        ];
        let part = path.with_extension(format!("part-{}", std::process::id()));
        let write = || {
            let mut f = std::io::BufWriter::new(std::fs::File::create(&part)?);
            hdf5::write(&mut f, &datasets)?;
            f.into_inner()?.sync_all()?;
            std::fs::rename(&part, path)
        };
        write().map_err(|err| {
            let _ = std::fs::remove_file(&part);
            e(err)
        })
    }
}

/// What an embedding file holds, without its numbers.
#[derive(Debug, Clone, PartialEq)]
pub struct About {
    pub tiles: usize,
    /// Numbers per tile.
    pub dim: usize,
    /// The network that made it, if the file says.
    pub encoder: Option<String>,
    pub pixel_size_um: Option<f64>,
}

/// Look at the embedding file at `path`: one of Patina's, or another with the
/// same two datasets. Some have a leading axis of one slide.
pub fn about(path: &Path) -> Result<About> {
    let bad = |what: &str| format!("{}: {what}", path.display());
    let e = |e: hdf5_reader::error::Error| bad(&e.to_string());
    let file = hdf5_reader::Hdf5File::open(path).map_err(e)?;
    let features = file.dataset("features").map_err(e)?;
    let (tiles, dim) = match features.shape() {
        [n, d] | [1, n, d] => (*n as usize, *d as usize),
        other => return Err(bad(&format!("features of shape {other:?}"))),
    };
    let encoder = features.attribute("encoder").ok();
    let coords = file.dataset("coords").ok();
    let pixel = coords.and_then(|c| c.attribute("pixel_size_um").ok());
    Ok(About {
        tiles,
        dim,
        encoder: encoder.and_then(|a| a.read_string().ok()),
        pixel_size_um: pixel.and_then(|a| a.read_as_f64().ok()),
    })
}

/// The numbers of the embedding file at `path`, tile by tile, as
/// [`about`] describes them.
pub fn read(path: &Path) -> Result<Vec<f32>> {
    let bad = |what: &str| format!("{}: {what}", path.display());
    let e = |e: hdf5_reader::error::Error| bad(&e.to_string());
    let file = hdf5_reader::Hdf5File::open(path).map_err(e)?;
    let features = file.dataset("features").map_err(e)?;
    let numbers = features.read_array::<f32>().map_err(e)?;
    let numbers: Vec<f32> = numbers.iter().copied().collect();
    match numbers.iter().all(|v| v.is_finite()) {
        true => Ok(numbers),
        false => Err(bad("some of its numbers are missing or infinite")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use patina_core::SyntheticSource;

    /// Describes a tile by its mean colour.
    struct Mean;

    impl TileEncoder for Mean {
        fn id(&self) -> &str {
            "mean"
        }
        fn tile(&self) -> usize {
            64
        }
        fn dim(&self) -> usize {
            3
        }
        fn encode(&self, pixels: &[f32], tiles: usize) -> Result<Vec<f32>> {
            let one = pixels.len() / tiles;
            let mean = |t: &[f32], c: usize| {
                let v = t.iter().skip(c).step_by(3);
                v.sum::<f32>() / (one / 3) as f32
            };
            let tiles = pixels.chunks_exact(one);
            Ok(tiles.flat_map(|t| [0, 1, 2].map(|c| mean(t, c))).collect())
        }
    }

    /// The same for two channels, less a third.
    struct Glow(Fluorescence);

    impl TileEncoder for Glow {
        fn id(&self) -> &str {
            "glow"
        }
        fn tile(&self) -> usize {
            64
        }
        fn dim(&self) -> usize {
            2
        }
        fn fluorescence(&self) -> Option<&Fluorescence> {
            Some(&self.0)
        }
        fn encode(&self, pixels: &[f32], tiles: usize) -> Result<Vec<f32>> {
            let tiles = pixels.chunks_exact(pixels.len() / tiles);
            let mean = |t: &[f32], c| t.iter().skip(c).step_by(2).sum::<f32>() / 4096.0;
            Ok(tiles.flat_map(|t| [mean(t, 0), mean(t, 1)]).collect())
        }
    }

    #[test]
    fn a_fluorescence_slide_is_described_by_its_channels() {
        use crate::fluorescence::Channel;
        // Four tiles, the second of which is bright.
        let plane = |dim: f32, bright: f32| -> Vec<f32> {
            let of = |i: usize| if i % 256 / 64 == 1 { bright } else { dim };
            (0..256 * 64).map(of).collect()
        };
        let planes = [
            ("DAPI", plane(10.0, 110.0)),
            ("AF", plane(5.0, 10.0)),
            ("CD8", plane(8.0, 60.0)),
        ];
        let planes = planes.map(|(n, p)| (n.to_owned(), p)).to_vec();
        let source = crate::memory::MemorySource::channels(256, 64, planes, Some(0.5));
        let channel = |name: &str, white: f64| Channel {
            name: name.into(),
            white,
        };
        let glow = |name: &str| {
            Glow(Fluorescence {
                channels: vec![channel(name, 100.0), channel("DAPI", 200.0)],
                subtract: Some("AF".into()),
            })
        };
        let params = Params::from_value(&Value::Null).unwrap();
        let run = |net: &dyn TileEncoder| embed(&source, net, &params, &Progress::new());
        let made = run(&glow("cd8")).unwrap();
        assert_eq!(made.coords, [[64, 0]]);
        // Half of full, as bytes.
        assert_eq!(made.features, [128.0, 128.0]);
        assert!(run(&glow("CD3")).unwrap_err().contains("no channel CD3"));
        assert!(run(&Mean).unwrap_err().contains("brightfield"));
        let stained = SyntheticSource::new(1000, 1000, 256);
        assert!(embed(&stained, &glow("CD8"), &params, &Progress::new()).is_err());
    }

    #[test]
    fn the_file_holds_the_tissue_of_the_slide() {
        let source = SyntheticSource::new(8000, 6000, 512);
        let params = Params::from_value(&json!({ "pixel_size_um": 4.0 })).unwrap();
        let r = embed(&source, &Mean, &params, &Progress::new()).unwrap();
        let info = source.info();
        let all = (info.width() as f64 / r.tile_level0).floor()
            * (info.height() as f64 / r.tile_level0).floor();
        assert!(!r.coords.is_empty() && r.coords.len() as f64 <= all);
        // Each row belongs to its own tile, in order.
        for i in [0, r.coords.len() / 2, r.coords.len() - 1] {
            let [x, y] = r.coords[i].map(|v| v as f64);
            let down = r.tile_level0 / 64.0;
            let t = read_region(&source, x, y, 64, 64, down, Bands::All, 255.0).unwrap();
            assert_eq!(r.features[i * 3..][..3], Mean.encode(&t.data, 1).unwrap());
        }

        let dir = std::env::temp_dir().join(format!("patina-embed-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.h5");
        r.save(&path, "s1", "identified").unwrap();
        let found = about(&path).unwrap();
        assert_eq!((found.tiles, found.dim), (r.coords.len(), 3));
        assert_eq!(found.encoder.as_deref(), Some(r.encoder.as_str()));
        assert_eq!(found.pixel_size_um, Some(r.pixel_size_um));
        assert_eq!(super::read(&path).unwrap(), r.features);
        let f = hdf5_reader::Hdf5File::open(&path).unwrap();
        let features = f.dataset("features").unwrap();
        assert_eq!(features.shape(), [r.coords.len() as u64, 3]);
        let read = features.read_array::<f32>().unwrap();
        assert!(read.iter().eq(r.features.iter()));
        let coords = f.dataset("coords").unwrap();
        // Trident works out how much of the slide a tile covers from the two
        // magnifications, 2.5x here (#599).
        let number = |name: &str| coords.attribute(name).unwrap().read_as_f64().unwrap();
        let magnified = number("level0_magnification") / number("target_magnification");
        let side = (number("patch_size") * magnified).round();
        assert_eq!(side, number("patch_size_level0"));
        let coords = coords.read_array::<i64>().unwrap();
        assert!(coords.iter().eq(r.coords.iter().flatten()));
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn some_of_the_tiles_are_the_same_ones_each_time() {
        let source = SyntheticSource::new(8000, 6000, 512);
        let run = |tiles: Value| {
            let params = json!({ "pixel_size_um": 4.0, "tiles": tiles });
            let params = Params::from_value(&params).unwrap();
            embed(&source, &Mean, &params, &Progress::new()).unwrap()
        };
        let (all, some) = (run(Value::Null), run(json!(5)));
        assert_eq!(some.coords.len(), 5);
        assert_eq!(some, run(json!(5)));
        // In the order of the slide, each with its own numbers, and not
        // simply the first ones.
        assert_ne!(some.coords, all.coords[..5]);
        let at = |c: &[i64; 2]| all.coords.iter().position(|a| a == c).unwrap();
        let at: Vec<usize> = some.coords.iter().map(at).collect();
        assert!(at.is_sorted_by(|a, b| a < b));
        for (i, a) in at.iter().enumerate() {
            assert_eq!(some.features[i * 3..][..3], all.features[a * 3..][..3]);
        }
        assert_eq!(run(json!(1_000_000)), all);
    }

    #[test]
    fn settings_out_of_range_are_refused() {
        assert!(Params::from_value(&json!({ "tiles": 0 })).is_err());
        assert!(Params::from_value(&json!({ "pixel_size_um": 0 })).is_err());
        assert!(Params::from_value(&json!({ "min_tissue": "much" })).is_err());
        assert_eq!(
            Params::from_value(&Value::Null).unwrap().to_value()["pixel_size_um"],
            0.5
        );
    }
}
