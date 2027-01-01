//! [`TileSource`] for OME-Zarr (OME-NGFF) images on the local file system.
//!
//! wsi-rs has no Zarr reader, so Patina reads OME-Zarr itself: the NGFF
//! metadata (`multiscales`, `omero`) is parsed here, and the arrays are read
//! with [zarrs](https://zarrs.dev), which handles Zarr v2 (NGFF 0.4 and
//! earlier) and Zarr v3 (NGFF 0.5) and the usual codecs (blosc, zlib, gzip,
//! zstd, sharding).
//!
//! What is read:
//!
//! * The first `multiscales` entry of the image group. A bioformats2raw
//!   layout (a root group with `bioformats2raw.layout` and the image in
//!   `0/`) opens its first image. Its other images (`1/`, `2/`, ...) are
//!   the file's associated images, named from `OME/METADATA.ome.xml`:
//!   `label`, `macro` (a macro or overview), `thumbnail`, or `series-N`
//!   for anything else, so that a label kept in a converted file is still
//!   found. Plates and NGFF label images (segmentations) are not read.
//! * Axes may be any subset of `t`, `c`, `z`, `y`, `x` in NGFF order, with
//!   `y` and `x` last. Time point 0 and z-plane 0 are shown; picking other
//!   planes is future work.
//! * Pyramid levels are the `datasets` in order. The downsample of a level is
//!   level-0 width over that level's width.
//! * Microns per pixel come from level 0's `x` scale when the `x` axis has a
//!   unit of micrometer, nanometer or millimeter.
//! * Three 8-bit channels with an `omero` rendering model of `color` (or
//!   labelled R, G, B) are shown as RGB brightfield. Everything else is
//!   [`Channels::Multi`]: uint8, uint16, uint32 and float32 keep their type;
//!   int8, int16, int32 and float64 are converted to float32. 64-bit integers
//!   are not supported.
//! * Channel names come from `omero.channels[].label` and colours from
//!   `omero.channels[].color`, unless every channel is white (a common
//!   "no colour chosen" default), in which case Patina picks colours.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use patina_types::{
    ChannelInfo, Channels, LevelInfo, PatinaError, PixelType, Result, SlideInfo, Tile, TileData,
    TileKey, TileSource,
};
use serde_json::{Map, Value};
use zarrs::array::{Array, ArraySubset, ElementOwned};
use zarrs::filesystem::FilesystemStore;

use crate::wsi::TILE_SIZE;

/// How samples are stored in the arrays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stored {
    U8,
    U16,
    U32,
    F32,
    // Converted to float32 for display.
    I8,
    I16,
    I32,
    F64,
}

impl Stored {
    fn parse(dtype: &str) -> Option<Self> {
        // Zarr v2 dtype strings ("<u2", "|u1") and Zarr v3 names ("uint16").
        let t = dtype.trim_start_matches(['<', '>', '|', '=']);
        Some(match t {
            "u1" | "uint8" => Stored::U8,
            "u2" | "uint16" => Stored::U16,
            "u4" | "uint32" => Stored::U32,
            "f4" | "float32" => Stored::F32,
            "i1" | "int8" => Stored::I8,
            "i2" | "int16" => Stored::I16,
            "i4" | "int32" => Stored::I32,
            "f8" | "float64" => Stored::F64,
            _ => return None,
        })
    }

    fn pixel_type(self) -> PixelType {
        match self {
            Stored::U8 => PixelType::U8,
            Stored::U16 => PixelType::U16,
            Stored::U32 => PixelType::U32,
            _ => PixelType::F32,
        }
    }
}

/// Positions of the NGFF axes in each array's dimensions.
#[derive(Debug, Clone, Copy)]
struct Axes {
    ndim: usize,
    c: Option<usize>,
    y: usize,
    x: usize,
}

struct Level {
    array: Array<FilesystemStore>,
}

/// An OME-Zarr image opened from a directory.
pub struct OmeZarrSlide {
    info: SlideInfo,
    levels: Vec<Level>,
    axes: Axes,
    stored: Stored,
    rgb: bool,
    channel_count: u32,
    /// Associated images: name and the series group they are in.
    extras: Vec<(String, PathBuf)>,
}

fn backend(e: impl std::fmt::Display) -> PatinaError {
    PatinaError::Backend(e.to_string())
}

fn unsupported(msg: impl Into<String>) -> PatinaError {
    PatinaError::Unsupported(msg.into())
}

/// The attributes of a group, from Zarr v3 `zarr.json` or v2 `.zattrs`.
/// NGFF 0.5 keeps its metadata under an `ome` key; that is flattened here
/// so both versions look alike.
fn group_attrs(dir: &Path) -> Result<Option<Map<String, Value>>> {
    let v3 = dir.join("zarr.json");
    let v2 = dir.join(".zattrs");
    let attrs = if v3.is_file() {
        let doc: Value = read_json(&v3)?;
        match doc.get("attributes") {
            Some(Value::Object(m)) => m.clone(),
            _ => Map::new(),
        }
    } else if v2.is_file() {
        match read_json(&v2)? {
            Value::Object(m) => m,
            _ => Map::new(),
        }
    } else {
        return Ok(None);
    };
    Ok(Some(match attrs.get("ome") {
        Some(Value::Object(ome)) => {
            let mut flat = attrs.clone();
            for (k, v) in ome {
                flat.insert(k.clone(), v.clone());
            }
            flat
        }
        _ => attrs,
    }))
}

fn read_json(path: &Path) -> Result<Value> {
    let text = std::fs::read_to_string(path)?;
    serde_json::from_str(&text).map_err(|e| backend(format!("{}: {e}", path.display())))
}

/// The data type of an array, from its `zarr.json` or `.zarray`.
fn array_dtype(dir: &Path) -> Result<String> {
    let v3 = dir.join("zarr.json");
    let (doc, key) = if v3.is_file() {
        (read_json(&v3)?, "data_type")
    } else {
        (read_json(&dir.join(".zarray"))?, "dtype")
    };
    match doc.get(key) {
        Some(Value::String(s)) => Ok(s.clone()),
        Some(other) => Err(unsupported(format!("Zarr data type {other}"))),
        None => Err(backend(format!("{}: no data type", dir.display()))),
    }
}

/// The names of the images in an OME-XML document, in order (`<Image
/// Name="...">`; an image without a name gives an empty string).
fn ome_image_names(xml: &str) -> Vec<String> {
    let Ok(doc) = roxmltree::Document::parse_with_options(
        xml,
        roxmltree::ParsingOptions {
            allow_dtd: true,
            ..Default::default()
        },
    ) else {
        return Vec::new();
    };
    doc.root_element()
        .children()
        .filter(|n| n.is_element() && n.tag_name().name() == "Image")
        .map(|n| n.attribute("Name").unwrap_or("").to_owned())
        .collect()
}

/// What an associated image is called in Patina, from its OME name:
/// Bio-Formats names them "label image", "macro image", "overview",
/// "thumbnail" and so on.
fn associated_name(ome_name: &str, series: usize) -> String {
    let n = ome_name.to_lowercase();
    if n.contains("label") || n.contains("barcode") {
        "label".into()
    } else if n.contains("macro") || n.contains("overview") {
        "macro".into()
    } else if n.contains("thumbnail") {
        "thumbnail".into()
    } else {
        format!("series-{series}")
    }
}

/// The other images of a bioformats2raw layout: every series group after
/// the first (`1/`, `2/`, ...) that holds a multiscales image, named from
/// `OME/METADATA.ome.xml`.
fn bioformats2raw_extras(root: &Path) -> Vec<(String, PathBuf)> {
    let names = std::fs::read_to_string(root.join("OME").join("METADATA.ome.xml"))
        .map(|x| ome_image_names(&x))
        .unwrap_or_default();
    let mut out: Vec<(String, PathBuf)> = Vec::new();
    for series in 1usize.. {
        let dir = root.join(series.to_string());
        let Ok(Some(attrs)) = group_attrs(&dir) else {
            break;
        };
        if !attrs.contains_key("multiscales") {
            continue;
        }
        let ome = names.get(series).map(String::as_str).unwrap_or("");
        let mut name = associated_name(ome, series);
        if out.iter().any(|(n, _)| *n == name) {
            name = format!("{name}-{series}");
        }
        out.push((name, dir));
    }
    out
}

/// Largest side of an associated image as it is read: labels and macros
/// are small; a big extra image is read at a coarser level.
const ASSOCIATED_MAX: u64 = 4096;

/// Find the image group: `root` itself, or `root/0` for bioformats2raw.
fn find_image(root: &Path) -> Result<(PathBuf, Map<String, Value>)> {
    let attrs = group_attrs(root)?.ok_or_else(|| {
        unsupported(format!(
            "{} is not a Zarr group (no zarr.json or .zattrs)",
            root.display()
        ))
    })?;
    if attrs.contains_key("multiscales") {
        return Ok((root.to_path_buf(), attrs));
    }
    let sub = root.join("0");
    if let Some(sub_attrs) = group_attrs(&sub)?
        && sub_attrs.contains_key("multiscales")
    {
        return Ok((sub, sub_attrs));
    }
    if attrs.contains_key("plate") || attrs.contains_key("well") {
        return Err(unsupported("OME-Zarr plates are not supported yet"));
    }
    Err(unsupported(format!(
        "{} has no OME-Zarr multiscales image",
        root.display()
    )))
}

fn parse_axes(ms: &Value) -> Result<(Vec<String>, Vec<Option<String>>)> {
    let Some(axes) = ms.get("axes").and_then(Value::as_array) else {
        // NGFF 0.1 and 0.2 have no axes: always 5D t, c, z, y, x.
        let names = ["t", "c", "z", "y", "x"].map(String::from).to_vec();
        return Ok((names, vec![None; 5]));
    };
    let mut names = Vec::new();
    let mut units = Vec::new();
    for a in axes {
        match a {
            // NGFF 0.3: plain strings.
            Value::String(s) => {
                names.push(s.to_lowercase());
                units.push(None);
            }
            Value::Object(o) => {
                let name = o
                    .get("name")
                    .and_then(Value::as_str)
                    .ok_or_else(|| backend("axis without a name"))?;
                names.push(name.to_lowercase());
                units.push(o.get("unit").and_then(Value::as_str).map(str::to_lowercase));
            }
            _ => return Err(backend("malformed axes")),
        }
    }
    Ok((names, units))
}

/// The `scale` of a list of coordinate transformations, if any.
fn scale_of(transforms: Option<&Value>) -> Option<Vec<f64>> {
    transforms?.as_array()?.iter().find_map(|t| {
        if t.get("type")?.as_str()? != "scale" {
            return None;
        }
        t.get("scale")?
            .as_array()?
            .iter()
            .map(Value::as_f64)
            .collect()
    })
}

fn microns(value: f64, unit: Option<&str>) -> Option<f64> {
    let factor = match unit? {
        "micrometer" | "micron" | "µm" | "um" => 1.0,
        "nanometer" | "nm" => 1e-3,
        "millimeter" | "mm" => 1e3,
        _ => return None,
    };
    Some(value * factor).filter(|v| v.is_finite() && *v > 0.0)
}

/// `RRGGBB` (optionally `#`-prefixed) to RGB.
fn hex_color(s: &str) -> Option<[u8; 3]> {
    let s = s.trim_start_matches('#');
    if s.len() != 6 {
        return None;
    }
    let v = u32::from_str_radix(s, 16).ok()?;
    Some([(v >> 16) as u8, (v >> 8) as u8, v as u8])
}

impl OmeZarrSlide {
    pub fn open(path: &Path) -> Result<Self> {
        let (image_dir, attrs) = find_image(path)?;
        let ms = attrs
            .get("multiscales")
            .and_then(Value::as_array)
            .and_then(|a| a.first())
            .ok_or_else(|| unsupported("empty multiscales"))?;

        let (names, units) = parse_axes(ms)?;
        let pos = |n: &str| names.iter().position(|a| a == n);
        let ndim = names.len();
        let (y, x) = match (pos("y"), pos("x")) {
            (Some(y), Some(x)) if ndim >= 2 && y == ndim - 2 && x == ndim - 1 => (y, x),
            _ => {
                return Err(unsupported(format!(
                    "OME-Zarr axes {names:?}: y and x must be the last two"
                )));
            }
        };
        let axes = Axes {
            ndim,
            c: pos("c"),
            y,
            x,
        };

        let datasets = ms
            .get("datasets")
            .and_then(Value::as_array)
            .filter(|d| !d.is_empty())
            .ok_or_else(|| unsupported("OME-Zarr image has no datasets"))?;

        let store = Arc::new(FilesystemStore::new(&image_dir).map_err(backend)?);
        let mut levels = Vec::new();
        let mut level_info = Vec::new();
        let mut stored = None;
        for ds in datasets {
            let rel = ds
                .get("path")
                .and_then(Value::as_str)
                .ok_or_else(|| backend("dataset without a path"))?;
            let array = Array::open(store.clone(), &format!("/{}", rel.trim_matches('/')))
                .map_err(|e| backend(format!("array {rel}: {e}")))?;
            if array.dimensionality() != ndim {
                return Err(backend(format!(
                    "array {rel} has {} dimensions, axes say {ndim}",
                    array.dimensionality()
                )));
            }
            let dtype = array_dtype(&image_dir.join(rel))?;
            let s = Stored::parse(&dtype)
                .ok_or_else(|| unsupported(format!("OME-Zarr data type {dtype}")))?;
            if stored.is_some_and(|p| p != s) {
                return Err(unsupported("pyramid levels have different data types"));
            }
            stored = Some(s);
            let shape = array.shape();
            level_info.push((shape[x], shape[y]));
            levels.push(Level { array });
        }
        let stored = stored.expect("at least one level");
        let (w0, _) = level_info[0];
        let level_info: Vec<LevelInfo> = level_info
            .into_iter()
            .map(|(w, h)| LevelInfo {
                width: w,
                height: h,
                downsample: w0 as f64 / w.max(1) as f64,
            })
            .collect();
        if level_info.iter().any(|l| l.width == 0 || l.height == 0) {
            return Err(unsupported("OME-Zarr level with zero size"));
        }

        // Level-0 x scale, times any scale set for the whole multiscales.
        let mpp = scale_of(datasets[0].get("coordinateTransformations"))
            .and_then(|s| s.get(x).copied())
            .map(|sx| {
                sx * scale_of(ms.get("coordinateTransformations"))
                    .and_then(|s| s.get(x).copied())
                    .unwrap_or(1.0)
            })
            .and_then(|sx| microns(sx, units[x].as_deref()));

        let shape0 = levels[0].array.shape();
        let channel_count = axes.c.map_or(1, |c| shape0[c]) as u32;
        let omero = attrs.get("omero");
        let omero_channels: Vec<&Value> = omero
            .and_then(|o| o.get("channels"))
            .and_then(Value::as_array)
            .map(|a| a.iter().collect())
            .unwrap_or_default();
        let label = |i: usize| {
            omero_channels
                .get(i)
                .and_then(|c| c.get("label"))
                .and_then(Value::as_str)
                .map(str::to_owned)
        };
        let model_color = omero
            .and_then(|o| o.get("rdefs"))
            .and_then(|r| r.get("model"))
            .and_then(Value::as_str)
            .is_some_and(|m| m.eq_ignore_ascii_case("color"));
        let rgb_labels = (0..3)
            .map(label)
            .zip(["r", "g", "b"])
            .all(|(l, want)| l.is_some_and(|l| l.eq_ignore_ascii_case(want)));
        let rgb = axes.c.is_some()
            && channel_count == 3
            && stored == Stored::U8
            && (model_color || rgb_labels);

        let channels = if rgb {
            Channels::Rgb
        } else {
            let colors: Vec<Option<[u8; 3]>> = (0..channel_count as usize)
                .map(|i| {
                    omero_channels
                        .get(i)
                        .and_then(|c| c.get("color"))
                        .and_then(Value::as_str)
                        .and_then(hex_color)
                })
                .collect();
            let all_white = colors.iter().flatten().all(|c| *c == [255, 255, 255]);
            Channels::Multi {
                pixel_type: stored.pixel_type(),
                channels: (0..channel_count as usize)
                    .map(|i| ChannelInfo {
                        name: label(i).unwrap_or_else(|| format!("Channel {}", i + 1)),
                        color: if all_white { None } else { colors[i] },
                        ..Default::default()
                    })
                    .collect(),
            }
        };

        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string());
        let extras = if image_dir == path {
            Vec::new()
        } else {
            bioformats2raw_extras(path)
        };
        let info = SlideInfo {
            name,
            levels: level_info,
            tile_size: TILE_SIZE,
            microns_per_pixel: mpp,
            vendor: Some("OME-Zarr".into()),
            associated: extras.iter().map(|(n, _)| n.clone()).collect(),
            channels,
        };
        Ok(Self {
            info,
            levels,
            axes,
            stored,
            rgb,
            channel_count,
            extras,
        })
    }

    /// One whole pyramid level as RGBA: the first three channels as RGB
    /// when the image has three or more 8-bit channels (associated images
    /// rarely say they are RGB), otherwise the first channel as grey,
    /// stretched to its own range.
    fn level_rgba(&self, level: usize) -> Result<Tile> {
        let lv = self
            .info
            .levels
            .get(level)
            .ok_or_else(|| backend(format!("no level {level}")))?;
        let (w, h) = (lv.width, lv.height);
        let three = self.channel_count >= 3 && self.stored == Stored::U8;
        let n = if three { 3 } else { 1 };
        let bytes = self.read_box(level, 0, n, 0, 0, w, h)?;
        let px = (w * h) as usize;
        let mut rgba = Vec::with_capacity(px * 4);
        if three {
            for i in 0..px {
                rgba.extend_from_slice(&[bytes[i], bytes[px + i], bytes[2 * px + i], 255]);
            }
        } else {
            let vals: Vec<f32> = match self.stored {
                Stored::U8 => bytes.iter().map(|&b| f32::from(b)).collect(),
                Stored::U16 => bytes
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|c| f32::from(u16::from_le_bytes(*c)))
                    .collect(),
                Stored::U32 => bytes
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|c| u32::from_le_bytes(*c) as f32)
                    .collect(),
                _ => bytes
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|c| f32::from_le_bytes(*c))
                    .collect(),
            };
            let (lo, hi) = vals
                .iter()
                .filter(|v| v.is_finite())
                .fold((f32::MAX, f32::MIN), |(a, b), &v| (a.min(v), b.max(v)));
            let span = (hi - lo).max(f32::EPSILON);
            for v in vals {
                let g = (((v - lo) / span) * 255.0).clamp(0.0, 255.0) as u8;
                rgba.extend_from_slice(&[g, g, g, 255]);
            }
        }
        Ok(Tile::rgba(w as u32, h as u32, rgba))
    }

    /// An associated image (see the module notes), read whole at the
    /// finest level no larger than [`ASSOCIATED_MAX`].
    fn read_associated(&self, name: &str) -> Result<Tile> {
        let dir = self
            .extras
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, d)| d.clone())
            .ok_or_else(|| PatinaError::NotFound(format!("associated image {name}")))?;
        let img = OmeZarrSlide::open(&dir)?;
        let levels = &img.info.levels;
        let level = (0..levels.len())
            .find(|&l| levels[l].width.max(levels[l].height) <= ASSOCIATED_MAX)
            .unwrap_or(levels.len() - 1);
        img.level_rgba(level)
    }

    /// Read channels `[c0, c0 + n)` of a tile's region as one array:
    /// `n` planes of `w * h` samples, converted to the reported pixel type
    /// and stored little-endian.
    fn read_region(&self, key: TileKey, c0: u64, n: u64) -> Result<(u32, u32, Vec<u8>)> {
        self.info.check_key(key)?;
        let (x, y, w, h) = self
            .info
            .tile_bounds(key)
            .ok_or(PatinaError::TileOutOfRange {
                level: key.level,
                col: key.col,
                row: key.row,
            })?;
        let bytes = self.read_box(key.level as usize, c0, n, x, y, u64::from(w), u64::from(h))?;
        Ok((w, h, bytes))
    }

    /// Channels `[c0, c0 + n)` of a box of one level (see [`read_region`]).
    #[allow(clippy::too_many_arguments)]
    fn read_box(
        &self,
        level: usize,
        c0: u64,
        n: u64,
        x: u64,
        y: u64,
        w: u64,
        h: u64,
    ) -> Result<Vec<u8>> {
        let array = &self.levels[level].array;
        // t = 0 and z = 0; the channel range on c; the box on y and x.
        let mut ranges = vec![0..1u64; self.axes.ndim];
        if let Some(c) = self.axes.c {
            ranges[c] = c0..c0 + n;
        }
        ranges[self.axes.y] = y..y + h;
        ranges[self.axes.x] = x..x + w;
        let subset = ArraySubset::new_with_ranges(&ranges);
        let bytes = match self.stored {
            Stored::U8 => read_as::<u8>(array, &subset, |v| vec![v])?,
            Stored::U16 => read_as::<u16>(array, &subset, |v| v.to_le_bytes().to_vec())?,
            Stored::U32 => read_as::<u32>(array, &subset, |v| v.to_le_bytes().to_vec())?,
            Stored::F32 => read_as::<f32>(array, &subset, |v| v.to_le_bytes().to_vec())?,
            Stored::I8 => read_as::<i8>(array, &subset, |v| f32::from(v).to_le_bytes().to_vec())?,
            Stored::I16 => read_as::<i16>(array, &subset, |v| f32::from(v).to_le_bytes().to_vec())?,
            Stored::I32 => read_as::<i32>(array, &subset, |v| (v as f32).to_le_bytes().to_vec())?,
            Stored::F64 => read_as::<f64>(array, &subset, |v| (v as f32).to_le_bytes().to_vec())?,
        };
        Ok(bytes)
    }

    fn read_rgb(&self, key: TileKey) -> Result<Tile> {
        let (w, h, planes) = self.read_region(key, 0, 3)?;
        let n = w as usize * h as usize;
        let mut rgba = Vec::with_capacity(n * 4);
        for i in 0..n {
            rgba.extend_from_slice(&[planes[i], planes[n + i], planes[2 * n + i], 255]);
        }
        Ok(Tile::rgba(w, h, rgba))
    }

    /// Read some channels of a tile, one plane each.
    pub fn read_channels(&self, key: TileKey, channels: &[u32]) -> Result<Tile> {
        if self.rgb {
            return self.read_rgb(key);
        }
        if let Some(&bad) = channels.iter().find(|&&c| c >= self.channel_count) {
            return Err(PatinaError::NotFound(format!("channel {bad}")));
        }
        let (mut width, mut height) = (0, 0);
        let mut planes = Vec::with_capacity(channels.len());
        // Runs of consecutive channels are read in one request: chunks that
        // hold several channels are then decoded once.
        let mut i = 0;
        while i < channels.len() {
            let mut j = i + 1;
            while j < channels.len() && channels[j] == channels[j - 1] + 1 {
                j += 1;
            }
            let (w, h, bytes) = self.read_region(key, u64::from(channels[i]), (j - i) as u64)?;
            let plane_len = bytes.len() / (j - i);
            planes.extend(bytes.chunks(plane_len.max(1)).map(<[u8]>::to_vec));
            (width, height) = (w, h);
            i = j;
        }
        if channels.is_empty() {
            let (_, _, w, h) = self
                .info
                .tile_bounds(key)
                .ok_or(PatinaError::TileOutOfRange {
                    level: key.level,
                    col: key.col,
                    row: key.row,
                })?;
            (width, height) = (w, h);
        }
        Ok(Tile {
            width,
            height,
            data: TileData::Channels {
                pixel_type: self.stored.pixel_type(),
                channels: channels.to_vec(),
                planes,
            },
        })
    }

    /// Read a whole tile: RGBA for RGB images, otherwise every channel.
    pub fn read_tile(&self, key: TileKey) -> Result<Tile> {
        if self.rgb {
            return self.read_rgb(key);
        }
        let all: Vec<u32> = (0..self.channel_count).collect();
        self.read_channels(key, &all)
    }
}

fn read_as<T: ElementOwned>(
    array: &Array<FilesystemStore>,
    subset: &ArraySubset,
    to_bytes: impl Fn(T) -> Vec<u8>,
) -> Result<Vec<u8>> {
    let values: Vec<T> = array.retrieve_array_subset(subset).map_err(backend)?;
    let mut out = Vec::with_capacity(values.len() * std::mem::size_of::<T>());
    for v in values {
        out.extend(to_bytes(v));
    }
    Ok(out)
}

#[async_trait]
impl TileSource for OmeZarrSlide {
    fn info(&self) -> &SlideInfo {
        &self.info
    }

    async fn tile(&self, key: TileKey) -> Result<Tile> {
        self.read_tile(key)
    }

    async fn tile_channels(&self, key: TileKey, channels: &[u32]) -> Result<Tile> {
        self.read_channels(key, channels)
    }

    async fn associated(&self, name: &str) -> Result<Tile> {
        self.read_associated(name)
    }
}

/// Whether `path` looks like a Zarr store: a directory, or a name ending in
/// `.zarr`.
pub fn is_zarr(path: &Path) -> bool {
    path.is_dir()
        || path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("zarr"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn write(path: &Path, bytes: &[u8]) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    fn write_json(path: &Path, v: &Value) {
        write(path, serde_json::to_string(v).unwrap().as_bytes());
    }

    /// Value of channel `c` at level-0 pixel (x, y) in the test images.
    fn value(c: u64, x: u64, y: u64) -> u16 {
        (c * 1000 + y * 10 + x) as u16
    }

    /// A (c, y, x) uint16 array as Zarr v2 with raw chunks of `chunk`.
    fn v2_array(dir: &Path, c: u64, h: u64, w: u64, chunk: [u64; 3], scale: u64) {
        write_json(
            &dir.join(".zarray"),
            &json!({
                "zarr_format": 2, "shape": [c, h, w], "chunks": chunk,
                "dtype": "<u2", "compressor": null, "fill_value": 0,
                "order": "C", "filters": null, "dimension_separator": "/"
            }),
        );
        for cc in 0..c.div_ceil(chunk[0]) {
            for cy in 0..h.div_ceil(chunk[1]) {
                for cx in 0..w.div_ceil(chunk[2]) {
                    let mut buf = Vec::new();
                    for k in 0..chunk[0] {
                        for j in 0..chunk[1] {
                            for i in 0..chunk[2] {
                                let (ch, y, x) =
                                    (cc * chunk[0] + k, cy * chunk[1] + j, cx * chunk[2] + i);
                                let v = value(ch, x * scale, y * scale);
                                buf.extend_from_slice(&v.to_le_bytes());
                            }
                        }
                    }
                    write(&dir.join(format!("{cc}/{cy}/{cx}")), &buf);
                }
            }
        }
    }

    fn multiscales(n_levels: u32, labels: &[&str], colors: &[&str]) -> Value {
        json!({
            "multiscales": [{
                "version": "0.4",
                "axes": [
                    {"name": "c", "type": "channel"},
                    {"name": "y", "type": "space", "unit": "micrometer"},
                    {"name": "x", "type": "space", "unit": "micrometer"}
                ],
                "datasets": (0..n_levels).map(|i| json!({
                    "path": i.to_string(),
                    "coordinateTransformations": [
                        {"type": "scale", "scale": [1.0, 0.25 * f64::from(1 << i), 0.25 * f64::from(1 << i)]}
                    ]
                })).collect::<Vec<_>>()
            }],
            "omero": {
                "rdefs": {"model": "greyscale"},
                "channels": labels.iter().zip(colors).map(|(l, c)| json!({"label": l, "color": c})).collect::<Vec<_>>()
            }
        })
    }

    fn planes(tile: &Tile) -> &Vec<Vec<u8>> {
        match &tile.data {
            TileData::Channels { planes, .. } => planes,
            _ => panic!("not a channel tile"),
        }
    }

    fn sample(plane: &[u8], i: usize) -> u16 {
        u16::from_le_bytes([plane[2 * i], plane[2 * i + 1]])
    }

    #[test]
    fn reads_zarr_v2_multichannel_pyramid() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("img.ome.zarr");
        write_json(&root.join(".zgroup"), &json!({"zarr_format": 2}));
        write_json(
            &root.join(".zattrs"),
            &multiscales(2, &["DAPI", "CD3", "CD8"], &["0000FF", "00FF00", "FF0000"]),
        );
        // 700 x 600 so level 0 has a partial edge tile; chunks straddle tiles.
        v2_array(&root.join("0"), 3, 600, 700, [1, 300, 300], 1);
        v2_array(&root.join("1"), 3, 300, 350, [3, 256, 256], 2);

        let s = OmeZarrSlide::open(&root).unwrap();
        let info = s.info();
        assert_eq!(info.levels.len(), 2);
        assert_eq!((info.width(), info.height()), (700, 600));
        assert_eq!(info.levels[1].downsample, 2.0);
        assert_eq!(info.microns_per_pixel, Some(0.25));
        let Channels::Multi {
            pixel_type,
            channels,
        } = &info.channels
        else {
            panic!("expected multichannel");
        };
        assert_eq!(*pixel_type, PixelType::U16);
        let names: Vec<_> = channels.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["DAPI", "CD3", "CD8"]);
        assert_eq!(channels[2].color, Some([255, 0, 0]));

        // Full tile, all channels.
        let t = s.read_tile(TileKey::new(0, 0, 0)).unwrap();
        assert_eq!((t.width, t.height), (512, 512));
        let p = planes(&t);
        assert_eq!(p.len(), 3);
        assert_eq!(sample(&p[1], 3 * 512 + 7), value(1, 7, 3));

        // Edge tile, a subset of channels in a non-consecutive order.
        let t = s.read_channels(TileKey::new(0, 1, 1), &[2, 0]).unwrap();
        assert_eq!((t.width, t.height), (188, 88));
        let p = planes(&t);
        assert_eq!(p.len(), 2);
        assert_eq!(p[0].len(), 188 * 88 * 2);
        assert_eq!(sample(&p[0], 5 * 188 + 9), value(2, 512 + 9, 512 + 5));
        assert_eq!(sample(&p[1], 0), value(0, 512, 512));

        // Level 1 holds every other pixel of level 0.
        let t = s.read_channels(TileKey::new(1, 0, 0), &[1]).unwrap();
        assert_eq!((t.width, t.height), (350, 300));
        assert_eq!(sample(&planes(&t)[0], 2 * 350 + 3), value(1, 6, 4));

        assert!(s.read_channels(TileKey::new(0, 0, 0), &[3]).is_err());
        assert!(s.read_tile(TileKey::new(0, 2, 0)).is_err());
    }

    #[test]
    fn white_channels_get_no_colour_and_missing_labels_are_numbered() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("w.zarr");
        write_json(&root.join(".zgroup"), &json!({"zarr_format": 2}));
        write_json(
            &root.join(".zattrs"),
            &multiscales(1, &["A"], &["FFFFFF", "FFFFFF"]),
        );
        v2_array(&root.join("0"), 2, 10, 10, [1, 10, 10], 1);
        let s = OmeZarrSlide::open(&root).unwrap();
        let Channels::Multi { channels, .. } = &s.info().channels else {
            panic!()
        };
        assert_eq!(channels[0].name, "A");
        assert_eq!(channels[1].name, "Channel 2");
        assert!(channels.iter().all(|c| c.color.is_none()));
    }

    #[test]
    fn reads_zarr_v3_ngff_05_rgb_inside_bioformats2raw() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("rgb.ome.zarr");
        write_json(
            &root.join("zarr.json"),
            &json!({"zarr_format": 3, "node_type": "group",
                    "attributes": {"ome": {"version": "0.5", "bioformats2raw.layout": 3}}}),
        );
        let img = root.join("0");
        write_json(
            &img.join("zarr.json"),
            &json!({"zarr_format": 3, "node_type": "group", "attributes": {"ome": {
                "version": "0.5",
                "multiscales": [{
                    "axes": [
                        {"name": "t", "type": "time"},
                        {"name": "c", "type": "channel"},
                        {"name": "z", "type": "space", "unit": "nanometer"},
                        {"name": "y", "type": "space", "unit": "nanometer"},
                        {"name": "x", "type": "space", "unit": "nanometer"}
                    ],
                    "datasets": [{"path": "0", "coordinateTransformations": [
                        {"type": "scale", "scale": [1.0, 1.0, 1.0, 500.0, 500.0]}]}]
                }],
                "omero": {"rdefs": {"model": "color"}, "channels": [
                    {"label": "R", "color": "FF0000"},
                    {"label": "G", "color": "00FF00"},
                    {"label": "B", "color": "0000FF"}]}
            }}}),
        );
        let (h, w) = (20u64, 30u64);
        let arr = img.join("0");
        write_json(
            &arr.join("zarr.json"),
            &json!({
                "zarr_format": 3, "node_type": "array",
                "shape": [2, 3, 2, h, w], "data_type": "uint8",
                "chunk_grid": {"name": "regular", "configuration": {"chunk_shape": [1, 1, 1, 16, 16]}},
                "chunk_key_encoding": {"name": "default", "configuration": {"separator": "/"}},
                "fill_value": 0,
                "codecs": [{"name": "bytes"}],
                "dimension_names": ["t", "c", "z", "y", "x"]
            }),
        );
        // Value encodes (t, c, z) so the test can tell planes apart.
        for t in 0..2u64 {
            for c in 0..3u64 {
                for z in 0..2u64 {
                    for cy in 0..h.div_ceil(16) {
                        for cx in 0..w.div_ceil(16) {
                            let mut buf = Vec::new();
                            for j in 0..16 {
                                for i in 0..16 {
                                    let (y, x) = (cy * 16 + j, cx * 16 + i);
                                    buf.push((t * 100 + c * 30 + z * 10 + (x + y) % 10) as u8);
                                }
                            }
                            write(&arr.join(format!("c/{t}/{c}/{z}/{cy}/{cx}")), &buf);
                        }
                    }
                }
            }
        }
        let s = OmeZarrSlide::open(&root).unwrap();
        assert!(s.info().channels.is_rgb());
        assert_eq!(s.info().microns_per_pixel, Some(0.5));
        let tile = s.read_tile(TileKey::new(0, 0, 0)).unwrap();
        assert_eq!((tile.width, tile.height), (30, 20));
        let TileData::Rgba8(px) = &tile.data else {
            panic!()
        };
        let i = (17 * 30 + 21) * 4;
        let base = ((17 + 21) % 10) as u8;
        assert_eq!(&px[i..i + 4], &[base, 30 + base, 60 + base, 255]);
    }

    #[test]
    fn rejects_non_zarr_directories() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(matches!(
            OmeZarrSlide::open(tmp.path()),
            Err(PatinaError::Unsupported(_))
        ));
    }

    /// The corpus synthetics from scripts/make-generated-samples.py, when
    /// `PATINA_CORPUS_DIR` points at a fetched corpus.
    #[test]
    fn corpus_generated_ome_zarr() {
        let Some(dir) = std::env::var_os("PATINA_CORPUS_DIR").map(PathBuf::from) else {
            eprintln!("PATINA_CORPUS_DIR not set; skipping");
            return;
        };
        let mx = dir.join("multiplex-ome-zarr-generated/multiplex.ome.zarr");
        if mx.exists() {
            let s = OmeZarrSlide::open(&mx).unwrap();
            let info = s.info();
            let Channels::Multi {
                pixel_type,
                channels,
            } = &info.channels
            else {
                panic!("expected multichannel")
            };
            assert_eq!(*pixel_type, PixelType::U16);
            let names: Vec<_> = channels.iter().map(|c| c.name.as_str()).collect();
            assert_eq!(
                names,
                [
                    "DAPI", "CD3", "CD4", "CD8", "CD20", "CD45", "CD68", "PanCK", "Ki67", "aSMA",
                    "PD1", "PDL1"
                ]
            );
            assert!(channels.iter().all(|c| c.color.is_none()));
            assert_eq!(info.microns_per_pixel, Some(0.499));
            assert_eq!((info.width(), info.height()), (2048, 2048));
            for level in 0..info.levels.len() as u32 {
                let (cols, rows) = info.tile_grid(level).unwrap();
                let t = s
                    .read_tile(TileKey::new(level, cols - 1, rows - 1))
                    .unwrap();
                assert_eq!(planes(&t).len(), 12);
            }
            // DAPI is lit everywhere and noise sits near 300: the tile is not empty.
            let t = s.read_channels(TileKey::new(0, 1, 1), &[0]).unwrap();
            let p = &planes(&t)[0];
            assert!((0..512 * 512).any(|i| sample(p, i) > 1000));
            // Checked against numpy when PATINA_ZARR_EXPECT="c,y,x,value".
            if let Ok(spec) = std::env::var("PATINA_ZARR_EXPECT") {
                let v: Vec<u64> = spec.split(',').map(|s| s.parse().unwrap()).collect();
                let (c, y, x) = (v[0] as u32, v[1], v[2]);
                let key = TileKey::new(0, x / 512, y / 512);
                let t = s.read_channels(key, &[c]).unwrap();
                let i = ((y % 512) * u64::from(t.width) + x % 512) as usize;
                assert_eq!(u64::from(sample(&planes(&t)[0], i)), v[3]);
            }
        }
        let rgb = dir.join("ome-zarr-generated/generated.ome.zarr");
        if rgb.exists() {
            let s = OmeZarrSlide::open(&rgb).unwrap();
            assert!(s.info().channels.is_rgb());
            assert_eq!(s.info().microns_per_pixel, Some(0.499));
            let info = s.info().clone();
            for level in 0..info.levels.len() as u32 {
                let (cols, rows) = info.tile_grid(level).unwrap();
                let t = s
                    .read_tile(TileKey::new(level, cols - 1, rows - 1))
                    .unwrap();
                assert!(matches!(t.data, TileData::Rgba8(_)));
            }
        }
    }

    /// A (c, y, x) uint8 image group with one level and raw chunks.
    fn u8_image(dir: &Path, c: u64, h: u64, w: u64, value: impl Fn(u64, u64, u64) -> u8) {
        write_json(&dir.join(".zattrs"), &multiscales(1, &[], &[]));
        write_json(&dir.join(".zgroup"), &json!({"zarr_format": 2}));
        let arr = dir.join("0");
        write_json(
            &arr.join(".zarray"),
            &json!({
                "zarr_format": 2, "shape": [c, h, w], "chunks": [c, h, w],
                "dtype": "|u1", "compressor": null, "fill_value": 0,
                "order": "C", "filters": null, "dimension_separator": "/"
            }),
        );
        let mut buf = Vec::new();
        for k in 0..c {
            for y in 0..h {
                for x in 0..w {
                    buf.push(value(k, x, y));
                }
            }
        }
        write(&arr.join("0/0/0"), &buf);
    }

    #[test]
    fn bioformats2raw_series_are_associated_images() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("he.ome.zarr");
        write_json(&root.join(".zgroup"), &json!({"zarr_format": 2}));
        write_json(&root.join(".zattrs"), &json!({"bioformats2raw.layout": 3}));
        write(
            &root.join("OME/METADATA.ome.xml"),
            br#"<?xml version="1.0"?><OME xmlns="http://www.openmicroscopy.org/Schemas/OME/2016-06"><Image ID="Image:0" Name="slide"/><Image ID="Image:1" Name="label image"/><Image ID="Image:2" Name="macro image"/><Image ID="Image:3" Name="thumbnail"/><Image ID="Image:4" Name="Scene 2"/></OME>"#,
        );
        v2_array(&root.join("0/0"), 1, 10, 10, [1, 10, 10], 1);
        write_json(&root.join("0/.zattrs"), &multiscales(1, &["DAPI"], &[]));
        u8_image(&root.join("1"), 3, 4, 6, |c, x, _| (c * 100 + x) as u8);
        u8_image(&root.join("2"), 1, 5, 5, |_, x, y| (x * 10 + y) as u8);
        u8_image(&root.join("3"), 3, 2, 2, |_, _, _| 7);
        u8_image(&root.join("4"), 3, 2, 2, |_, _, _| 9);
        let s = OmeZarrSlide::open(&root).unwrap();
        assert_eq!(
            s.info().associated,
            ["label", "macro", "thumbnail", "series-4"]
        );
        let label = pollster::block_on(s.associated("label")).unwrap();
        assert_eq!((label.width, label.height), (6, 4));
        let TileData::Rgba8(px) = &label.data else {
            panic!()
        };
        // Pixel (x=2, y=0): R = 2, G = 102, B = 202.
        assert_eq!(&px[8..12], &[2, 102, 202, 255]);
        let mac = pollster::block_on(s.associated("macro")).unwrap();
        let TileData::Rgba8(px) = &mac.data else {
            panic!()
        };
        // Grey stretched to its range: (0,0) is darkest, (4,4) brightest.
        assert_eq!(px[0], 0);
        assert_eq!(px[px.len() - 4], 255);
        assert!(pollster::block_on(s.associated("nothing")).is_err());
    }

    #[test]
    fn a_plain_ome_zarr_has_no_associated_images() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("p.zarr");
        write_json(&root.join(".zgroup"), &json!({"zarr_format": 2}));
        write_json(&root.join(".zattrs"), &multiscales(1, &["A"], &[]));
        v2_array(&root.join("0"), 1, 10, 10, [1, 10, 10], 1);
        let s = OmeZarrSlide::open(&root).unwrap();
        assert!(s.info().associated.is_empty());
    }
}
