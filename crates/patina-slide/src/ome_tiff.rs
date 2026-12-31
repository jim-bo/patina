//! [`TileSource`] for OME-TIFF, including the striped files wsi-rs rejects.
//!
//! Reads the OME-XML in the first IFD to find the image, its channels and
//! which IFD holds each channel's plane, then reads strips or tiles with the
//! small TIFF reader in [`crate::tiff`]. Pyramids stored as SubIFDs (the
//! layout of bfconvert, tifffile and QuPath) are used as they are. Files
//! without a pyramid, or whose smallest level is still large, get extra
//! levels made by 2x2 averaging, built on demand from the level below and
//! cached, so the viewer can show the whole slide without reading every
//! full-resolution pixel for every frame.
//!
//! What it shows:
//!
//! * The largest `Image` in the file (the first if several are equal, as in
//!   MCMICRO's raw cycles, which hold one image per field of view). Images
//!   named like `label`, `macro` or `thumbnail` are offered as associated
//!   images instead.
//! * The first Z section and timepoint.
//! * 8-bit RGB, in one plane or three, as [`Channels::Rgb`] and RGBA tiles; everything else as
//!   [`Channels::Multi`] with one plane per channel. 8, 16 and 32-bit unsigned
//!   and 32-bit float samples keep their type; signed integers and 64-bit
//!   floats are converted to 32-bit float.
//!
//! A set of several files, each with some of the channels (10x Genomics'
//! Xenium writes one per stain), opens whole from any of them: the others
//! are read from the same folder.
//!
//! Files without OME-XML that it reads: plain pyramids, NDPI, and
//! fluorescence QPTIFF, where PerkinElmer's and Akoya's scanners keep each
//! channel, and each smaller copy of it, as an image of the main list.
//!
//! Not supported yet: old-style JPEG compression, and picking another Z, T
//! or image.

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use patina_types::{
    ChannelInfo, Channels, LevelInfo, LruCache, PatinaError, PixelType, Result, SlideInfo, Tile,
    TileData, TileKey, TileSource, Weigh,
};

use crate::share::{Pool, Share};
use crate::source::ByteSource;
use crate::tiff::{Image, NdpiImage, SampleKind, Tiff};
use crate::wsi::TILE_SIZE;

/// The channels of a colour image that is stored as separate channels.
const RGB_PLANES: [(&str, [u8; 3]); 3] = [
    ("Red", [255, 0, 0]),
    ("Green", [0, 255, 0]),
    ("Blue", [0, 0, 255]),
];

/// The pixel of the common microscope cameras, in microns. Some files state
/// it as the size of a pixel on the slide, which the objective made smaller.
const CAMERA_PIXEL: f64 = 6.5;
/// Longer than any tissue on a glass slide of 75 mm, in microns.
const SLIDE_LENGTH: f64 = 100_000.0;

/// Decoded compressed chunks kept for neighbouring tiles. Strips span the
/// full image width, so one strip serves a whole row of tiles.
const CHUNK_CACHE_BYTES: usize = 256 << 20;
/// Tiles of the averaged levels.
const VIRTUAL_CACHE_BYTES: usize = 256 << 20;
/// Each of the two, for all open slides together: two slides side by side
/// have all they want.
static POOL: Pool = Pool::new(512 << 20, 16 << 20);
/// Most that the averaged levels made by [`OmeTiffSlide::swept`] may hold.
const SWEPT_BYTES: u64 = 128 << 20;
/// Minimum uncompressed size of a stored plane before zoomed-out virtual
/// levels (`scale >= 8`) switch from exact 2×2 box averaging to stratified
/// sampling (#1162). Smaller files — including typical single-level
/// fluorescence scans — stay on the exact average.
const SAMPLED_LEVEL_MIN_BYTES: u64 = 128 << 20;
/// Stratified rows read per `scale x scale` source cell on large uncompressed
/// tiled levels, and maximum stratified columns averaged along each read row.
const SAMPLE_ROWS_PER_CELL: usize = 4;
const SAMPLE_MAX_COLS_PER_CELL: usize = 16;

fn bad(msg: impl Into<String>) -> PatinaError {
    PatinaError::Backend(format!("OME-TIFF: {}", msg.into()))
}

#[derive(Clone)]
struct Bytes(Arc<Vec<u8>>);

impl Weigh for Bytes {
    fn weight(&self) -> usize {
        self.0.len() + 64
    }
}

/// Where one output channel's pixels live.
#[derive(Debug, Clone, Copy)]
struct PlaneRef {
    /// Which of the slide's files: an index into [`OmeTiffSlide::files`].
    file: usize,
    /// Main-chain IFD of the full-resolution plane.
    ifd: u64,
    /// Sample within that IFD, for files that store several per pixel.
    sample: u16,
}

/// What the OME-XML says about the image being shown.
#[derive(Debug, Default)]
struct OmeImage {
    name: String,
    width: u64,
    height: u64,
    channels: Vec<ChannelInfo>,
    /// Samples per pixel of each channel's plane, usually 1 (3 for RGB).
    samples_per_channel: u16,
    /// Main-chain IFD index of each channel's plane at Z=0, T=0.
    ifd_index: Vec<usize>,
    /// The other file of the set each channel's plane is in; `None` for
    /// this file. Empty when they are all in this one.
    elsewhere: Vec<Option<SetFile>>,
    mpp: Option<f64>,
}

/// Another file of a multi-file OME-TIFF set, as the OME-XML names it.
#[derive(Debug, Clone, PartialEq)]
struct SetFile {
    name: String,
    uuid: String,
}

/// An OME-TIFF file. See the module docs for what it reads.
pub struct OmeTiffSlide {
    /// The file that was opened, then the others of its set.
    files: Vec<Tiff>,
    info: SlideInfo,
    /// 8-bit RGB: one "channel" of three interleaved samples, shown as RGBA.
    rgb: bool,
    /// 8-bit colour in three planes, red, green and blue, shown as RGBA too.
    rgb_planes: bool,
    kind: SampleKind,
    out_type: PixelType,
    planes: Vec<PlaneRef>,
    /// Images per channel and stored level; parsed on first use.
    images: Vec<Vec<Mutex<Option<Arc<Image>>>>>,
    /// Number of levels stored in the file; the rest are averaged.
    stored_levels: usize,
    /// Without OME-XML: the IFDs of levels 1 and up, in the main chain
    /// rather than in SubIFDs. One list for each channel. Their images may
    /// be padded to whole tiles.
    chain_levels: Option<Vec<Vec<u64>>>,
    /// A Hamamatsu NDPI file: see [`Tiff::ndpi_level`].
    ndpi: bool,
    level0_tiled: bool,
    level0_jp2k: bool,
    /// Associated image name to the IFD offset of its first plane.
    associated: HashMap<String, u64>,
    /// By file, IFD offset and chunk.
    chunks: Mutex<LruCache<(usize, u64, usize), Bytes>>,
    virtual_tiles: Mutex<LruCache<(TileKey, usize), Bytes>>,
    share: Share,
    /// For an image in strips and with no levels of its own: the first level
    /// that [`Self::swept`] makes.
    sweep_from: Option<u32>,
    /// By channel, what it made.
    swept: Vec<Mutex<Option<Swept>>>,
}

/// Tiles of the averaged levels from [`OmeTiffSlide::sweep_from`] up.
type Swept = Arc<HashMap<TileKey, Arc<Vec<u8>>>>;

impl std::fmt::Debug for OmeTiffSlide {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OmeTiffSlide")
            .field("info", &self.info)
            .finish_non_exhaustive()
    }
}

/// True if the file is a TIFF whose first IFD carries OME-XML.
pub fn is_ome_tiff(path: &Path) -> bool {
    let Ok(t) = Tiff::open(path) else {
        return false;
    };
    matches!(t.description(t.first_ifd()), Ok(Some(d)) if d.contains("<OME"))
}

/// A TIFF whose JPEG tiles leave out their Huffman tables, in any of its
/// levels: the COBRA and TIGER slides (#311, #587).
pub fn lacks_huffman_tables(path: &Path) -> bool {
    let Ok(t) = Tiff::open(path) else {
        return false;
    };
    t.ifd_offsets().is_ok_and(|ifds| {
        ifds.iter()
            .filter_map(|&off| t.image(off).ok())
            .any(|img| t.tiles_lack_huffman_tables(&img))
    })
}

/// A TIFF without OME-XML that keeps each channel as an image of its own, all
/// of one size: what ImageJ, Fluidigm's viewer and most analysis scripts
/// write. A pyramid's images get smaller, and a colour image is one image.
fn has_a_page_per_channel(tiff: &Tiff, ifds: &[u64]) -> Result<bool> {
    let [first, second, ..] = *ifds else {
        return Ok(false);
    };
    let a = tiff.image(first)?;
    if a.samples_per_pixel != 1 {
        return Ok(false);
    }
    Ok(tiff.image(second).is_ok_and(|b| {
        (b.width, b.height, b.samples_per_pixel, b.sample) == (a.width, a.height, 1, a.sample)
    }))
}

/// A TIFF of [`has_a_page_per_channel`]; wsi-rs shows its first channel only.
pub fn is_channel_pages(path: &Path) -> bool {
    let Ok(t) = Tiff::open(path) else {
        return false;
    };
    let first = t.first_ifd();
    matches!(t.ndpi(first), Ok(None))
        && !matches!(t.description(first), Ok(Some(d)) if d.contains("<OME") || is_qpi(&d))
        && t.ifd_offsets()
            .and_then(|ifds| has_a_page_per_channel(&t, &ifds))
            .unwrap_or(false)
}

/// A TIFF that is one 8-bit image with no smaller copies, as image editors
/// and some scanners' exports write it. wsi-rs shows it with no levels to
/// zoom out to, and refuses LZW strips that hold a few bytes too many, which
/// other readers take.
pub fn is_one_image(path: &Path) -> bool {
    let Ok(t) = Tiff::open(path) else {
        return false;
    };
    t.ifd_offsets().is_ok_and(|ifds| {
        let [only] = ifds[..] else { return false };
        t.image(only).is_ok_and(|img| {
            img.sample == SampleKind::U8
                && img.sub_ifds.is_empty()
                && [1, 5, 7, 8, 32773, 32946].contains(&img.compression)
        })
    })
}

/// The scanner software of PerkinElmer and Akoya describes each image of its
/// QPTIFF files with XML of this name.
fn is_qpi(description: &str) -> bool {
    description.contains("<PerkinElmer-QPI-ImageDescription")
}

/// A fluorescence QPTIFF: a file of [`is_qpi`] with an image for each
/// channel. wsi-rs shows its first channel only (#878); the brightfield
/// ones, in colour, it reads well.
pub fn is_fluorescence_qptiff(path: &Path) -> bool {
    let Ok(t) = Tiff::open(path) else {
        return false;
    };
    let first = t.first_ifd();
    matches!(t.description(first), Ok(Some(d)) if is_qpi(&d))
        && t.image(first).is_ok_and(|i| i.samples_per_pixel == 1)
}

impl OmeTiffSlide {
    pub fn open(path: &Path) -> Result<Self> {
        Self::from_tiff(Tiff::open(path)?)
    }

    /// Open from any byte source, such as a slide streamed from S3. Plain
    /// pyramidal TIFF without OME-XML (CAMELYON, ASAP and libvips output,
    /// Aperio SVS) is read too: see [`Self::from_tiff`].
    pub fn open_source(src: Arc<dyn ByteSource>) -> Result<Self> {
        Self::from_tiff(Tiff::from_source(src)?)
    }

    /// Read an open TIFF. With OME-XML, as the module docs say; without,
    /// as a plain pyramid: the first IFD is the full-resolution image, and
    /// the tiled IFDs after it that are smaller by a power of two are its
    /// levels (padding to whole tiles allowed). Untiled IFDs are offered
    /// as associated images (`thumbnail`, or `label` and `macro` when
    /// their description says so).
    pub fn from_tiff(tiff: Tiff) -> Result<Self> {
        let ifds = tiff.ifd_offsets()?;
        let first = *ifds.first().ok_or_else(|| bad("no IFDs"))?;
        let file_name = tiff.source().name().to_owned();
        let ndpi = tiff.ndpi(first)?.is_some();
        let xml = tiff.description(first)?.unwrap_or_default();
        let mut chain_levels = None;
        let mut qptiff = false;
        let (ome, associated_idx, chain) = if xml.contains("<OME") {
            let (ome, assoc) = parse_ome(&xml, &file_name)?;
            (ome, assoc, None)
        } else if is_qpi(&xml) && tiff.image(first)?.samples_per_pixel == 1 {
            let q = parse_qptiff(&tiff, &ifds, &file_name)?;
            chain_levels = Some(q.levels);
            qptiff = true;
            (q.image, q.associated, Some(q.chain))
        } else if !ndpi && has_a_page_per_channel(&tiff, &ifds)? {
            (channel_pages(&tiff, &ifds, &file_name)?, Vec::new(), None)
        } else {
            let (ome, assoc, chain) = plain_pyramid(&tiff, &ifds, &file_name)?;
            chain_levels = chain
                .as_ref()
                .map(|c| vec![c.iter().map(|l| l.0).collect()]);
            (ome, assoc, chain)
        };

        let ifd_at = |i: usize| -> Result<u64> {
            ifds.get(i).copied().ok_or_else(|| {
                bad(format!(
                    "OME-XML points at IFD {i}, file has {}",
                    ifds.len()
                ))
            })
        };

        // Each channel's file and IFD offset.
        let mut files = Vec::new();
        let mut at = Vec::with_capacity(ome.ifd_index.len());
        for (c, &i) in ome.ifd_index.iter().enumerate() {
            let Some(other) = ome.elsewhere.get(c).and_then(Option::as_ref) else {
                at.push((0, ifd_at(i)?));
                continue;
            };
            let k = match files.iter().position(|(f, _, _)| f == other) {
                Some(k) => k,
                None => {
                    let (t, offsets) = open_other(&tiff, other, &ome.channels[c].name)?;
                    files.push((other.clone(), t, offsets));
                    files.len() - 1
                }
            };
            let offsets: &Vec<u64> = &files[k].2;
            let off = offsets
                .get(i)
                .ok_or_else(|| bad(format!("{} has no IFD {i}", other.name)))?;
            at.push((k + 1, *off));
        }
        let files: Vec<Tiff> = std::iter::once(tiff)
            .chain(files.into_iter().map(|f| f.1))
            .collect();
        let tiff = &files[0];

        let base0 = Arc::new(level_image(&files[at[0].0], ndpi, at[0].1)?);
        let kind = base0.sample;
        let spp = base0.samples_per_pixel;
        if spp != ome.samples_per_channel && ome.samples_per_channel != 1 {
            return Err(bad(format!(
                "OME-XML says {} samples per pixel, the TIFF has {spp}",
                ome.samples_per_channel
            )));
        }
        let rgb = spp == 3 && kind == SampleKind::U8 && ome.channels.len() == 1;

        let rgb_planes = spp == 1
            && kind == SampleKind::U8
            && ome.channels.len() == RGB_PLANES.len()
            && (ome.channels.iter().zip(RGB_PLANES))
                .all(|(c, (name, color))| c.name == name && c.color.is_none_or(|x| x == color));

        // Output channels: one per OME channel, or one per sample when a
        // channel stores several samples and is not plain 8-bit RGB.
        let mut planes = Vec::new();
        let mut channel_infos = Vec::new();
        for (c, info) in ome.channels.iter().enumerate() {
            let (file, ifd) = at[c];
            if rgb || spp == 1 {
                planes.push(PlaneRef {
                    file,
                    ifd,
                    sample: 0,
                });
                channel_infos.push(info.clone());
            } else {
                for s in 0..spp {
                    planes.push(PlaneRef {
                        file,
                        ifd,
                        sample: s,
                    });
                    let (name, color) = match RGB_PLANES.get(usize::from(s)) {
                        Some((name, color)) if spp == 3 => ((*name).to_string(), *color),
                        _ => (format!("{} {}", info.name, s + 1), [255, 255, 255]),
                    };
                    let name = if ome.channels.len() > 1 {
                        format!("{} {name}", info.name)
                    } else {
                        name
                    };
                    channel_infos.push(ChannelInfo {
                        name,
                        color: Some(color),
                        ..Default::default()
                    });
                }
            }
        }

        // Stored levels: the plane itself, then its SubIFDs, as long as each
        // is smaller than the one before.
        let mut levels = vec![LevelInfo {
            width: base0.width,
            height: base0.height,
            downsample: 1.0,
        }];
        let mut level_images = vec![base0.clone()];
        if let Some(chain) = &chain {
            for &(off, ds) in chain {
                let img = level_image(tiff, ndpi, off)?;
                levels.push(LevelInfo {
                    width: (base0.width as f64 / ds).ceil() as u64,
                    height: (base0.height as f64 / ds).ceil() as u64,
                    downsample: ds,
                });
                level_images.push(Arc::new(img));
            }
        }
        for &off in base0.sub_ifds.iter().filter(|_| chain.is_none()) {
            let Ok(img) = files[at[0].0].image(off) else {
                break;
            };
            let prev = &levels[levels.len() - 1];
            if img.width >= prev.width || img.height >= prev.height || img.sample != kind {
                break;
            }
            levels.push(LevelInfo {
                width: img.width,
                height: img.height,
                downsample: base0.width as f64 / img.width as f64,
            });
            level_images.push(Arc::new(img));
        }
        let stored_levels = levels.len();
        // Averaged levels until the whole slide fits in one tile.
        loop {
            let prev = &levels[levels.len() - 1];
            if prev.width.max(prev.height) <= u64::from(TILE_SIZE) {
                break;
            }
            let (w, h) = (prev.width.div_ceil(2), prev.height.div_ceil(2));
            levels.push(LevelInfo {
                width: w,
                height: h,
                downsample: base0.width as f64 / w as f64,
            });
        }

        let images = planes
            .iter()
            .map(|p| {
                (0..stored_levels)
                    .map(|l| {
                        let known = ((p.file, p.ifd) == at[0]).then(|| level_images[l].clone());
                        Mutex::new(known)
                    })
                    .collect()
            })
            .collect();

        let mut associated = HashMap::new();
        for (name, idx) in associated_idx {
            if let Some(&off) = ifds.get(idx) {
                associated.insert(name, off);
            }
        }
        let mut associated_names: Vec<String> = associated.keys().cloned().collect();
        associated_names.sort();

        let out_type = match kind {
            SampleKind::U8 => PixelType::U8,
            SampleKind::U16 => PixelType::U16,
            SampleKind::U32 => PixelType::U32,
            _ => PixelType::F32,
        };
        let channels = if rgb || rgb_planes {
            Channels::Rgb
        } else {
            Channels::Multi {
                pixel_type: out_type,
                channels: channel_infos,
            }
        };
        let info = SlideInfo {
            name: file_name,
            levels,
            tile_size: TILE_SIZE,
            microns_per_pixel: ome.mpp,
            vendor: Some(
                match (ndpi, &chain) {
                    (true, _) => "Hamamatsu NDPI",
                    _ if qptiff => "QPTIFF",
                    (false, Some(_)) => "TIFF",
                    (false, None) => "OME-TIFF",
                }
                .into(),
            ),
            associated: associated_names,
            channels,
        };
        let sweep_from = (stored_levels == 1 && !base0.tiled && !ndpi).then(|| {
            // The levels from `l` up together hold a third more than `l`.
            let held = |l: &LevelInfo| {
                l.width * l.height * (kind.bytes() * if rgb { 3 } else { 1 }) as u64 * 4 / 3
            };
            let l = info
                .levels
                .iter()
                .skip(2)
                .position(|l| held(l) <= SWEPT_BYTES);
            l.map_or(info.levels.len(), |l| l + 2) as u32
        });
        Ok(Self {
            sweep_from,
            swept: planes.iter().map(|_| Mutex::new(None)).collect(),
            level0_tiled: base0.tiled,
            level0_jp2k: base0.compression == 34712,
            files,
            info,
            rgb,
            rgb_planes,
            kind,
            out_type,
            planes,
            images,
            stored_levels,
            chain_levels,
            ndpi,
            associated,
            chunks: Mutex::new(LruCache::new(CHUNK_CACHE_BYTES)),
            virtual_tiles: Mutex::new(LruCache::new(VIRTUAL_CACHE_BYTES)),
            share: POOL.join(),
        })
    }

    /// Associated images (label, macro, thumbnail) by name, with the IFD
    /// offset of each one's first plane.
    pub fn associated_ifds(&self) -> &HashMap<String, u64> {
        &self.associated
    }

    /// For a plain pyramid (no OME-XML): the IFD offsets of levels 1 and
    /// up. `None` for OME-TIFF, whose levels are SubIFDs.
    pub fn chain_level_ifds(&self) -> Option<&[u64]> {
        self.chain_levels.as_ref()?.first().map(Vec::as_slice)
    }

    /// 8-bit RGB stored in tiles: a layout wsi-rs reads well, so
    /// [`crate::open`] prefers it there, except in the JPEG 2000 that OME
    /// writers use, which it opens and then can't decode.
    pub fn is_tiled_rgb(&self) -> bool {
        self.rgb && self.level0_tiled && !self.level0_jp2k
    }

    /// Whether the file already stores a zoomed-out level small enough for
    /// wsi-rs to show without synthesized overview levels (or fits in one
    /// tile). Level-less tiled RGB OME-TIFFs must stay on [`OmeTiffSlide`] so
    /// zooming out doesn't pull every level-0 tile into memory (#1134).
    pub fn has_overview_for_wsi(&self, max_side: u64) -> bool {
        if self.info.levels.len() == 1 {
            return true;
        }
        self.stored_levels > 1
            && self
                .info
                .levels
                .get(self.stored_levels - 1)
                .is_some_and(|l| l.width.max(l.height) <= max_side)
    }

    /// Whether the channels are spread over several files. The file that
    /// was opened then holds only some of the slide.
    pub fn is_file_set(&self) -> bool {
        self.files.len() > 1
    }

    /// The names of the other files of the slide's set, beside the one that
    /// was opened.
    pub fn other_files(&self) -> impl Iterator<Item = &str> {
        self.files[1..].iter().map(|t| t.source().name())
    }

    /// Number of levels stored in the file; levels past this are averaged.
    pub fn stored_levels(&self) -> usize {
        self.stored_levels
    }

    fn image(&self, channel: usize, level: usize) -> Result<Arc<Image>> {
        let slot = &self.images[channel][level];
        if let Some(img) = slot.lock().map_err(|_| bad("lock poisoned"))?.as_ref() {
            return Ok(img.clone());
        }
        let p = self.planes[channel];
        let tiff = &self.files[p.file];
        let base = level_image(tiff, self.ndpi, p.ifd)?;
        let img = if level == 0 {
            base
        } else if let Some(chain) = &self.chain_levels {
            level_image(tiff, self.ndpi, chain[channel][level - 1])?
        } else {
            let off = *base
                .sub_ifds
                .get(level - 1)
                .ok_or_else(|| bad(format!("channel {channel} has no level {level}")))?;
            tiff.image(off)?
        };
        let expect = &self.info.levels[level];
        let fits = if self.chain_levels.is_some() {
            img.width >= expect.width && img.height >= expect.height
        } else {
            (img.width, img.height) == (expect.width, expect.height)
        };
        if !fits || img.sample != self.kind {
            return Err(bad(format!(
                "channel {channel} level {level} is {}x{}, channel 0 is {}x{}",
                img.width, img.height, expect.width, expect.height
            )));
        }
        let img = Arc::new(img);
        *slot.lock().map_err(|_| bad("lock poisoned"))? = Some(img.clone());
        Ok(img)
    }

    /// Samples per pixel in the buffers [`Self::plane_tile`] returns.
    fn samples(&self) -> usize {
        if self.rgb { 3 } else { 1 }
    }

    /// Read a region of an image stored in `file`: `ns` interleaved samples per pixel,
    /// from `sample` onwards, little-endian, in the file's sample kind.
    #[allow(clippy::too_many_arguments)]
    fn read_region(
        &self,
        file: usize,
        img: &Image,
        sample: u16,
        ns: usize,
        x: u64,
        y: u64,
        w: u64,
        h: u64,
    ) -> Result<Vec<u8>> {
        let tiff = &self.files[file];
        let size = img.sample.bytes();
        let px = ns * size;
        let out_row = w as usize * px;
        let mut out = vec![0u8; out_row * h as usize];
        let spp = img.chunk_samples();
        let first_sample = if img.planar_config == 2 {
            0
        } else {
            usize::from(sample)
        };
        let chunk_row = img.chunk_row_bytes();

        let (cx0, cx1) = (x / img.chunk_width, (x + w - 1) / img.chunk_width);
        let (cy0, cy1) = (y / img.chunk_height, (y + h - 1) / img.chunk_height);
        if img.jpeg_header.is_some() {
            // NDPI: a tile is many thin chunks, near each other in the file.
            let held = self.chunks.lock().map_err(|_| bad("lock poisoned"))?;
            let ranges: Vec<(u64, u64)> = (cy0..=cy1)
                .flat_map(|cy| (cx0..=cx1).map(move |cx| (cx, cy)))
                .map(|(cx, cy)| img.chunk_index(cx, cy, sample))
                .filter(|&i| !held.contains(&(file, img.ifd_offset, i)))
                .map(|i| (img.offsets[i], img.byte_counts[i]))
                .collect();
            drop(held);
            tiff.source().fetch_ahead(&ranges);
        }
        for cy in cy0..=cy1 {
            let rows = img.rows_in_chunk(cy);
            let top = cy * img.chunk_height;
            let ry0 = y.max(top);
            let ry1 = (y + h).min(top + rows).min(img.height);
            if ry0 >= ry1 {
                continue;
            }
            for cx in cx0..=cx1 {
                let left = cx * img.chunk_width;
                let rx0 = x.max(left);
                let rx1 = (x + w).min(left + img.chunk_width).min(img.width);
                if rx0 >= rx1 {
                    continue;
                }
                let idx = img.chunk_index(cx, cy, sample);
                let src_x = (rx0 - left) as usize;
                let n = (rx1 - rx0) as usize;
                let copy_rows = |data: &[u8], data_row0: u64, out: &mut [u8]| {
                    for ry in ry0..ry1 {
                        let s_row = &data[(ry - data_row0) as usize * chunk_row..][..chunk_row];
                        let d_off = (ry - y) as usize * out_row + (rx0 - x) as usize * px;
                        let d = &mut out[d_off..d_off + n * px];
                        if spp == ns && first_sample == 0 {
                            d.copy_from_slice(&s_row[src_x * px..(src_x + n) * px]);
                        } else {
                            for i in 0..n {
                                let s = ((src_x + i) * spp + first_sample) * size;
                                d[i * px..(i + 1) * px].copy_from_slice(&s_row[s..s + px]);
                            }
                        }
                    }
                };
                if img.compression == 1 && img.byte_counts[idx] > 0 && img.predictor == 1 {
                    // Uncompressed: read only the rows needed, as one read.
                    let start = img.offsets[idx] + (ry0 - top) * chunk_row as u64;
                    let len = (ry1 - ry0) as usize * chunk_row;
                    let mut data = tiff.read_at(start, len)?;
                    if !tiff.little_endian() && size > 1 {
                        for s in data.chunks_exact_mut(size) {
                            s.reverse();
                        }
                    }
                    copy_rows(&data, ry0, &mut out);
                } else {
                    let key = (file, img.ifd_offset, idx);
                    let cached = self
                        .chunks
                        .lock()
                        .map_err(|_| bad("lock poisoned"))?
                        .get(&key)
                        .cloned();
                    let data = match cached {
                        Some(d) => d,
                        None => {
                            let d = Bytes(Arc::new(tiff.read_chunk(img, cx, cy, sample)?));
                            let mut held = self.chunks.lock().map_err(|_| bad("lock poisoned"))?;
                            // At least the one just read: some files are
                            // a single strip, needed again for every tile.
                            let budget = self.share.bytes().min(CHUNK_CACHE_BYTES);
                            held.set_budget(budget.max(d.0.len()));
                            held.insert(key, d.clone());
                            drop(held);
                            d
                        }
                    };
                    copy_rows(&data.0, top, &mut out);
                }
            }
        }
        Ok(out)
    }

    /// A region of a level the file holds: `(x, y)`, `(width, height)`.
    fn stored_region(
        &self,
        channel: usize,
        level: usize,
        (x, y): (u64, u64),
        (w, h): (u64, u64),
    ) -> Result<Vec<u8>> {
        let img = self.image(channel, level)?;
        let p = self.planes[channel];
        if self.rgb && img.planar_config == 2 {
            // RGB stored as three separate sample planes: interleave.
            let parts = (0..3)
                .map(|s| self.read_region(p.file, &img, s, 1, x, y, w, h))
                .collect::<Result<Vec<_>>>()?;
            let mut out = Vec::with_capacity(parts[0].len() * 3);
            for i in 0..parts[0].len() {
                out.extend([parts[0][i], parts[1][i], parts[2][i]]);
            }
            return Ok(out);
        }
        self.read_region(p.file, &img, p.sample, self.samples(), x, y, w, h)
    }

    /// The averaged tiles of `channel`, made the first time they are wanted.
    fn swept(&self, channel: usize) -> Result<Swept> {
        let mut held = self.swept[channel]
            .lock()
            .map_err(|_| bad("lock poisoned"))?;
        if let Some(s) = &*held {
            return Ok(s.clone());
        }
        let top = self.info.levels.len() as u32 - 1;
        let from = self.sweep_from.unwrap_or(top).min(top);
        let rows = |level| self.info.tile_grid(level).map_or(0, |(_, rows)| rows);
        // The first level's rows don't need each other, so a few threads
        // share them. Each holds two rows of full-size tiles.
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(4));
        let next = AtomicU64::new(0);
        let work = || -> Result<Vec<_>> {
            let mut done = Vec::new();
            loop {
                let row = next.fetch_add(1, Ordering::Relaxed);
                if row >= rows(from) {
                    return Ok(done);
                }
                done.push((row, self.averaged_row(channel, from, row)?));
            }
        };
        let mut made: HashMap<u64, Vec<u8>> = std::thread::scope(|s| {
            let all: Vec<_> = (0..threads).map(|_| s.spawn(work)).collect();
            all.into_iter()
                .map(|t| t.join().map_err(|_| bad("averaging stopped"))?)
                .collect::<Result<Vec<_>>>()
        })?
        .into_iter()
        .flatten()
        .collect();
        let mut out = HashMap::new();
        for level in from..=top {
            for (&row, image) in &made {
                self.cut(level, row, image, &mut out);
            }
            if level < top {
                made = (0..rows(level + 1))
                    .map(|row| {
                        let mut src = made.remove(&(2 * row)).unwrap_or_default();
                        src.extend(made.remove(&(2 * row + 1)).unwrap_or_default());
                        (row, self.halve(level + 1, row, &src))
                    })
                    .collect();
            }
        }
        let made = Arc::new(out);
        *held = Some(made.clone());
        Ok(made)
    }

    /// One row of tiles of `level`, as one image as wide as the level.
    ///
    /// A strip runs the whole width of the image, so making averaged tiles
    /// one by one decodes each strip again for every tile across. This goes
    /// down the image once.
    fn averaged_row(&self, channel: usize, level: u32, row: u64) -> Result<Vec<u8>> {
        let ts = u64::from(TILE_SIZE);
        if level == 0 {
            let l = &self.info.levels[0];
            let h = (l.height - row * ts).min(ts);
            return self.stored_region(channel, 0, (0, row * ts), (l.width, h));
        }
        let mut src = self.averaged_row(channel, level - 1, 2 * row)?;
        if (2 * row + 1) * ts < self.info.levels[level as usize - 1].height {
            src.extend(self.averaged_row(channel, level - 1, 2 * row + 1)?);
        }
        Ok(self.halve(level, row, &src))
    }

    /// Row `row` of `level`, from the two rows of the level below it.
    fn halve(&self, level: u32, row: u64, src: &[u8]) -> Vec<u8> {
        let ts = u64::from(TILE_SIZE);
        let here = &self.info.levels[level as usize];
        let below = self.info.levels[level as usize - 1].width as usize;
        let ns = self.samples();
        downsample2(
            src,
            below,
            src.len() / (below * ns * self.kind.bytes()),
            here.width as usize,
            (here.height - row * ts).min(ts) as usize,
            ns,
            self.kind,
        )
    }

    /// Cuts a row made by [`Self::averaged_row`] into tiles.
    fn cut(&self, level: u32, row: u64, image: &[u8], out: &mut HashMap<TileKey, Arc<Vec<u8>>>) {
        let ts = u64::from(TILE_SIZE);
        let width = self.info.levels[level as usize].width;
        let px = self.samples() * self.kind.bytes();
        for (col, x) in (0..width).step_by(ts as usize).enumerate() {
            let n = (width - x).min(ts) as usize * px;
            let tile = image
                .chunks_exact(width as usize * px)
                .flat_map(|r| &r[x as usize * px..][..n])
                .copied()
                .collect();
            out.insert(TileKey::new(level, col as u64, row), Arc::new(tile));
        }
    }

    /// One channel of one display tile, in the file's sample kind.
    fn plane_tile(&self, key: TileKey, channel: usize) -> Result<Arc<Vec<u8>>> {
        let (x, y, w, h) = self
            .info
            .tile_bounds(key)
            .ok_or(PatinaError::TileOutOfRange {
                level: key.level,
                col: key.col,
                row: key.row,
            })?;
        let level = key.level as usize;
        if level < self.stored_levels {
            return Ok(Arc::new(self.stored_region(
                channel,
                level,
                (x, y),
                (u64::from(w), u64::from(h)),
            )?));
        }
        if self.sweep_from.is_some_and(|from| key.level >= from) {
            let swept = self.swept(channel)?;
            return swept
                .get(&key)
                .cloned()
                .ok_or_else(|| bad("an averaged tile was not made"));
        }
        let ck = (key, channel);
        if let Some(d) = self
            .virtual_tiles
            .lock()
            .map_err(|_| bad("lock poisoned"))?
            .get(&ck)
        {
            return Ok(d.0.clone());
        }
        let base_level = self.stored_levels - 1;
        let steps = level - base_level;
        let out = if (3..30).contains(&steps)
            && let Some(sampled) =
                self.sampled_virtual_tile(channel, base_level, (x, y, w, h), 1u64 << steps)?
        {
            Arc::new(sampled)
        } else {
            // Average the 2x2 block of tiles below.
            let below = &self.info.levels[level - 1];
            let size = self.kind.bytes();
            let ns = self.samples();
            let px = ns * size;
            let ts = u64::from(TILE_SIZE);
            let (bw, bh) = (
                (2 * u64::from(w)).min(below.width - 2 * x),
                (2 * u64::from(h)).min(below.height - 2 * y),
            );
            let mut src = vec![0u8; bw as usize * bh as usize * px];
            for dr in 0..2 {
                for dc in 0..2 {
                    let child = TileKey::new(key.level - 1, 2 * key.col + dc, 2 * key.row + dr);
                    let Some((_, _, cw, chh)) = self.info.tile_bounds(child) else {
                        continue;
                    };
                    let data = self.plane_tile(child, channel)?;
                    let (ox, oy) = ((dc * ts) as usize, (dr * ts) as usize);
                    for r in 0..chh as usize {
                        let d = ((oy + r) * bw as usize + ox) * px;
                        src[d..d + cw as usize * px].copy_from_slice(
                            &data[r * cw as usize * px..(r + 1) * cw as usize * px],
                        );
                    }
                }
            }
            Arc::new(downsample2(
                &src,
                bw as usize,
                bh as usize,
                w as usize,
                h as usize,
                ns,
                self.kind,
            ))
        };
        let mut held = self
            .virtual_tiles
            .lock()
            .map_err(|_| bad("lock poisoned"))?;
        held.set_budget(self.share.bytes().min(VIRTUAL_CACHE_BYTES));
        held.insert(ck, Bytes(out.clone()));
        drop(held);
        Ok(out)
    }

    /// Fast zoomed-out tile for large uncompressed tiled levels (`scale >= 8`):
    /// averages a stratified grid of pixels across each `scale x scale` source
    /// cell directly from the uncompressed tile offsets, avoiding reading
    /// gigabytes of level-0 tiles to draw one overview (#1134, #1162).
    ///
    /// Stored planes smaller than [`SAMPLED_LEVEL_MIN_BYTES`] return `Ok(None)`
    /// so they stay on the exact 2×2 box average.
    fn sampled_virtual_tile(
        &self,
        channel: usize,
        base_level: usize,
        bounds: (u64, u64, u32, u32),
        scale: u64,
    ) -> Result<Option<Vec<u8>>> {
        let img = self.image(channel, base_level)?;
        if !(img.tiled && img.compression == 1 && img.predictor == 1) {
            return Ok(None);
        }
        let plane_bytes = img
            .width
            .saturating_mul(img.height)
            .saturating_mul((self.samples() * img.sample.bytes()) as u64);
        if plane_bytes < SAMPLED_LEVEL_MIN_BYTES {
            return Ok(None);
        }
        let p = self.planes[channel];
        if self.rgb && img.planar_config == 2 {
            let parts = (0..3)
                .map(|s| self.sampled_plane(p.file, &img, (s, 1), bounds, scale))
                .collect::<Result<Vec<_>>>()?;
            let mut out = Vec::with_capacity(parts[0].len() * 3);
            for i in 0..parts[0].len() {
                out.extend([parts[0][i], parts[1][i], parts[2][i]]);
            }
            return Ok(Some(out));
        }
        Ok(Some(self.sampled_plane(
            p.file,
            &img,
            (p.sample, self.samples()),
            bounds,
            scale,
        )?))
    }

    /// Sample one uncompressed tiled plane at `scale` into `(x, y, w, h)` by
    /// averaging [`SAMPLE_ROWS_PER_CELL`] stratified rows × up to
    /// [`SAMPLE_MAX_COLS_PER_CELL`] stratified columns spread across each
    /// `scale x scale` source cell.
    fn sampled_plane(
        &self,
        file: usize,
        img: &Image,
        (sample, ns): (u16, usize),
        (x, y, w, h): (u64, u64, u32, u32),
        scale: u64,
    ) -> Result<Vec<u8>> {
        let tiff = &self.files[file];
        let size = img.sample.bytes();
        let px = ns * size;
        let out_row = w as usize * px;
        let spp = img.chunk_samples();
        let first_sample = if img.planar_config == 2 {
            0
        } else {
            usize::from(sample)
        };
        let chunk_row = img.chunk_row_bytes();
        let cols_per_cell = SAMPLE_MAX_COLS_PER_CELL.min(scale as usize).max(1);

        // Stratified sample coordinates along one axis, grouped by chunk index.
        // Coordinates increase monotonically, so each chunk forms one group.
        let axis_groups = |start: u64, count: u32, limit: u64, chunk: u64, per_cell: usize| {
            let mut groups: Vec<(u64, Vec<(usize, usize)>)> = Vec::new();
            for o in 0..count as usize {
                let b0 = (start + o as u64).saturating_mul(scale).min(limit - 1);
                let b1 = (b0.saturating_add(scale)).min(limit);
                let span = (b1 - b0).max(1);
                let n = per_cell.min(span as usize);
                for k in 0..n {
                    let p = (b0 + ((2 * k as u64 + 1) * span) / (2 * n as u64)).min(b1 - 1);
                    let c = p / chunk;
                    let local = (p - c * chunk) as usize;
                    if let Some(last) = groups.last_mut().filter(|g| g.0 == c) {
                        last.1.push((o, local));
                    } else {
                        groups.push((c, vec![(o, local)]));
                    }
                }
            }
            groups
        };

        let col_groups = axis_groups(x, w, img.width, img.chunk_width, cols_per_cell);
        let row_groups = axis_groups(y, h, img.height, img.chunk_height, SAMPLE_ROWS_PER_CELL);

        type Band = (usize, Vec<f64>, Vec<u32>);
        let w_usize = w as usize;
        let process_chunk_row = |cy: u64, row_samples: &[(usize, usize)]| -> Result<Band> {
            let oy_min = row_samples[0].0;
            let oy_max = row_samples[row_samples.len() - 1].0;
            let oy_len = oy_max - oy_min + 1;
            let mut sum = vec![0.0f64; oy_len * w_usize * ns];
            let mut wt = vec![0u32; oy_len * w_usize];
            let min_ly = row_samples[0].1;
            let max_ly = row_samples[row_samples.len() - 1].1;
            let n_rows = row_samples.len();
            let span_bytes = (max_ly - min_ly + 1) * chunk_row;
            // On 4–16 KiB disk pages, row reads closer than ~16 KiB apart
            // fault the same pages anyway; read the contiguous span once.
            let read_whole_span = n_rows > 1 && span_bytes <= n_rows * 16_384;

            let accumulate_row = |row_bytes: &[u8],
                                  buf_x0: usize,
                                  oy: usize,
                                  col_samples: &[(usize, usize)],
                                  sum: &mut [f64],
                                  wt: &mut [u32]| {
                let row_slot = (oy - oy_min) * w_usize;
                if img.sample == SampleKind::U8 {
                    for &(ox, lx) in col_samples {
                        let src = (lx - buf_x0) * spp + first_sample;
                        let dst = (row_slot + ox) * ns;
                        for s in 0..ns {
                            sum[dst + s] += f64::from(row_bytes[src + s]);
                        }
                        wt[row_slot + ox] += 1;
                    }
                } else {
                    for &(ox, lx) in col_samples {
                        let src = (lx - buf_x0) * spp + first_sample;
                        let dst = (row_slot + ox) * ns;
                        for s in 0..ns {
                            sum[dst + s] += get(row_bytes, src + s, img.sample);
                        }
                        wt[row_slot + ox] += 1;
                    }
                }
            };

            for (cx, col_samples) in &col_groups {
                let idx = img.chunk_index(*cx, cy, sample);
                let byte_count = img.byte_counts[idx];
                if byte_count == 0 {
                    continue;
                }
                let base_off = img.offsets[idx];
                let min_lx = col_samples[0].1;
                let max_lx = col_samples[col_samples.len() - 1].1;
                let span_x_start = min_lx * spp * size;
                let span_x_len = (max_lx - min_lx + 1) * spp * size;

                if read_whole_span {
                    let rel = (min_ly * chunk_row) as u64;
                    if rel + span_bytes as u64 > byte_count {
                        continue;
                    }
                    let mut data = tiff.read_at(base_off + rel, span_bytes)?;
                    if !tiff.little_endian() && size > 1 {
                        for chunk in data.chunks_exact_mut(size) {
                            chunk.reverse();
                        }
                    }
                    for &(oy, ly) in row_samples {
                        let r = (ly - min_ly) * chunk_row;
                        accumulate_row(
                            &data[r..r + chunk_row],
                            0,
                            oy,
                            col_samples,
                            &mut sum,
                            &mut wt,
                        );
                    }
                } else {
                    for &(oy, ly) in row_samples {
                        let rel = (ly * chunk_row + span_x_start) as u64;
                        if rel + span_x_len as u64 > byte_count {
                            continue;
                        }
                        let mut data = tiff.read_at(base_off + rel, span_x_len)?;
                        if !tiff.little_endian() && size > 1 {
                            for chunk in data.chunks_exact_mut(size) {
                                chunk.reverse();
                            }
                        }
                        accumulate_row(&data, min_lx, oy, col_samples, &mut sum, &mut wt);
                    }
                }
            }
            Ok((oy_min, sum, wt))
        };

        let mut total_sum = vec![0.0f64; h as usize * w_usize * ns];
        let mut total_wt = vec![0u32; h as usize * w_usize];
        let chunks_touched = row_groups.len() * col_groups.len();
        let bands: Vec<Band> = if chunks_touched >= 64 && row_groups.len() >= 2 {
            let threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(8));
            let next = AtomicU64::new(0);
            std::thread::scope(|s| {
                let handles: Vec<_> = (0..threads)
                    .map(|_| {
                        s.spawn(|| -> Result<Vec<Band>> {
                            let mut local = Vec::new();
                            loop {
                                let i = next.fetch_add(1, Ordering::Relaxed) as usize;
                                let Some((cy, row_samples)) = row_groups.get(i) else {
                                    return Ok(local);
                                };
                                local.push(process_chunk_row(*cy, row_samples)?);
                            }
                        })
                    })
                    .collect();
                let mut all = Vec::with_capacity(row_groups.len());
                for t in handles {
                    all.extend(t.join().map_err(|_| bad("sampling stopped"))??);
                }
                Ok::<_, PatinaError>(all)
            })?
        } else {
            row_groups
                .iter()
                .map(|(cy, row_samples)| process_chunk_row(*cy, row_samples))
                .collect::<Result<Vec<_>>>()?
        };

        for (oy_min, sum, wt) in bands {
            let base = oy_min * w_usize;
            for (k, &w_val) in wt.iter().enumerate() {
                if w_val == 0 {
                    continue;
                }
                total_wt[base + k] += w_val;
                let dst = (base + k) * ns;
                let src = k * ns;
                for s in 0..ns {
                    total_sum[dst + s] += sum[src + s];
                }
            }
        }

        let mut out = vec![0u8; h as usize * out_row];
        for oy in 0..h as usize {
            let dst_row = oy * out_row;
            let row_slot = oy * w_usize;
            for ox in 0..w_usize {
                let w_val = total_wt[row_slot + ox];
                if w_val == 0 {
                    continue;
                }
                let inv = 1.0 / f64::from(w_val);
                let src = (row_slot + ox) * ns;
                for s in 0..ns {
                    put(
                        &mut out[dst_row..],
                        ox * ns + s,
                        img.sample,
                        total_sum[src + s] * inv,
                    );
                }
            }
        }
        Ok(out)
    }

    /// Read a tile with only `channels`, synchronously.
    pub fn read_channels(&self, key: TileKey, channels: &[u32]) -> Result<Tile> {
        self.info.check_key(key)?;
        let (_, _, w, h) = self
            .info
            .tile_bounds(key)
            .ok_or(PatinaError::TileOutOfRange {
                level: key.level,
                col: key.col,
                row: key.row,
            })?;
        if self.rgb {
            let rgb = self.plane_tile(key, 0)?;
            let mut out = Vec::with_capacity(rgb.len() / 3 * 4);
            for p in rgb.as_chunks::<3>().0 {
                out.extend_from_slice(p);
                out.push(255);
            }
            return Ok(Tile::rgba(w, h, out));
        }
        if self.rgb_planes {
            let mut out = vec![255; w as usize * h as usize * 4];
            for c in 0..3 {
                let plane = self.plane_tile(key, c)?;
                for (to, &from) in out[c..].iter_mut().step_by(4).zip(plane.iter()) {
                    *to = from;
                }
            }
            return Ok(Tile::rgba(w, h, out));
        }
        let mut planes = Vec::with_capacity(channels.len());
        for &c in channels {
            if c as usize >= self.planes.len() {
                return Err(PatinaError::NotFound(format!("channel {c}")));
            }
            let raw = self.plane_tile(key, c as usize)?;
            planes.push(convert(&raw, self.kind, self.out_type));
        }
        Ok(Tile {
            width: w,
            height: h,
            data: TileData::Channels {
                pixel_type: self.out_type,
                channels: channels.to_vec(),
                planes,
            },
        })
    }

    /// Read a whole tile, every channel, synchronously.
    pub fn read_tile(&self, key: TileKey) -> Result<Tile> {
        let all: Vec<u32> = (0..self.planes.len() as u32).collect();
        self.read_channels(key, &all)
    }

    fn read_associated(&self, name: &str) -> Result<Tile> {
        let off = *self
            .associated
            .get(name)
            .ok_or_else(|| PatinaError::NotFound(format!("associated image {name}")))?;
        let tiff = &self.files[0];
        let img = tiff.image(off)?;
        if img.sample != SampleKind::U8 || img.width * img.height > 8192 * 8192 {
            return Err(PatinaError::Unsupported(format!(
                "associated image {name} is not a small 8-bit image"
            )));
        }
        let spp = img.chunk_samples();
        let mut out = Vec::with_capacity((img.width * img.height * 4) as usize);
        let full = |s: u16| -> Result<Vec<u8>> {
            // read_region reads `samples()` samples; for associated images do
            // it one sample at a time through a single-sample view.
            let mut one = Vec::with_capacity((img.width * img.height) as usize);
            for cy in 0..img.chunks_down() {
                let rows = img
                    .rows_in_chunk(cy)
                    .min(img.height - cy * img.chunk_height);
                let mut band = vec![0u8; rows as usize * img.width as usize];
                for cx in 0..img.chunks_across() {
                    let data = tiff.read_chunk(&img, cx, cy, s)?;
                    let left = cx * img.chunk_width;
                    let n = img.chunk_width.min(img.width - left) as usize;
                    for r in 0..rows as usize {
                        let row = &data[r * img.chunk_row_bytes()..];
                        for i in 0..n {
                            let si = if img.planar_config == 2 {
                                i
                            } else {
                                i * spp + s as usize
                            };
                            band[r * img.width as usize + left as usize + i] = row[si];
                        }
                    }
                }
                one.extend_from_slice(&band);
            }
            Ok(one)
        };
        if img.samples_per_pixel >= 3 {
            let (r, g, b) = (full(0)?, full(1)?, full(2)?);
            for i in 0..r.len() {
                out.extend_from_slice(&[r[i], g[i], b[i], 255]);
            }
        } else {
            for v in full(0)? {
                out.extend_from_slice(&[v, v, v, 255]);
            }
        }
        Ok(Tile::rgba(img.width as u32, img.height as u32, out))
    }
}

#[async_trait]
impl TileSource for OmeTiffSlide {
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

/// Average 2x2 blocks of `src` (`sw` x `sh` pixels of `ns` samples) into a
/// `dw` x `dh` image. Edge pixels average only the samples that exist.
fn downsample2(
    src: &[u8],
    sw: usize,
    sh: usize,
    dw: usize,
    dh: usize,
    ns: usize,
    kind: SampleKind,
) -> Vec<u8> {
    let size = kind.bytes();
    let mut out = vec![0u8; dw * dh * ns * size];
    for y in 0..dh {
        for x in 0..dw {
            for s in 0..ns {
                let mut sum = 0f64;
                let mut n = 0u32;
                for (dy, dx) in [(0, 0), (0, 1), (1, 0), (1, 1)] {
                    let (sx, sy) = (2 * x + dx, 2 * y + dy);
                    if sx < sw && sy < sh {
                        sum += get(src, (sy * sw + sx) * ns + s, kind);
                        n += 1;
                    }
                }
                let v = if n == 0 { 0.0 } else { sum / f64::from(n) };
                put(&mut out, (y * dw + x) * ns + s, kind, v);
            }
        }
    }
    out
}

fn get(buf: &[u8], i: usize, kind: SampleKind) -> f64 {
    let b = &buf[i * kind.bytes()..];
    match kind {
        SampleKind::U8 => f64::from(b[0]),
        SampleKind::I8 => f64::from(b[0] as i8),
        SampleKind::U16 => f64::from(u16::from_le_bytes([b[0], b[1]])),
        SampleKind::I16 => f64::from(i16::from_le_bytes([b[0], b[1]])),
        SampleKind::U32 => f64::from(u32::from_le_bytes([b[0], b[1], b[2], b[3]])),
        SampleKind::I32 => f64::from(i32::from_le_bytes([b[0], b[1], b[2], b[3]])),
        SampleKind::F32 => f64::from(f32::from_le_bytes([b[0], b[1], b[2], b[3]])),
        SampleKind::F64 => f64::from_le_bytes(b[..8].try_into().unwrap_or([0; 8])),
    }
}

fn put(buf: &mut [u8], i: usize, kind: SampleKind, v: f64) {
    let size = kind.bytes();
    let d = &mut buf[i * size..(i + 1) * size];
    let r = v.round();
    match kind {
        SampleKind::U8 => d[0] = r as u8,
        SampleKind::I8 => d[0] = (r as i8) as u8,
        SampleKind::U16 => d.copy_from_slice(&(r as u16).to_le_bytes()),
        SampleKind::I16 => d.copy_from_slice(&(r as i16).to_le_bytes()),
        SampleKind::U32 => d.copy_from_slice(&(r as u32).to_le_bytes()),
        SampleKind::I32 => d.copy_from_slice(&(r as i32).to_le_bytes()),
        SampleKind::F32 => d.copy_from_slice(&(v as f32).to_le_bytes()),
        SampleKind::F64 => d.copy_from_slice(&v.to_le_bytes()),
    }
}

/// Convert a plane from the file's sample kind to the output pixel type.
fn convert(raw: &[u8], kind: SampleKind, out: PixelType) -> Vec<u8> {
    match (kind, out) {
        (SampleKind::U8, PixelType::U8)
        | (SampleKind::U16, PixelType::U16)
        | (SampleKind::U32, PixelType::U32)
        | (SampleKind::F32, PixelType::F32) => raw.to_vec(),
        _ => {
            let n = raw.len() / kind.bytes();
            let mut v = Vec::with_capacity(n * 4);
            for i in 0..n {
                v.extend_from_slice(&(get(raw, i, kind) as f32).to_le_bytes());
            }
            v
        }
    }
}

// ------------------------------------------------------------------ OME-XML

fn attr<T: std::str::FromStr>(n: roxmltree::Node, name: &str) -> Option<T> {
    n.attribute(name).and_then(|v| v.trim().parse().ok())
}

/// Length in micrometres from an OME length and its unit (default µm).
fn microns(value: Option<f64>, unit: Option<&str>) -> Option<f64> {
    let v = value.filter(|v| v.is_finite() && *v > 0.0)?;
    let f = match unit.unwrap_or("µm") {
        "µm" | "um" | "micron" | "micrometer" | "\u{3bc}m" => 1.0,
        "nm" => 1e-3,
        "mm" => 1e3,
        "cm" => 1e4,
        "m" => 1e6,
        "Å" => 1e-4,
        _ => return None,
    };
    Some(v * f)
}

/// Wavelength in nanometres (OME's default unit).
fn nanometres(value: Option<f64>, unit: Option<&str>) -> Option<f64> {
    let v = value.filter(|v| v.is_finite() && *v > 0.0)?;
    match unit.unwrap_or("nm") {
        "nm" => Some(v),
        "µm" | "um" | "\u{3bc}m" => Some(v * 1e3),
        "Å" => Some(v / 10.0),
        _ => None,
    }
}

/// OME colours are signed 32-bit RGBA. Opaque white is the default, which
/// says nothing, so it maps to `None`.
fn ome_color(v: i64) -> Option<[u8; 3]> {
    let u = v as u32;
    let c = [(u >> 24) as u8, (u >> 16) as u8, (u >> 8) as u8];
    (c != [255, 255, 255]).then_some(c)
}

fn is_associated_name(name: &str) -> Option<&'static str> {
    let n = name.to_ascii_lowercase();
    ["label", "macro", "thumbnail", "overview"]
        .into_iter()
        .find(|k| n.contains(k))
}

/// Pick the image to show and map its channels to IFD indices. Also returns
/// associated images as (name, IFD index of their first plane).
/// The pixel size in an Aperio ImageDescription (`|MPP = 0.2520|`), which
/// SVS files carry instead of the TIFF resolution tags.
fn aperio_mpp(desc: &str) -> Option<f64> {
    if !desc.starts_with("Aperio") {
        return None;
    }
    desc.split('|')
        .filter_map(|f| f.split_once('='))
        .find(|(k, _)| k.trim() == "MPP")
        .and_then(|(_, v)| v.trim().parse::<f64>().ok())
        .filter(|m| (0.01..=100.0).contains(m))
}

/// Microns per pixel from a Philips TIFF's XML description (CAMELYON16's
/// Radboud slides): the first `DICOM_PIXEL_SPACING`, in millimetres, as
/// OpenSlide reads it. These files carry no TIFF resolution tags, so a
/// streamed slide otherwise had no pixel size (N34).
fn philips_mpp(desc: &str) -> Option<f64> {
    if !desc.contains("DPUfsImport") {
        return None;
    }
    let at = desc.find("Name=\"DICOM_PIXEL_SPACING\"")?;
    let rest = &desc[at..];
    let value = &rest[rest.find('>')? + 1..rest.find("</Attribute>")?];
    value
        .replace("&quot;", "\"")
        .split('"')
        .filter_map(|t| t.trim().parse::<f64>().ok())
        .next()
        .map(|mm| mm * 1000.0)
        .filter(|m| (0.01..=100.0).contains(m))
}

/// Whether two ids are the same, or were made by one computer within minutes
/// of each other: Xenium software 2.0 gives each file its own ids for the
/// whole set, microseconds apart. Only the first group of an id made from the
/// time (version 1) differs then.
fn same_id(a: &str, b: &str) -> bool {
    let later = |id: &str| {
        let id = id.strip_prefix("urn:uuid:")?;
        let (first, rest) = id.split_once('-')?;
        let groups: Vec<&str> = rest.split('-').collect();
        (first.len() == 8 && groups.len() == 4 && groups[1].starts_with('1'))
            .then(|| rest.to_ascii_lowercase())
    };
    a == b || later(a).is_some_and(|a| Some(a) == later(b))
}

/// Open another file of the set `tiff` is in, with its main-chain IFDs. The
/// two must agree that they belong together, because what a file says is
/// beside it could be any slide in the folder.
fn open_other(tiff: &Tiff, other: &SetFile, channel: &str) -> Result<(Tiff, Vec<u64>)> {
    let here = tiff.source().name();
    let source = tiff.source().sibling(&other.name).map_err(|e| {
        bad(format!(
            "channel {channel} is in another file, {}, which must be in the same folder as {here}: {e}",
            other.name
        ))
    })?;
    let t = Tiff::from_source(source)?;
    let xml = t.description(t.first_ifd())?.unwrap_or_default();
    let doc = roxmltree::Document::parse(&xml).ok();
    let agrees = doc.is_some_and(|d| {
        d.root_element()
            .attribute("UUID")
            .is_some_and(|u| same_id(u, &other.uuid))
            && d.descendants()
                .filter(|n| n.has_tag_name("UUID") || n.has_tag_name("BinaryOnly"))
                .filter_map(|n| n.attribute("FileName").or(n.attribute("MetadataFile")))
                .any(|f| f.eq_ignore_ascii_case(here))
    });
    if !agrees {
        return Err(bad(format!(
            "channel {channel} is in another file, {}, but the file of that name does not belong with {here}",
            other.name
        )));
    }
    let offsets = t.ifd_offsets()?;
    Ok((t, offsets))
}

/// The image of a level of the slide.
fn level_image(tiff: &Tiff, ndpi: bool, off: u64) -> Result<Image> {
    if ndpi {
        tiff.ndpi_level(off)
    } else {
        tiff.image(off)
    }
}

/// A plain pyramidal TIFF as an [`OmeImage`], with the main-chain IFDs of
/// its levels (offset, downsample) and its associated images.
#[allow(clippy::type_complexity)]
struct Qptiff {
    image: OmeImage,
    associated: Vec<(String, usize)>,
    /// Channel 0's levels 1 and up, with how much smaller each is.
    chain: Vec<(u64, f64)>,
    /// Every channel's.
    levels: Vec<Vec<u64>>,
}

/// An image, its associated images, and the sizes of its levels when it has any.
type Pyramid = (OmeImage, Vec<(String, usize)>, Option<Vec<(u64, f64)>>);

/// The images of a fluorescence QPTIFF, all in the main chain: one a channel
/// at full resolution, the same channels again at each smaller size, and
/// between them a thumbnail, an overview and a label.
fn parse_qptiff(tiff: &Tiff, ifds: &[u64], file_name: &str) -> Result<Qptiff> {
    let mut channels = Vec::new();
    let mut full = Vec::new();
    let mut associated = Vec::new();
    // By size, in the file's order.
    let mut smaller: Vec<((u64, u64), Vec<u64>)> = Vec::new();
    for (i, &off) in ifds.iter().enumerate() {
        let xml = tiff.description(off)?.unwrap_or_default();
        let xml = xml.trim_start_matches('\u{feff}');
        let doc = roxmltree::Document::parse(xml)
            .map_err(|e| bad(format!("image {i} of the QPTIFF: {e}")))?;
        let says = |name: &str| {
            let mut all = doc.root_element().children();
            let text = all.find(|n| n.has_tag_name(name)).and_then(|n| n.text());
            text.map(str::trim).filter(|t| !t.is_empty())
        };
        match says("ImageType").unwrap_or_default() {
            "FullResolution" => {
                let name = says("Biomarker").or_else(|| says("Name"));
                channels.push(ChannelInfo {
                    name: name.map_or_else(|| format!("Channel {}", full.len() + 1), str::to_owned),
                    color: says("Color").and_then(|c| {
                        let v: Vec<u8> =
                            c.split(',').filter_map(|v| v.trim().parse().ok()).collect();
                        // Black, which the scanner gives autofluorescence,
                        // would show nothing.
                        <[u8; 3]>::try_from(v).ok().filter(|c| *c != [0; 3])
                    }),
                    ..Default::default()
                });
                full.push(i);
            }
            "ReducedResolution" => {
                let img = tiff.image(off)?;
                let size = (img.width, img.height);
                match smaller.iter_mut().find(|(s, _)| *s == size) {
                    Some((_, v)) => v.push(off),
                    None => smaller.push((size, vec![off])),
                }
            }
            "Thumbnail" => associated.push(("thumbnail".to_owned(), i)),
            "Overview" => associated.push(("macro".to_owned(), i)),
            "Label" => associated.push(("label".to_owned(), i)),
            _ => {}
        }
    }
    let first = *full
        .first()
        .ok_or_else(|| bad("the QPTIFF has no full-resolution image"))?;
    let base = tiff.image(ifds[first])?;
    let mut chain = Vec::new();
    let mut levels = vec![Vec::new(); full.len()];
    let mut before = 1.0;
    for ((width, _), offs) in smaller {
        let ds = 2f64.powi((base.width as f64 / width as f64).log2().round() as i32);
        // A size that some channels lack is averaged instead.
        if offs.len() != full.len() || ds <= before {
            continue;
        }
        before = ds;
        chain.push((offs[0], ds));
        for (l, off) in levels.iter_mut().zip(offs) {
            l.push(off);
        }
    }
    Ok(Qptiff {
        image: OmeImage {
            name: file_name.to_owned(),
            width: base.width,
            height: base.height,
            channels,
            samples_per_channel: 1,
            ifd_index: full,
            elsewhere: Vec::new(),
            mpp: tiff.mpp(ifds[first])?,
        },
        associated,
        chain,
        levels,
    })
}

/// The images of a TIFF of [`has_a_page_per_channel`] as channels, up to the
/// first of another size. ImageJ says how it numbered them: of a focal stack
/// with several channels the middle plane is shown, as for OME-TIFF, and the
/// time points, which are the staining rounds of cyclic imaging, are channels.
fn channel_pages(tiff: &Tiff, ifds: &[u64], file_name: &str) -> Result<OmeImage> {
    let base = tiff.image(ifds[0])?;
    let mut pages = Vec::new();
    for &off in ifds {
        match tiff.image(off) {
            Ok(i)
                if (i.width, i.height, i.samples_per_pixel, i.sample)
                    == (base.width, base.height, 1, base.sample) =>
            {
                pages.push(off);
            }
            _ => break,
        }
    }
    let about = tiff.description(ifds[0])?.unwrap_or_default();
    let count = |key: &str| -> usize {
        about
            .strip_prefix("ImageJ=")
            .and_then(|_| {
                let v = about.split_whitespace().find_map(|w| w.strip_prefix(key));
                v?.parse().ok()
            })
            .unwrap_or(1)
    };
    let (c, z, t) = (count("channels="), count("slices="), count("frames="));
    let stack = z > 1 && c * t > 1 && c.saturating_mul(z).saturating_mul(t) == pages.len();
    let shown: Vec<usize> = if stack {
        (0..t)
            .flat_map(|t| (0..c).map(move |ch| (t * z + z / 2) * c + ch))
            .collect()
    } else {
        (0..pages.len()).collect()
    };
    let rounds = t > 1 && (stack || c.saturating_mul(t) == pages.len());
    let mut channels = Vec::with_capacity(shown.len());
    for (n, &i) in shown.iter().enumerate() {
        let named = tiff
            .page_name(pages[i])?
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        let name = named.unwrap_or_else(|| {
            if rounds && c > 1 {
                format!("Round {}, channel {}", n / c + 1, n % c + 1)
            } else {
                format!("Channel {}", n + 1)
            }
        });
        channels.push(ChannelInfo {
            name,
            ..Default::default()
        });
    }
    // Bio-Formats writes a colour image as three pages with smaller copies of
    // each. In some public files a dash stands for the OME-XML that says so.
    if pages.len() == 3
        && base.sample == SampleKind::U8
        && !base.sub_ifds.is_empty()
        && !about.contains(char::is_alphanumeric)
        && channels.iter().all(|c| c.name.starts_with("Channel "))
    {
        for (channel, (name, color)) in channels.iter_mut().zip(RGB_PLANES) {
            name.clone_into(&mut channel.name);
            channel.color = Some(color);
        }
    }
    Ok(OmeImage {
        name: file_name.to_owned(),
        width: base.width,
        height: base.height,
        channels,
        samples_per_channel: 1,
        ifd_index: shown,
        elsewhere: Vec::new(),
        mpp: tiff.mpp(ifds[0]).ok().flatten(),
    })
}

fn plain_pyramid(tiff: &Tiff, ifds: &[u64], file_name: &str) -> Result<Pyramid> {
    let base = tiff.image(ifds[0])?;
    let spp = base.samples_per_pixel;
    let rgb = spp == 3 && base.sample == SampleKind::U8;
    if !(rgb || spp == 1) {
        return Err(PatinaError::Unsupported(format!(
            "TIFF without OME-XML with {spp} samples per pixel"
        )));
    }
    let mut chain = Vec::new();
    let mut associated = Vec::new();
    let mut prev_ds = 1.0;
    for (i, &off) in ifds.iter().enumerate().skip(1) {
        let Ok(img) = tiff.image(off) else { continue };
        let ndpi = tiff.ndpi(off)?;
        match ndpi {
            Some(NdpiImage::Macro) => {
                associated.push(("macro".into(), i));
                continue;
            }
            Some(NdpiImage::Other) => continue,
            Some(NdpiImage::Level) | None => {}
        }
        if !img.tiled && ndpi.is_none() {
            let desc = tiff
                .description(off)
                .ok()
                .flatten()
                .unwrap_or_default()
                .to_lowercase();
            let name = if desc.contains("label") {
                "label"
            } else if desc.contains("macro") {
                "macro"
            } else {
                "thumbnail"
            };
            if !associated.iter().any(|(n, _): &(String, usize)| n == name) {
                associated.push((name.to_string(), i));
            }
            continue;
        }
        if img.samples_per_pixel != spp || img.sample != base.sample {
            continue;
        }
        let ratio = base.width as f64 / img.width as f64;
        let ds = 2f64.powi(ratio.log2().round() as i32);
        // Rounded down (Aperio writes 34018 / 4 as 8504) or up, and padded
        // to whole tiles at most; the height must agree too.
        let (w, h) = (
            (base.width as f64 / ds).ceil() as u64,
            (base.height as f64 / ds).ceil() as u64,
        );
        let (w_min, h_min) = (
            (base.width as f64 / ds).floor() as u64,
            (base.height as f64 / ds).floor() as u64,
        );
        let fits = img.width >= w_min
            && img.height >= h_min
            && img.width < w + img.chunk_width
            && img.height < h + img.chunk_height;
        if ds <= prev_ds || !fits {
            continue;
        }
        prev_ds = ds;
        chain.push((off, ds));
    }
    let channels = vec![ChannelInfo {
        name: if rgb {
            "RGB".into()
        } else {
            "Channel 1".into()
        },
        ..Default::default()
    }];
    let ome = OmeImage {
        name: file_name.to_owned(),
        width: base.width,
        height: base.height,
        channels,
        samples_per_channel: spp,
        ifd_index: vec![0],
        elsewhere: Vec::new(),
        mpp: tiff.mpp(ifds[0]).ok().flatten().or_else(|| {
            tiff.description(ifds[0])
                .ok()
                .flatten()
                .and_then(|d| aperio_mpp(&d).or_else(|| philips_mpp(&d)))
        }),
    };
    Ok((ome, associated, Some(chain)))
}

fn parse_ome(xml: &str, file_name: &str) -> Result<(OmeImage, Vec<(String, usize)>)> {
    let doc = roxmltree::Document::parse(xml).map_err(|e| bad(format!("OME-XML: {e}")))?;
    let images: Vec<_> = doc
        .descendants()
        .filter(|n| n.has_tag_name("Image") && n.parent().is_some_and(|p| p.has_tag_name("OME")))
        .collect();
    if images.is_empty() {
        return Err(bad("OME-XML has no Image"));
    }
    // The file's own id, which it keeps when someone renames it.
    let own = doc.root_element().attribute("UUID").unwrap_or_default();
    // imctools writes the width and height of an imaging mass cytometry image
    // where the size of a pixel belongs, which is 1 µm on those instruments.
    let imctools = doc
        .root_element()
        .attribute("Creator")
        .is_some_and(|c| c.starts_with("imctools"));
    let mut parsed = Vec::new();
    // IFDs used by images before this one, for files without TiffData.
    let mut ifd_base = 0usize;
    for img in &images {
        let mut p = parse_image(*img, file_name, own, ifd_base)?;
        if let Some(i) = p.0.as_mut().filter(|_| imctools)
            && i.mpp == Some(i.width as f64)
        {
            i.mpp = Some(1.0);
        }
        if let Some(i) = p.0.as_mut()
            && i.mpp == Some(CAMERA_PIXEL)
            && i.width.max(i.height) as f64 * CAMERA_PIXEL > SLIDE_LENGTH
        {
            i.mpp = None;
        }
        ifd_base += p.1;
        parsed.push(p.0);
    }
    let mut main: Option<usize> = None;
    let mut associated = Vec::new();
    for (i, p) in parsed.iter().enumerate() {
        let Some(p) = p else { continue };
        if let Some(kind) = is_associated_name(&p.name).filter(|_| parsed.len() > 1) {
            if !associated.iter().any(|(n, _): &(String, usize)| n == kind) {
                associated.push((kind.to_string(), p.ifd_index[0]));
            }
            continue;
        }
        let area = |q: &OmeImage| q.width * q.height;
        if main.is_none_or(|m| area(p) > area(parsed[m].as_ref().expect("main is parsed"))) {
            main = Some(i);
        }
    }
    let main = main.ok_or_else(|| bad("no image in this file has its planes in this file"))?;
    let img = parsed.swap_remove(main).expect("main is parsed");
    Ok((img, associated))
}

/// Parse one `Image`, of a focal stack the middle plane, of a time series the
/// first. Returns `None` if none of those planes is in
/// this file or one is missing, and the number of planes it has (for files without TiffData).
fn parse_image(
    image: roxmltree::Node,
    file_name: &str,
    own: &str,
    ifd_base: usize,
) -> Result<(Option<OmeImage>, usize)> {
    let pixels = image
        .children()
        .find(|n| n.has_tag_name("Pixels"))
        .ok_or_else(|| bad("Image has no Pixels"))?;
    let size_c: usize = attr(pixels, "SizeC").unwrap_or(1).max(1);
    let size_z: usize = attr(pixels, "SizeZ").unwrap_or(1).max(1);
    let size_t: usize = attr(pixels, "SizeT").unwrap_or(1).max(1);
    let order = pixels.attribute("DimensionOrder").unwrap_or("XYCZT");
    let chans: Vec<_> = pixels
        .children()
        .filter(|n| n.has_tag_name("Channel"))
        .collect();
    let spp: usize = chans
        .first()
        .and_then(|c| attr(*c, "SamplesPerPixel"))
        .unwrap_or(1)
        .max(1);
    // SizeC counts samples, so RGB is SizeC=3 with one 3-sample Channel.
    let eff_c = if size_c.is_multiple_of(spp) {
        size_c / spp
    } else {
        size_c
    };
    let plane_count = eff_c * size_z * size_t;

    let plane_index = |c: usize, z: usize, t: usize| -> usize {
        let dims: Vec<(usize, usize)> = order
            .chars()
            .skip(2)
            .map(|d| match d {
                'C' => (c, eff_c),
                'Z' => (z, size_z),
                _ => (t, size_t),
            })
            .collect();
        dims.iter().rev().fold(0, |acc, &(v, size)| acc * size + v)
    };

    let mut map: HashMap<usize, (usize, Option<SetFile>)> = HashMap::new();
    let tds: Vec<_> = pixels
        .children()
        .filter(|n| n.has_tag_name("TiffData"))
        .collect();
    if tds.is_empty() {
        for p in 0..plane_count {
            map.insert(p, (ifd_base + p, None));
        }
    }
    for td in &tds {
        // A plane in another file of a multi-file set.
        let other = td
            .children()
            .find(|n| n.has_tag_name("UUID"))
            .and_then(|u| {
                let f = Path::new(u.attribute("FileName")?).file_name()?;
                let name = f.to_string_lossy().into_owned();
                let uuid = u.text().unwrap_or_default().trim().to_owned();
                let here = name.eq_ignore_ascii_case(file_name) || (!own.is_empty() && uuid == own);
                (!here).then_some(SetFile { name, uuid })
            });
        let ifd: usize = attr(*td, "IFD").unwrap_or(0);
        let first = plane_index(
            attr(*td, "FirstC").unwrap_or(0),
            attr(*td, "FirstZ").unwrap_or(0),
            attr(*td, "FirstT").unwrap_or(0),
        );
        let count: usize = attr(*td, "PlaneCount").unwrap_or(if td.attribute("IFD").is_some() {
            1
        } else {
            plane_count
        });
        for k in 0..count.min(plane_count.saturating_sub(first)) {
            map.insert(first + k, (ifd + k, other.clone()));
        }
    }

    // Of a stack of focal planes the one in the middle: the first and last
    // are above and below the tissue, and out of focus.
    let z = Some(size_z / 2)
        .filter(|&z| size_z > 2 && map.contains_key(&plane_index(0, z, 0)))
        .unwrap_or(0);
    let mut ifd_index = Vec::with_capacity(eff_c);
    let mut elsewhere = Vec::with_capacity(eff_c);
    for c in 0..eff_c {
        match map.remove(&plane_index(c, z, 0)) {
            Some((i, other)) => {
                ifd_index.push(i);
                elsewhere.push(other);
            }
            None => return Ok((None, plane_count)),
        }
    }
    if elsewhere.iter().all(Option::is_some) {
        return Ok((None, plane_count));
    }
    if elsewhere.iter().all(Option::is_none) {
        elsewhere.clear();
    }

    // A colour image whose red, green and blue are kept as three images of
    // 8 bits, which nothing in the file says.
    let colour = eff_c == 3
        && spp == 1
        && pixels.attribute("Type") == Some("uint8")
        && chans.iter().all(|c| {
            [
                "Name",
                "Fluor",
                "Color",
                "EmissionWavelength",
                "ExcitationWavelength",
            ]
            .iter()
            .all(|a| c.attribute(*a).is_none_or(str::is_empty))
        });
    let channels = (0..eff_c)
        .map(|c| {
            if colour {
                let (name, color) = RGB_PLANES[c];
                return ChannelInfo {
                    name: name.into(),
                    color: Some(color),
                    ..Default::default()
                };
            }
            let n = chans.get(c);
            let name = n
                .and_then(|n| n.attribute("Name").or_else(|| n.attribute("Fluor")))
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| format!("Channel {}", c + 1));
            ChannelInfo {
                name,
                emission_nm: n.and_then(|n| {
                    nanometres(
                        attr(*n, "EmissionWavelength"),
                        n.attribute("EmissionWavelengthUnit"),
                    )
                }),
                excitation_nm: n.and_then(|n| {
                    nanometres(
                        attr(*n, "ExcitationWavelength"),
                        n.attribute("ExcitationWavelengthUnit"),
                    )
                }),
                color: n.and_then(|n| attr::<i64>(*n, "Color")).and_then(ome_color),
                ..Default::default()
            }
        })
        .collect();

    Ok((
        Some(OmeImage {
            name: image.attribute("Name").unwrap_or_default().to_owned(),
            width: attr(pixels, "SizeX").unwrap_or(0),
            height: attr(pixels, "SizeY").unwrap_or(0),
            channels,
            samples_per_channel: spp as u16,
            ifd_index,
            elsewhere,
            mpp: microns(
                attr(pixels, "PhysicalSizeX"),
                pixels.attribute("PhysicalSizeXUnit"),
            ),
        }),
        plane_count,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plane_mapping_follows_dimension_order() {
        let xml = r#"<OME xmlns="http://www.openmicroscopy.org/Schemas/OME/2016-06">
          <Image ID="Image:0" Name="x"><Pixels DimensionOrder="XYZCT" SizeC="3" SizeZ="2" SizeT="1"
             SizeX="10" SizeY="20" Type="uint16" PhysicalSizeX="650" PhysicalSizeXUnit="nm">
            <Channel Name="DAPI" Color="65535" EmissionWavelength="461"/>
            <Channel Name="CD3" Color="-1"/>
            <Channel/>
            <TiffData/>
          </Pixels></Image></OME>"#;
        let (img, assoc) = parse_ome(xml, "a.ome.tiff").unwrap();
        assert!(assoc.is_empty());
        // XYZCT: Z varies fastest, so channel c at Z=0 is plane 2c.
        assert_eq!(img.ifd_index, vec![0, 2, 4]);
        let stack = xml.replace("SizeZ=\"2\"", "SizeZ=\"11\"");
        let (img, _) = parse_ome(&stack, "a.ome.tiff").unwrap();
        assert_eq!(img.ifd_index, vec![5, 16, 27], "the middle of the stack");
        assert_eq!(img.channels[0].name, "DAPI");
        assert_eq!(img.channels[0].color, Some([0, 0, 255]));
        assert_eq!(img.channels[0].emission_nm, Some(461.0));
        assert_eq!(img.channels[1].color, None);
        assert_eq!(img.channels[2].name, "Channel 3");
        assert!((img.mpp.unwrap() - 0.65).abs() < 1e-9);
        assert_eq!(
            aperio_mpp(
                "Aperio Image Library v11.0.37\r\n31568x24512 (256x256) J2K/KDU Q=70|AppMag = 20|MPP = 0.4990|Left = 25.1"
            ),
            Some(0.499)
        );
        assert_eq!(aperio_mpp("ImageJ=1.5|MPP = 0.5"), None);
        // A Philips TIFF (CAMELYON16 tumor_001): spacing in mm, quoted.
        let philips = r#"<?xml version="1.0" encoding="UTF-8" ?>
<DataObject ObjectType="DPUfsImport">
	<Attribute Name="DICOM_MANUFACTURER" Group="0x0008" Element="0x0070" PMSVR="IString">3D Histech</Attribute>
	<Attribute Name="DICOM_PIXEL_SPACING" Group="0x0028" Element="0x0030" PMSVR="IDoubleArray">&quot;0.000243094&quot; &quot;0.000243094&quot;</Attribute>
	<Attribute Name="DICOM_PIXEL_SPACING" Group="0x0028" Element="0x0030" PMSVR="IDoubleArray">&quot;0.000243902&quot; &quot;0.000243902&quot;</Attribute>
</DataObject>"#;
        let m = philips_mpp(philips).unwrap();
        assert!((m - 0.243094).abs() < 1e-9, "{m}");
        assert_eq!(philips_mpp("Aperio Image Library|MPP = 0.5"), None);
    }

    #[test]
    fn tiffdata_and_associated_images() {
        let xml = r#"<OME>
          <Image ID="Image:0" Name="macro image"><Pixels DimensionOrder="XYCZT" SizeC="3"
             SizeX="100" SizeY="50" Type="uint8">
            <Channel SamplesPerPixel="3"/><TiffData IFD="0" PlaneCount="1"/></Pixels></Image>
          <Image ID="Image:1" Name="main"><Pixels DimensionOrder="XYCZT" SizeC="2"
             SizeX="1000" SizeY="500" Type="uint16">
            <Channel/><Channel/>
            <TiffData IFD="1" PlaneCount="1" FirstC="0"><UUID FileName="b.ome.tif">u</UUID></TiffData>
            <TiffData IFD="7" PlaneCount="1" FirstC="1"><UUID FileName="B.OME.TIF">u</UUID></TiffData>
          </Pixels></Image>
          <Image ID="Image:2" Name="elsewhere"><Pixels DimensionOrder="XYCZT" SizeC="1"
             SizeX="9000" SizeY="9000" Type="uint16">
            <Channel/><TiffData IFD="0"><UUID FileName="other.ome.tif">u</UUID></TiffData>
          </Pixels></Image>
        </OME>"#;
        let (img, assoc) = parse_ome(xml, "b.ome.tif").unwrap();
        assert_eq!(img.name, "main");
        assert_eq!(img.ifd_index, vec![1, 7]);
        assert_eq!(assoc, vec![("macro".to_string(), 0)]);
    }

    /// A one-tile OME-TIFF of 64 x 64 16-bit samples in JPEG 2000 (34712),
    /// one of a set of `names`, whose UUIDs are `u0`, `u1`...
    fn one_of_a_set(names: &[&str], me: usize) -> Vec<u8> {
        let tile = include_bytes!("../testdata/33-layers.j2k");
        let mut xml = format!(
            r#"<OME UUID="u{me}"><Image ID="Image:0"><Pixels DimensionOrder="XYZCT" SizeC="{}" SizeX="64" SizeY="64" Type="uint16">"#,
            names.len()
        );
        for n in names {
            xml += &format!(r#"<Channel Name="in {n}"/>"#);
        }
        for (c, n) in names.iter().enumerate() {
            xml += &format!(
                r#"<TiffData FirstC="{c}" PlaneCount="1"><UUID FileName="{n}">u{c}</UUID></TiffData>"#
            );
        }
        xml += "</Pixels></Image></OME>\0";
        let mut file = b"II*\0\0\0\0\0".to_vec();
        let xml_at = file.len() as u32;
        file.extend(xml.as_bytes());
        let tile_at = file.len() as u32;
        file.extend(tile);
        let ifd = file.len() as u32;
        file[4..8].copy_from_slice(&ifd.to_le_bytes());
        let tags = [
            (256u16, 3u16, 1u32, 64u32),
            (257, 3, 1, 64),
            (258, 3, 1, 16),
            (259, 3, 1, 34712),
            (262, 3, 1, 1),
            (270, 2, xml.len() as u32, xml_at),
            (277, 3, 1, 1),
            (322, 3, 1, 64),
            (323, 3, 1, 64),
            (324, 4, 1, tile_at),
            (325, 4, 1, tile.len() as u32),
        ];
        file.extend((tags.len() as u16).to_le_bytes());
        for (tag, typ, count, value) in tags {
            file.extend(tag.to_le_bytes());
            file.extend(typ.to_le_bytes());
            file.extend(count.to_le_bytes());
            file.extend(value.to_le_bytes());
        }
        file.extend([0; 4]);
        file
    }

    #[test]
    fn ids_made_together_are_of_one_set() {
        // As 10x's public run Xenium_V1_humanLung_Cancer_FFPE has them.
        let listed = "urn:uuid:457ba512-c18a-11ee-b6c4-06813654a7371";
        assert!(same_id(
            listed,
            "urn:uuid:457ba90e-c18a-11ee-b6c4-06813654a7371"
        ));
        // Another file of the set, another day, another computer.
        assert!(!same_id(
            listed,
            "urn:uuid:457ba90e-c18a-11ee-b6c4-06813654a7372"
        ));
        assert!(!same_id(
            listed,
            "urn:uuid:457ba90e-c18b-11ee-b6c4-06813654a7371"
        ));
        assert!(!same_id(
            listed,
            "urn:uuid:457ba90e-c18a-11ee-b6c4-16813654a7371"
        ));
        // Random ids (version 4) have no time in them.
        let random = "urn:uuid:457ba512-c18a-41ee-b6c4-06813654a737";
        assert!(same_id(random, random));
        assert!(!same_id(
            random,
            "urn:uuid:457ba90e-c18a-41ee-b6c4-06813654a737"
        ));
        assert!(!same_id("u0", "u1"));
    }

    #[test]
    fn a_set_of_files_opens_whole_from_any_of_them() {
        let dir = tempfile::tempdir().unwrap();
        let names = ["a_0000.ome.tif", "a_0001.ome.tif"];
        let write = |me: usize, bytes: Vec<u8>| {
            std::fs::write(dir.path().join(names[me]), bytes).unwrap();
        };
        write(0, one_of_a_set(&names, 0));
        write(1, one_of_a_set(&names, 1));
        for n in names {
            let s = OmeTiffSlide::open(&dir.path().join(n)).unwrap();
            assert!(s.is_file_set());
            let Channels::Multi { channels, .. } = &s.info.channels else {
                panic!("not multichannel");
            };
            let got: Vec<&str> = channels.iter().map(|c| c.name.as_str()).collect();
            assert_eq!(got, ["in a_0000.ome.tif", "in a_0001.ome.tif"]);
            let t = s.read_tile(TileKey::new(0, 0, 0)).unwrap();
            let TileData::Channels { planes, .. } = &t.data else {
                panic!("not multichannel");
            };
            // The values OpenJPEG gives for this tile.
            for p in planes {
                assert_eq!(p.len(), 64 * 64 * 2);
                assert_eq!(u16::from_le_bytes([p[0], p[1]]), 20603);
            }
        }

        // A file of the right name from another set is not mixed in.
        write(1, one_of_a_set(&["b.ome.tif", names[1]], 1));
        let e = OmeTiffSlide::open(&dir.path().join(names[0])).unwrap_err();
        assert!(e.to_string().contains("does not belong"), "{e}");

        // Nor is a channel left out without a word.
        std::fs::remove_file(dir.path().join(names[1])).unwrap();
        let e = OmeTiffSlide::open(&dir.path().join(names[0])).unwrap_err();
        assert!(e.to_string().contains("must be in the same folder"), "{e}");
    }

    /// A made-up NDPI file: each level one JPEG with restart markers, and the
    /// macro. `width` must be a whole number of 64-pixel restart intervals.
    fn ndpi(levels: &[(u16, u16)]) -> Vec<u8> {
        let jpeg = |w: u16, h: u16, restart: u16| {
            let px: Vec<u8> = (0..h)
                .flat_map(|y| (0..w).flat_map(move |x| [(x / 4) as u8, (y / 2) as u8, 90]))
                .collect();
            let mut out = Vec::new();
            let mut enc = jpeg_encoder::Encoder::new(&mut out, 100);
            enc.set_sampling_factor(jpeg_encoder::SamplingFactor::R_4_4_4);
            enc.set_restart_interval(restart);
            enc.encode(&px, w, h, jpeg_encoder::ColorType::Rgb).unwrap();
            out
        };
        let mut file = b"II*\0\0\0\0\0".to_vec();
        let mut link = 4;
        let images = levels
            .iter()
            .map(|&s| (s, 40.0f32))
            .chain([((160, 40), -1.0)]);
        for ((w, h), lens) in images {
            let level = lens > 0.0;
            let data = jpeg(w, h, if level { 8 } else { 0 });
            // Where the scan starts, then after each restart marker.
            let sos = data.windows(2).position(|p| p == [0xFF, 0xDA]).unwrap();
            let mut starts = vec![(sos + 2 + 12) as u32];
            let marks = data.windows(2).enumerate().skip(sos);
            starts.extend(
                marks
                    .filter(|(_, p)| p[0] == 0xFF && (0xD0..=0xD7).contains(&p[1]))
                    .map(|(i, _)| i as u32 + 2),
            );
            let mut data = data;
            // Levels too large for JPEG say 0; so does every one here.
            let sof = data.windows(2).position(|p| p == [0xFF, 0xC0]).unwrap();
            if level {
                data[sof + 5..sof + 9].fill(0);
            }
            let at = file.len() as u32;
            file.extend(&data);
            let bits_at = file.len() as u32;
            file.extend([8u16, 8, 8].iter().flat_map(|v| v.to_le_bytes()));
            let starts_at = file.len() as u32;
            file.extend(starts.iter().flat_map(|v| v.to_le_bytes()));
            let mut tags = vec![
                (256u16, 4u16, 1u32, u32::from(w)),
                (257, 4, 1, u32::from(h)),
                (258, 3, 3, bits_at),
                (259, 3, 1, 7),
                (262, 3, 1, 6),
                (273, 4, 1, at),
                (277, 3, 1, 3),
                (278, 4, 1, u32::from(h)),
                (279, 4, 1, data.len() as u32),
                (65420, 4, 1, 1),
                (65421, 11, 1, lens.to_bits()),
            ];
            if level {
                tags.push((65426, 4, starts.len() as u32, starts_at));
            }
            let ifd = file.len() as u32;
            file[link..link + 4].copy_from_slice(&ifd.to_le_bytes());
            file.extend((tags.len() as u16).to_le_bytes());
            for (tag, typ, count, value) in tags {
                file.extend(tag.to_le_bytes());
                file.extend(typ.to_le_bytes());
                file.extend(count.to_le_bytes());
                file.extend(value.to_le_bytes());
            }
            link = file.len();
            file.extend([0; 8]);
        }
        file
    }

    #[test]
    fn an_ndpi_slide_streams_by_its_restart_markers() {
        let open = |b: Vec<u8>| crate::open_source(Arc::new(crate::MemorySource::new("a.ndpi", b)));
        let s = open(ndpi(&[(1024, 600), (512, 300)])).unwrap();
        let info = s.info();
        assert_eq!(info.vendor.as_deref(), Some("Hamamatsu NDPI"));
        assert_eq!(info.associated, ["macro"]);
        assert_eq!((info.width(), info.height()), (1024, 600));
        for (key, w, h) in [
            (TileKey::new(0, 1, 1), 512, 88),
            (TileKey::new(1, 0, 0), 512, 300),
        ] {
            let t = pollster::block_on(s.tile(key)).unwrap();
            assert_eq!((t.width, t.height), (w, h));
            let TileData::Rgba8(px) = &t.data else {
                panic!("not RGBA");
            };
            let (left, top) = (key.col * 512, key.row * 512);
            for (x, y) in [(3, 3), (70, 9), (511, h - 1), (300, 60)] {
                let p = &px[((y * w + x) * 4) as usize..][..3];
                let at = |v: u64, by: u64| (v / by) as u8;
                let want = [at(left + u64::from(x), 4), at(top + u64::from(y), 2), 90];
                let near = p.iter().zip(want).all(|(a, b)| a.abs_diff(b) <= 4);
                assert!(near, "{key:?} at {x},{y}: {p:?}, not {want:?}");
            }
        }
        let glass = pollster::block_on(s.associated("macro")).unwrap();
        assert_eq!((glass.width, glass.height), (160, 40));

        // A marker list that does not fit the picture is refused, not drawn.
        let mut short = ndpi(&[(1024, 600)]);
        let at = short
            .windows(4)
            .position(|w| w == [0x92, 0xFF, 4, 0])
            .unwrap();
        short[at + 4] -= 1;
        assert!(matches!(open(short), Err(PatinaError::Unsupported(_))));
    }

    #[test]
    fn downsample_averages_and_handles_edges() {
        // 3x2 u16 image, one sample.
        let src: Vec<u8> = [1u16, 3, 10, 5, 7, 20]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        let out = downsample2(&src, 3, 2, 2, 1, 1, SampleKind::U16);
        let v: Vec<u16> = out
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| u16::from_le_bytes(*b))
            .collect();
        assert_eq!(v, vec![4, 15]);
    }

    #[test]
    fn signed_samples_become_float() {
        let raw: Vec<u8> = (-5i16).to_le_bytes().to_vec();
        let out = convert(&raw, SampleKind::I16, PixelType::F32);
        assert_eq!(f32::from_le_bytes(out[..4].try_into().unwrap()), -5.0);
    }

    /// A little-endian TIFF with one RGB image in LZW strips, each decoding
    /// to `extra` bytes more than it should.
    fn lzw_strips(pixels: &[u8], width: usize, rows: usize, extra: usize) -> Vec<u8> {
        let height = pixels.len() / (width * 3);
        let mut out = b"II*\0\0\0\0\0".to_vec();
        let (mut offsets, mut counts) = (Vec::new(), Vec::new());
        for strip in pixels.chunks(rows * width * 3) {
            let strip = [strip, &vec![7; extra]].concat();
            let packed = weezl::encode::Encoder::with_tiff_size_switch(weezl::BitOrder::Msb, 8)
                .encode(&strip)
                .unwrap();
            offsets.push(out.len() as u32);
            counts.push(packed.len() as u32);
            out.extend(packed);
        }
        let mut list = |v: &[u32]| {
            let at = out.len() as u32;
            out.extend(v.iter().flat_map(|v| v.to_le_bytes()));
            at
        };
        let (offsets_at, counts_at) = (list(&offsets), list(&counts));
        // Bits per sample: three shorts of 8.
        let bits_at = list(&[8 | 8 << 16, 8]);
        let n = offsets.len() as u32;
        let ifd = out.len() as u32;
        out[4..8].copy_from_slice(&ifd.to_le_bytes());
        let tags: [(u16, u16, u32, u32); 10] = [
            (256, 4, 1, width as u32),
            (257, 4, 1, height as u32),
            (258, 3, 3, bits_at),
            (259, 3, 1, 5),
            (262, 3, 1, 2),
            (273, 4, n, offsets_at),
            (277, 3, 1, 3),
            (278, 4, 1, rows as u32),
            (279, 4, n, counts_at),
            (284, 3, 1, 1),
        ];
        out.extend((tags.len() as u16).to_le_bytes());
        for (tag, kind, count, value) in tags {
            out.extend(tag.to_le_bytes());
            out.extend(kind.to_le_bytes());
            out.extend(count.to_le_bytes());
            out.extend(value.to_le_bytes());
        }
        out.extend([0; 4]);
        out
    }

    /// Issue 655: strips two bytes too long lost their tiles, and there was
    /// nothing to zoom out to.
    /// A QPTIFF as the scanners write it, with uncompressed images: `ty`,
    /// name, colour, width, height and the grey level of all its pixels.
    fn qptiff(images: &[(&str, &str, &str, u32, u32, u8)]) -> Vec<u8> {
        let mut out = b"II*\0\0\0\0\0".to_vec();
        let mut link = 4;
        for (ty, name, color, w, h, grey) in images {
            let pixels = out.len() as u32;
            out.extend(vec![*grey; (w * h) as usize]);
            let xml = format!(
                "<?xml version=\"1.0\" encoding=\"utf-16\"?>\r\n<PerkinElmer-QPI-ImageDescription><ImageType>{ty}</ImageType><Barcode /><Name>{name}</Name><Color>{color}</Color><Responsivity><Filter><Name>other</Name></Filter></Responsivity></PerkinElmer-QPI-ImageDescription>\0"
            );
            let text = out.len() as u32;
            out.extend(xml.bytes());
            // Pixels to a centimetre: 0.5 µm.
            let resolution = out.len() as u32;
            out.extend([20_000u32, 1].iter().flat_map(|v| v.to_le_bytes()));
            let ifd = out.len() as u32;
            out[link..link + 4].copy_from_slice(&ifd.to_le_bytes());
            let tags: [(u16, u16, u32, u32); 12] = [
                (256, 4, 1, *w),
                (257, 4, 1, *h),
                (258, 3, 1, 8),
                (259, 3, 1, 1),
                (262, 3, 1, 1),
                (270, 2, xml.len() as u32, text),
                (273, 4, 1, pixels),
                (277, 3, 1, 1),
                (278, 4, 1, *h),
                (279, 4, 1, w * h),
                (282, 5, 1, resolution),
                (296, 3, 1, 3),
            ];
            out.extend((tags.len() as u16).to_le_bytes());
            for (tag, kind, count, value) in tags {
                out.extend(tag.to_le_bytes());
                out.extend(kind.to_le_bytes());
                out.extend(count.to_le_bytes());
                out.extend(value.to_le_bytes());
            }
            link = out.len();
            out.extend([0; 4]);
        }
        out
    }

    /// #878: only the first channel was shown.
    #[test]
    fn a_fluorescence_qptiff_opens_with_all_its_channels() {
        let (full, half) = ("FullResolution", "ReducedResolution");
        let file = qptiff(&[
            (full, "DAPI", "0,0,255", 1200, 800, 10),
            (full, "Opal 570", "255,255,0", 1200, 800, 20),
            (full, "Sample AF", "0,0,0", 1200, 800, 30),
            ("Thumbnail", "", "", 60, 40, 1),
            (half, "DAPI", "0,0,255", 600, 400, 11),
            (half, "Opal 570", "255,255,0", 600, 400, 21),
            (half, "Sample AF", "0,0,0", 600, 400, 31),
            ("Overview", "", "", 90, 60, 2),
            ("Label", "", "", 50, 50, 3),
        ]);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.qptiff");
        std::fs::write(&path, file).unwrap();
        let slide = crate::open(&path).unwrap();
        let info = slide.info();
        let Channels::Multi { channels, .. } = &info.channels else {
            panic!("a multiplex slide")
        };
        let names: Vec<_> = channels
            .iter()
            .map(|c| (c.name.as_str(), c.color))
            .collect();
        let want = [
            ("DAPI", Some([0, 0, 255])),
            ("Opal 570", Some([255, 255, 0])),
            ("Sample AF", None),
        ];
        assert_eq!(names, want);
        assert_eq!(info.associated, ["label", "macro", "thumbnail"]);
        assert_eq!(info.microns_per_pixel, Some(0.5));
        // Full size, the copy in the file, and one averaged from that.
        for (level, grey) in [(0, [10, 20, 30]), (1, [11, 21, 31]), (2, [11, 21, 31])] {
            let tile = pollster::block_on(slide.tile(TileKey::new(level, 0, 0))).unwrap();
            let TileData::Channels { planes, .. } = &tile.data else {
                panic!("a multiplex tile")
            };
            let first: Vec<u8> = planes.iter().map(|p| p[0]).collect();
            assert_eq!(first, grey, "level {level}");
        }
    }

    #[test]
    fn one_image_in_long_lzw_strips_opens_whole_and_zooms_out() {
        let (w, h) = (2700usize, 2100usize);
        let pixels: Vec<u8> = (0..w * h)
            .flat_map(|i| {
                let (x, y) = (i % w, i / w);
                [(x / 11) as u8, (y / 9) as u8, (x * y / 997) as u8]
            })
            .collect();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("strips.tif");
        std::fs::write(&path, lzw_strips(&pixels, w, 77, 2)).unwrap();
        assert!(is_one_image(&path));

        let slide = crate::open(&path).unwrap();
        let levels = slide.info().levels.clone();
        assert_eq!(levels.len(), 4, "zooms out until it fits in one tile");

        let (mut image, mut iw, mut ih) = (pixels, w, h);
        for (l, level) in levels.iter().enumerate() {
            let (lw, lh) = (level.width as usize, level.height as usize);
            if l > 0 {
                image = downsample2(&image, iw, ih, lw, lh, 3, SampleKind::U8);
                (iw, ih) = (lw, lh);
            }
            let ts = TILE_SIZE as usize;
            for (row, y) in (0..lh).step_by(ts).enumerate() {
                for (col, x) in (0..lw).step_by(ts).enumerate() {
                    let key = TileKey::new(l as u32, col as u64, row as u64);
                    let tile = pollster::block_on(slide.tile(key)).unwrap();
                    let TileData::Rgba8(data) = &tile.data else {
                        panic!("a colour tile")
                    };
                    let mut at = 0;
                    for yy in y..(y + ts).min(lh) {
                        for xx in x..(x + ts).min(lw) {
                            let i = (yy * iw + xx) * 3;
                            assert_eq!(data[at..at + 3], image[i..i + 3], "{l} {xx} {yy}");
                            at += 4;
                        }
                    }
                }
            }
        }
    }

    fn ome(root: &str, pixels: &str, inside: &str) -> OmeImage {
        let xml = format!(
            r#"<OME xmlns="http://www.openmicroscopy.org/Schemas/OME/2016-06" {root}><Image ID="Image:0"><Pixels DimensionOrder="XYCZT" SizeZ="1" SizeT="1" SizeX="636" SizeY="567" {pixels}>{inside}</Pixels></Image></OME>"#
        );
        parse_ome(&xml, "renamed.ome.tif").unwrap().0
    }

    /// Issue 957: such files were refused.
    #[test]
    fn a_renamed_file_still_has_its_own_planes() {
        let planes = r#"<Channel Name="DAPI"/><TiffData IFD="0" PlaneCount="1"><UUID FileName="first.ome.tif">urn:uuid:1</UUID></TiffData>"#;
        let own = r#"UUID="urn:uuid:1""#;
        let img = ome(own, r#"SizeC="1" Type="uint16""#, planes);
        assert!(img.elsewhere.is_empty());
        let other = format!(
            r#"<OME xmlns="http://www.openmicroscopy.org/Schemas/OME/2016-06" UUID="urn:uuid:2"><Image><Pixels SizeC="1" SizeX="6" SizeY="5">{planes}</Pixels></Image></OME>"#
        );
        assert!(parse_ome(&other, "renamed.ome.tif").is_err());
    }

    /// Issue 960: they were three grey channels.
    #[test]
    fn colour_kept_as_three_images_has_its_colours() {
        let three = "<Channel/><Channel/><Channel/>";
        let colours = |ty: &str, inside: &str| -> Vec<_> {
            let img = ome("", &format!(r#"SizeC="3" Type="{ty}""#), inside);
            img.channels.iter().map(|c| c.color).collect()
        };
        let rgb = [Some([255, 0, 0]), Some([0, 255, 0]), Some([0, 0, 255])];
        assert_eq!(colours("uint8", three), rgb);
        assert_eq!(colours("uint16", three), [None; 3]);
        let named = r#"<Channel Name="DAPI"/><Channel/><Channel/>"#;
        assert_eq!(colours("uint8", named), [None; 3]);
    }

    /// Issue 959: a pixel was as large as the image.
    #[test]
    fn an_image_size_from_imctools_is_not_a_pixel_size() {
        let size = r#"SizeC="1" Type="uint16" PhysicalSizeX="636.0""#;
        let img = ome(r#"Creator="imctools 2.1.0""#, size, "<Channel/>");
        assert_eq!(img.mpp, Some(1.0));
        assert_eq!(ome("", size, "<Channel/>").mpp, Some(636.0));
    }

    /// Issue 966: tissue 13 to 27 cm wide.
    #[test]
    fn the_cameras_pixel_size_is_not_the_slides() {
        let mpp = |w: u32| {
            let xml = format!(
                r#"<OME xmlns="http://www.openmicroscopy.org/Schemas/OME/2016-06"><Image ID="Image:0"><Pixels DimensionOrder="XYCZT" SizeC="1" SizeZ="1" SizeT="1" SizeX="{w}" SizeY="567" Type="uint16" PhysicalSizeX="6.5"><Channel/></Pixels></Image></OME>"#
            );
            parse_ome(&xml, "a.ome.tif").unwrap().0.mpp
        };
        assert_eq!(mpp(20_045), None);
        assert_eq!(mpp(9_000), Some(6.5), "a scan at low power");
    }

    /// A TIFF of 16-bit images one pixel high, with the first one's
    /// description and each one's page name.
    fn pages(about: &str, images: &[(&str, u32, u16)]) -> Vec<u8> {
        pages_of(about, images, 16)
    }

    /// The same with samples of `bits` bits. The 8-bit ones have an image
    /// under them, as Bio-Formats writes smaller copies.
    fn pages_of(about: &str, images: &[(&str, u32, u16)], bits: u32) -> Vec<u8> {
        let mut out = b"II*\0\0\0\0\0".to_vec();
        let mut link = 4;
        for (n, (name, w, grey)) in images.iter().enumerate() {
            let at = |out: &mut Vec<u8>, b: &[u8]| {
                let at = out.len() as u32;
                out.extend(b);
                at
            };
            let sample = &grey.to_le_bytes()[..bits as usize / 8];
            let pixels = at(&mut out, &sample.repeat(*w as usize));
            let about = if n == 0 { about } else { "" };
            let (about, name) = (format!("{about:8}\0"), format!("{name:8}\0"));
            let about_at = at(&mut out, about.as_bytes());
            let name_at = at(&mut out, name.as_bytes());
            let ifd = out.len() as u32;
            out[link..link + 4].copy_from_slice(&ifd.to_le_bytes());
            let mut tags = vec![
                (256u16, 4u16, 1u32, *w),
                (257, 4, 1, 1),
                (258, 3, 1, bits),
                (259, 3, 1, 1),
                (262, 3, 1, 1),
                (270, 2, about.len() as u32, about_at),
                (273, 4, 1, pixels),
                (277, 3, 1, 1),
                (278, 4, 1, 1),
                (279, 4, 1, w * bits / 8),
                (285, 2, name.len() as u32, name_at),
            ];
            if bits == 8 {
                tags.push((330, 4, 1, ifd));
            }
            out.extend((tags.len() as u16).to_le_bytes());
            for (tag, kind, count, value) in tags {
                out.extend(tag.to_le_bytes());
                out.extend(kind.to_le_bytes());
                out.extend(count.to_le_bytes());
                out.extend(value.to_le_bytes());
            }
            link = out.len();
            out.extend([0; 4]);
        }
        out
    }

    /// Issue 958: the same of a colour image whose OME-XML was taken out.
    #[test]
    fn colour_kept_as_three_pages_has_its_colours() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.ome.tif");
        let images = [("", 4, 200), ("", 4, 150), ("", 4, 180)];
        // Issue 960: names without colours, as Ashlar writes them.
        let named = r#"<OME xmlns="http://www.openmicroscopy.org/Schemas/OME/2016-06"><Image ID="Image:0"><Pixels DimensionOrder="XYZCT" SizeC="3" SizeZ="1" SizeT="1" SizeX="4" SizeY="1" Type="uint8"><Channel Name="Red"/><Channel Name="Green"/><Channel Name="Blue"/><TiffData IFD="0" PlaneCount="3"/></Pixels></Image></OME>"#;
        for about in ["-", named] {
            std::fs::write(&path, pages_of(about, &images, 8)).unwrap();
            let slide = crate::open(&path).unwrap();
            assert_eq!(slide.info().channels, Channels::Rgb, "{about}");
            let tile = pollster::block_on(slide.tile(TileKey::new(0, 0, 0))).unwrap();
            let TileData::Rgba8(data) = &tile.data else {
                panic!("a colour tile")
            };
            assert_eq!(data[..4], [200, 150, 180, 255]);
        }
    }

    /// Issue 958: only the first was shown.
    #[test]
    fn a_tiff_with_an_image_per_channel_opens_with_all_of_them() {
        let dir = tempfile::tempdir().unwrap();
        // Channel names and the value of each one's first pixel.
        let open = |about: &str, images: &[(&str, u32, u16)]| -> Vec<(String, u16)> {
            let path = dir.path().join("a.tif");
            std::fs::write(&path, pages(about, images)).unwrap();
            let slide = crate::open(&path).unwrap();
            let Channels::Multi { channels, .. } = &slide.info().channels else {
                panic!("a multiplex slide")
            };
            let tile = pollster::block_on(slide.tile(TileKey::new(0, 0, 0))).unwrap();
            let TileData::Channels { planes, .. } = &tile.data else {
                panic!("a multiplex tile")
            };
            let names = channels.iter().map(|c| c.name.clone());
            names
                .zip(planes.iter().map(|p| u16::from_le_bytes([p[0], p[1]])))
                .collect()
        };
        let say = |v: &[(&str, u16)]| -> Vec<(String, u16)> {
            v.iter().map(|(n, g)| ((*n).to_owned(), *g)).collect()
        };
        assert_eq!(
            open("", &[("CD8(Dy162Di)", 4, 7), ("", 4, 8), ("", 2, 9)]),
            say(&[("CD8(Dy162Di)", 7), ("Channel 2", 8)]),
            "up to the first of another size"
        );
        let grey: Vec<_> = (0..12u16).map(|g| ("", 4, g)).collect();
        assert_eq!(
            open("ImageJ=1.5\nimages=12\nchannels=2\nframes=6\n", &grey)[11],
            ("Round 6, channel 2".to_owned(), 11)
        );
        assert_eq!(open("ImageJ=1.5\nimages=12\nslices=12\n", &grey).len(), 12);
        assert_eq!(
            open(
                "ImageJ=1.5\nimages=12\nchannels=2\nslices=3\nframes=2\n",
                &grey
            ),
            say(&[
                ("Round 1, channel 1", 2),
                ("Round 1, channel 2", 3),
                ("Round 2, channel 1", 8),
                ("Round 2, channel 2", 9),
            ]),
            "the middle plane of each stack"
        );
    }

    /// Issue 1134: a tiled 8-bit RGB OME-TIFF (.btf) with no pyramid levels
    /// and a second tiny image (like Visium HD's full-size H&E) must keep
    /// synthesized overview levels instead of going to wsi-rs with one level,
    /// and must read high-downsample overviews via the fast uncompressed
    /// sampler without reading the whole file.
    #[test]
    fn tiled_rgb_ome_tiff_without_smaller_copies_opens_with_overview_levels() {
        assert!(crate::supported_extensions().contains(&"btf"));
        let (w, h, tw, th) = (4096u32, 2048u32, 512u32, 512u32);
        let (nx, ny) = (w / tw, h / th);
        let xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?><OME xmlns="http://www.openmicroscopy.org/Schemas/OME/2016-06"><Image ID="Image:0" Name="H&amp;E"><Pixels ID="Pixels:0" DimensionOrder="XYZCT" Type="uint8" SizeX="{w}" SizeY="{h}" SizeZ="1" SizeC="3" SizeT="1" Interleaved="true" PhysicalSizeX="0.2738" PhysicalSizeXUnit="µm" PhysicalSizeY="0.2738" PhysicalSizeYUnit="µm"><Channel ID="Channel:0:0" SamplesPerPixel="3"/><TiffData FirstC="0" FirstT="0" FirstZ="0" IFD="0" PlaneCount="1"/></Pixels></Image><Image ID="Image:1" Name="label"><Pixels ID="Pixels:1" DimensionOrder="XYZCT" Type="uint8" SizeX="27" SizeY="34" SizeZ="1" SizeC="3" SizeT="1" Interleaved="true"><Channel ID="Channel:1:0" SamplesPerPixel="3"/><TiffData FirstC="0" FirstT="0" FirstZ="0" IFD="1" PlaneCount="1"/></Pixels></Image></OME>"#
        );
        // Four coloured quadrants so level 0, level 1 (recursive) and level 3
        // (scale = 8, fast uncompressed sampler) can be verified pixel-by-pixel.
        let mut out = Vec::from(*b"II*\0");
        out.extend([0u8; 4]); // placeholder for IFD0 offset
        let tile_bytes = tw * th * 3;
        let palette: [[u8; 3]; 4] = [[220, 40, 40], [40, 200, 40], [40, 60, 220], [220, 180, 40]];
        let mut q_off = [0u32; 4];
        for (i, color) in palette.iter().enumerate() {
            q_off[i] = out.len() as u32;
            for _ in 0..(tw * th) {
                out.extend_from_slice(color);
            }
        }
        let mut tile_offsets = Vec::with_capacity((nx * ny) as usize);
        let tile_counts = vec![tile_bytes; (nx * ny) as usize];
        for ty in 0..ny {
            for tx in 0..nx {
                let qi = usize::from(tx >= nx / 2) + 2 * usize::from(ty >= ny / 2);
                tile_offsets.push(q_off[qi]);
            }
        }
        // Second tiny image (27 x 34 RGB strip), as on the Visium HD .btf.
        let tiny_off = out.len() as u32;
        let tiny_bytes = 27u32 * 34 * 3;
        out.extend(std::iter::repeat_n(128u8, tiny_bytes as usize));

        // Auxiliary arrays for IFD0: BitsPerSample, ImageDescription,
        // XResolution (96 dpi screen default), TileOffsets, TileByteCounts.
        let bps_off = out.len() as u32;
        for _ in 0..3 {
            out.extend_from_slice(&8u16.to_le_bytes());
        }
        let desc_off = out.len() as u32;
        out.extend_from_slice(xml.as_bytes());
        out.push(0);
        let desc_len = xml.len() as u32 + 1;
        let xres_off = out.len() as u32;
        out.extend_from_slice(&96u32.to_le_bytes());
        out.extend_from_slice(&1u32.to_le_bytes());
        let toff_off = out.len() as u32;
        for &o in &tile_offsets {
            out.extend_from_slice(&o.to_le_bytes());
        }
        let tcnt_off = out.len() as u32;
        for &c in &tile_counts {
            out.extend_from_slice(&c.to_le_bytes());
        }

        let write_entry = |out: &mut Vec<u8>, tag: u16, kind: u16, count: u32, val: u32| {
            out.extend_from_slice(&tag.to_le_bytes());
            out.extend_from_slice(&kind.to_le_bytes());
            out.extend_from_slice(&count.to_le_bytes());
            out.extend_from_slice(&val.to_le_bytes());
        };

        // IFD0: 4096 x 2048 tiled 8-bit RGB OME-TIFF (no SubIFDs).
        let ifd0_off = out.len() as u32;
        out[4..8].copy_from_slice(&ifd0_off.to_le_bytes());
        let entries0: [(u16, u16, u32, u32); 14] = [
            (256, 4, 1, w),                                // ImageWidth
            (257, 4, 1, h),                                // ImageLength
            (258, 3, 3, bps_off),                          // BitsPerSample
            (259, 3, 1, 1),                                // Compression = None
            (262, 3, 1, 2),                                // Photometric = RGB
            (270, 2, desc_len, desc_off),                  // ImageDescription (OME-XML)
            (277, 3, 1, 3),                                // SamplesPerPixel
            (282, 5, 1, xres_off),                         // XResolution = 96 dpi
            (284, 3, 1, 1),                                // PlanarConfiguration = Chunky
            (296, 3, 1, 2),                                // ResolutionUnit = Inch
            (322, 4, 1, tw),                               // TileWidth
            (323, 4, 1, th),                               // TileLength
            (324, 4, tile_offsets.len() as u32, toff_off), // TileOffsets
            (325, 4, tile_counts.len() as u32, tcnt_off),  // TileByteCounts
        ];
        out.extend_from_slice(&(entries0.len() as u16).to_le_bytes());
        for (tag, kind, count, val) in entries0 {
            write_entry(&mut out, tag, kind, count, val);
        }
        let next_link = out.len();
        out.extend_from_slice(&0u32.to_le_bytes());

        // IFD1: tiny 27 x 34 RGB strip image.
        let ifd1_off = out.len() as u32;
        out[next_link..next_link + 4].copy_from_slice(&ifd1_off.to_le_bytes());
        let entries1: [(u16, u16, u32, u32); 10] = [
            (256, 4, 1, 27),
            (257, 4, 1, 34),
            (258, 3, 3, bps_off),
            (259, 3, 1, 1),
            (262, 3, 1, 2),
            (273, 4, 1, tiny_off),
            (277, 3, 1, 3),
            (278, 4, 1, 34),
            (279, 4, 1, tiny_bytes),
            (284, 3, 1, 1),
        ];
        out.extend_from_slice(&(entries1.len() as u16).to_le_bytes());
        for (tag, kind, count, val) in entries1 {
            write_entry(&mut out, tag, kind, count, val);
        }
        out.extend_from_slice(&0u32.to_le_bytes());

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("visium_he.btf");
        std::fs::write(&path, &out).unwrap();

        let slide = crate::open(&path).unwrap();
        let info = slide.info();
        assert_eq!(
            info.levels.len(),
            4,
            "should synthesize levels down to 512x256: {:?}",
            info.levels
        );
        assert_eq!(info.levels[3].width, 512);
        assert_eq!(info.levels[3].height, 256);
        assert!(
            (info.microns_per_pixel.unwrap() - 0.2738).abs() < 1e-6,
            "pixel size should come from OME-XML, not 96 dpi XResolution: {:?}",
            info.microns_per_pixel
        );

        // Level 3 (scale = 8) averages this 25 MB file exactly (< SAMPLED_LEVEL_MIN_BYTES).
        let overview = pollster::block_on(slide.tile(TileKey::new(3, 0, 0))).unwrap();
        let TileData::Rgba8(px) = &overview.data else {
            panic!("expected RGBA8 tile");
        };
        let at = |x: usize, y: usize| -> [u8; 4] {
            let i = (y * 512 + x) * 4;
            [px[i], px[i + 1], px[i + 2], px[i + 3]]
        };
        assert_eq!(at(128, 64), [220, 40, 40, 255]);
        assert_eq!(at(384, 64), [40, 200, 40, 255]);
        assert_eq!(at(128, 192), [40, 60, 220, 255]);
        assert_eq!(at(384, 192), [220, 180, 40, 255]);
    }

    /// Issue 1134 at Visium HD scale: a 75,250 x 48,740 uncompressed tiled
    /// RGB BigTIFF OME-TIFF (14,112 tiles of 512 x 512, ~11 GB logical pixels,
    /// plus a second 27 x 34 image) opens with 9 levels and renders its
    /// level-8 overview (scale = 256) in under a second with bounded memory.
    #[test]
    fn huge_single_level_bigtiff_ome_opens_and_renders_overview_fast() {
        let (w, h, tw, th) = (75_250u64, 48_740u64, 512u64, 512u64);
        let (nx, ny) = (w.div_ceil(tw), h.div_ceil(th));
        assert_eq!(nx * ny, 14_112);
        let xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?><OME xmlns="http://www.openmicroscopy.org/Schemas/OME/2016-06"><Image ID="Image:0" Name="H&amp;E"><Pixels ID="Pixels:0" DimensionOrder="XYZCT" Type="uint8" SizeX="{w}" SizeY="{h}" SizeZ="1" SizeC="3" SizeT="1" Interleaved="true" PhysicalSizeX="0.2738" PhysicalSizeXUnit="µm"><Channel ID="Channel:0:0" SamplesPerPixel="3"/><TiffData FirstC="0" FirstT="0" FirstZ="0" IFD="0" PlaneCount="1"/></Pixels></Image><Image ID="Image:1" Name="label"><Pixels ID="Pixels:1" DimensionOrder="XYZCT" Type="uint8" SizeX="27" SizeY="34" SizeZ="1" SizeC="3" SizeT="1" Interleaved="true"><Channel ID="Channel:1:0" SamplesPerPixel="3"/><TiffData FirstC="0" FirstT="0" FirstZ="0" IFD="1" PlaneCount="1"/></Pixels></Image></OME>"#
        );
        // Little-endian BigTIFF header: "II", 43, offset size 8, 0, IFD0 offset.
        let mut out = Vec::new();
        out.extend_from_slice(b"II");
        out.extend_from_slice(&43u16.to_le_bytes());
        out.extend_from_slice(&8u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u64.to_le_bytes()); // IFD0 offset placeholder

        let tile_bytes = tw * th * 3;
        let palette: [[u8; 3]; 4] = [[210, 50, 50], [50, 190, 60], [50, 70, 210], [215, 175, 45]];
        let mut q_off = [0u64; 4];
        for (i, color) in palette.iter().enumerate() {
            q_off[i] = out.len() as u64;
            for _ in 0..(tw * th) {
                out.extend_from_slice(color);
            }
        }
        let tiny_off = out.len() as u64;
        let tiny_bytes = 27u64 * 34 * 3;
        out.extend(std::iter::repeat_n(128u8, tiny_bytes as usize));

        let desc_off = out.len() as u64;
        out.extend_from_slice(xml.as_bytes());
        out.push(0);
        let desc_len = xml.len() as u64 + 1;

        let toff_off = out.len() as u64;
        for ty in 0..ny {
            for tx in 0..nx {
                let qi = usize::from(tx >= nx / 2) + 2 * usize::from(ty >= ny / 2);
                out.extend_from_slice(&q_off[qi].to_le_bytes());
            }
        }
        let tcnt_off = out.len() as u64;
        for _ in 0..(nx * ny) {
            out.extend_from_slice(&tile_bytes.to_le_bytes());
        }

        let write_big = |out: &mut Vec<u8>, tag: u16, kind: u16, count: u64, val: [u8; 8]| {
            out.extend_from_slice(&tag.to_le_bytes());
            out.extend_from_slice(&kind.to_le_bytes());
            out.extend_from_slice(&count.to_le_bytes());
            out.extend_from_slice(&val);
        };
        let u64b = |v: u64| v.to_le_bytes();
        let bps_inline = [8, 0, 8, 0, 8, 0, 0, 0];

        // IFD0: 75,250 x 48,740 tiled RGB BigTIFF OME-TIFF.
        let ifd0_off = out.len() as u64;
        out[8..16].copy_from_slice(&ifd0_off.to_le_bytes());
        let entries0: [(u16, u16, u64, [u8; 8]); 12] = [
            (256, 4, 1, u64b(w)),
            (257, 4, 1, u64b(h)),
            (258, 3, 3, bps_inline),
            (259, 3, 1, u64b(1)),
            (262, 3, 1, u64b(2)),
            (270, 2, desc_len, u64b(desc_off)),
            (277, 3, 1, u64b(3)),
            (284, 3, 1, u64b(1)),
            (322, 4, 1, u64b(tw)),
            (323, 4, 1, u64b(th)),
            (324, 16, nx * ny, u64b(toff_off)), // LONG8 TileOffsets
            (325, 16, nx * ny, u64b(tcnt_off)), // LONG8 TileByteCounts
        ];
        out.extend_from_slice(&(entries0.len() as u64).to_le_bytes());
        for (tag, kind, count, val) in entries0 {
            write_big(&mut out, tag, kind, count, val);
        }
        let next_link = out.len();
        out.extend_from_slice(&0u64.to_le_bytes());

        // IFD1: tiny 27 x 34 RGB strip image.
        let ifd1_off = out.len() as u64;
        out[next_link..next_link + 8].copy_from_slice(&ifd1_off.to_le_bytes());
        let entries1: [(u16, u16, u64, [u8; 8]); 10] = [
            (256, 4, 1, u64b(27)),
            (257, 4, 1, u64b(34)),
            (258, 3, 3, bps_inline),
            (259, 3, 1, u64b(1)),
            (262, 3, 1, u64b(2)),
            (273, 16, 1, u64b(tiny_off)),
            (277, 3, 1, u64b(3)),
            (278, 4, 1, u64b(34)),
            (279, 16, 1, u64b(tiny_bytes)),
            (284, 3, 1, u64b(1)),
        ];
        out.extend_from_slice(&(entries1.len() as u64).to_le_bytes());
        for (tag, kind, count, val) in entries1 {
            write_big(&mut out, tag, kind, count, val);
        }
        out.extend_from_slice(&0u64.to_le_bytes());

        let dir = tempfile::tempdir().unwrap();
        let path = dir
            .path()
            .join("Visium_HD_Human_Colon_Cancer_tissue_image.btf");
        std::fs::write(&path, &out).unwrap();

        let started = std::time::Instant::now();
        let slide = crate::open(&path).unwrap();
        let info = slide.info();
        assert_eq!(info.levels.len(), 9, "{:?}", info.levels);
        assert_eq!(info.levels[8].width, 294);
        assert_eq!(info.levels[8].height, 191);

        let overview = pollster::block_on(slide.tile(TileKey::new(8, 0, 0))).unwrap();
        let elapsed = started.elapsed();
        assert!(
            elapsed < std::time::Duration::from_secs(5),
            "overview took {elapsed:?}"
        );
        let TileData::Rgba8(px) = &overview.data else {
            panic!("expected RGBA8 tile");
        };
        let at = |x: usize, y: usize| -> [u8; 4] {
            let i = (y * 294 + x) * 4;
            [px[i], px[i + 1], px[i + 2], px[i + 3]]
        };
        assert_eq!(at(50, 40), [210, 50, 50, 255]);
        assert_eq!(at(240, 40), [50, 190, 60, 255]);
        assert_eq!(at(50, 150), [50, 70, 210, 255]);
        assert_eq!(at(240, 150), [215, 175, 45, 255]);
    }

    /// Issue 1162: small uncompressed tiled files (such as single-level
    /// fluorescence scans below `SAMPLED_LEVEL_MIN_BYTES`) must stay on the
    /// exact box average rather than sub-sampling, so small bright features
    /// off the cell centre are never lost.
    #[test]
    fn small_uncompressed_tiled_ome_is_averaged_exactly_not_sampled() {
        let (w, h, tw, th) = (4096u32, 512u32, 512u32, 512u32);
        let nx = w / tw;
        let xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?><OME xmlns="http://www.openmicroscopy.org/Schemas/OME/2016-06"><Image ID="Image:0" Name="Fluo"><Pixels ID="Pixels:0" DimensionOrder="XYZCT" Type="uint16" SizeX="{w}" SizeY="{h}" SizeZ="1" SizeC="1" SizeT="1"><Channel ID="Channel:0:0" Name="DAPI" SamplesPerPixel="1"/><TiffData FirstC="0" FirstT="0" FirstZ="0" IFD="0" PlaneCount="1"/></Pixels></Image></OME>"#
        );

        let mut out = Vec::new();
        out.extend_from_slice(b"II");
        out.extend_from_slice(&42u16.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());

        // One 512x512 u16 tile where every 8x8 cell has a single bright pixel
        // at its corner (0, 0) = 6400 and 0 elsewhere. Exact 8x8 average is 100;
        // centre-2x2 sampling missed it completely and produced 0.
        let tile_off = out.len() as u32;
        let tile_bytes = tw * th * 2;
        for y in 0..th {
            for x in 0..tw {
                let v: u16 = if x % 8 == 0 && y % 8 == 0 { 6400 } else { 0 };
                out.extend_from_slice(&v.to_le_bytes());
            }
        }
        let desc_off = out.len() as u32;
        out.extend_from_slice(xml.as_bytes());
        out.push(0);
        let desc_len = xml.len() as u32 + 1;

        let toff_off = out.len() as u32;
        for _ in 0..nx {
            out.extend_from_slice(&tile_off.to_le_bytes());
        }
        let tcnt_off = out.len() as u32;
        for _ in 0..nx {
            out.extend_from_slice(&tile_bytes.to_le_bytes());
        }

        let ifd_off = out.len() as u32;
        out[4..8].copy_from_slice(&ifd_off.to_le_bytes());
        let entries: [(u16, u16, u32, u32); 12] = [
            (256, 4, 1, w),
            (257, 4, 1, h),
            (258, 3, 1, 16),
            (259, 3, 1, 1),
            (262, 3, 1, 1),
            (270, 2, desc_len, desc_off),
            (277, 3, 1, 1),
            (284, 3, 1, 1),
            (322, 4, 1, tw),
            (323, 4, 1, th),
            (324, 4, nx, toff_off),
            (325, 4, nx, tcnt_off),
        ];
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        for (tag, kind, count, val) in entries {
            out.extend_from_slice(&tag.to_le_bytes());
            out.extend_from_slice(&kind.to_le_bytes());
            out.extend_from_slice(&count.to_le_bytes());
            out.extend_from_slice(&val.to_le_bytes());
        }
        out.extend_from_slice(&0u32.to_le_bytes());

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("small_fluo.ome.tif");
        std::fs::write(&path, &out).unwrap();

        let slide = crate::open(&path).unwrap();
        assert_eq!(slide.info().levels.len(), 4);
        let tile = pollster::block_on(slide.tile(TileKey::new(3, 0, 0))).unwrap();
        let TileData::Channels { planes, .. } = &tile.data else {
            panic!("expected Channels tile");
        };
        assert_eq!(planes.len(), 1);
        let px: Vec<u16> = planes[0]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .collect();
        assert_eq!(px.len(), 512 * 64);
        assert!(
            px.iter().all(|&v| v == 100),
            "expected exact box average 100 everywhere, saw min={} max={}",
            px.iter().copied().min().unwrap_or(0),
            px.iter().copied().max().unwrap_or(0),
        );
    }

    /// Issue 1162: large uncompressed tiled BigTIFFs (> `SAMPLED_LEVEL_MIN_BYTES`)
    /// use stratified sampling so zoomed-out views at 1:16 and 1:32 stay close
    /// to a true box average without speckling, while 1:256 stays fast.
    #[test]
    fn large_uncompressed_tiled_bigtiff_stratified_sampling_is_smooth_and_fast() {
        let (w, h, tw, th) = (75_250u64, 48_740u64, 512u64, 512u64);
        let (nx, ny) = (w.div_ceil(tw), h.div_ceil(th));
        let xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?><OME xmlns="http://www.openmicroscopy.org/Schemas/OME/2016-06"><Image ID="Image:0" Name="H&amp;E"><Pixels ID="Pixels:0" DimensionOrder="XYZCT" Type="uint8" SizeX="{w}" SizeY="{h}" SizeZ="1" SizeC="3" SizeT="1" Interleaved="true" PhysicalSizeX="0.2738" PhysicalSizeXUnit="µm"><Channel ID="Channel:0:0" SamplesPerPixel="3"/><TiffData FirstC="0" FirstT="0" FirstZ="0" IFD="0" PlaneCount="1"/></Pixels></Image></OME>"#
        );

        // Synthetic H&E-like 512x512 tile: pink stroma with ~20px dark purple
        // nuclei and scanner grain.
        let mut tile_rgb = vec![0u8; (tw * th * 3) as usize];
        let mut seed = 0x1234_5678_9abc_def0u64;
        let mut next_u64 = || {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            seed
        };
        let mut nuclei = Vec::new();
        for _ in 0..750 {
            let cx = (next_u64() % tw) as i32;
            let cy = (next_u64() % th) as i32;
            let r = 8 + (next_u64() % 7) as i32;
            nuclei.push((cx, cy, r * r));
        }
        for y in 0..th as i32 {
            for x in 0..tw as i32 {
                let in_nucleus = nuclei
                    .iter()
                    .any(|&(cx, cy, r2)| (x - cx) * (x - cx) + (y - cy) * (y - cy) <= r2);
                let base = if in_nucleus {
                    [85i32, 55, 130]
                } else {
                    [235, 180, 205]
                };
                let idx = ((y as u64 * tw + x as u64) * 3) as usize;
                for c in 0..3 {
                    let jitter = ((next_u64() >> 56) as i32 % 17) - 8;
                    tile_rgb[idx + c] = (base[c] + jitter).clamp(0, 255) as u8;
                }
            }
        }

        // Write a BigTIFF where every tile points at `tile_rgb`.
        let mut out = Vec::new();
        out.extend_from_slice(b"II");
        out.extend_from_slice(&43u16.to_le_bytes());
        out.extend_from_slice(&8u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u64.to_le_bytes());

        let tile_off = out.len() as u64;
        let tile_bytes = tile_rgb.len() as u64;
        out.extend_from_slice(&tile_rgb);

        let desc_off = out.len() as u64;
        out.extend_from_slice(xml.as_bytes());
        out.push(0);
        let desc_len = xml.len() as u64 + 1;

        let toff_off = out.len() as u64;
        for _ in 0..(nx * ny) {
            out.extend_from_slice(&tile_off.to_le_bytes());
        }
        let tcnt_off = out.len() as u64;
        for _ in 0..(nx * ny) {
            out.extend_from_slice(&tile_bytes.to_le_bytes());
        }

        let u64b = |v: u64| v.to_le_bytes();
        let bps_inline = [8, 0, 8, 0, 8, 0, 0, 0];
        let ifd_off = out.len() as u64;
        out[8..16].copy_from_slice(&ifd_off.to_le_bytes());
        let entries: [(u16, u16, u64, [u8; 8]); 12] = [
            (256, 4, 1, u64b(w)),
            (257, 4, 1, u64b(h)),
            (258, 3, 3, bps_inline),
            (259, 3, 1, u64b(1)),
            (262, 3, 1, u64b(2)),
            (270, 2, desc_len, u64b(desc_off)),
            (277, 3, 1, u64b(3)),
            (284, 3, 1, u64b(1)),
            (322, 4, 1, u64b(tw)),
            (323, 4, 1, u64b(th)),
            (324, 16, nx * ny, u64b(toff_off)),
            (325, 16, nx * ny, u64b(tcnt_off)),
        ];
        out.extend_from_slice(&(entries.len() as u64).to_le_bytes());
        for (tag, kind, count, val) in entries {
            out.extend_from_slice(&tag.to_le_bytes());
            out.extend_from_slice(&kind.to_le_bytes());
            out.extend_from_slice(&count.to_le_bytes());
            out.extend_from_slice(&val);
        }
        out.extend_from_slice(&0u64.to_le_bytes());

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("large_textured_he.btf");
        std::fs::write(&path, &out).unwrap();

        let slide = crate::open(&path).unwrap();

        let neighbor_diff = |img: &[f64], side: usize| -> f64 {
            let mut sum = 0.0;
            let mut count = 0usize;
            for y in 0..side {
                for x in 0..side {
                    let i = (y * side + x) * 3;
                    if x + 1 < side {
                        let j = (y * side + x + 1) * 3;
                        for c in 0..3 {
                            sum += (img[i + c] - img[j + c]).abs();
                        }
                        count += 3;
                    }
                    if y + 1 < side {
                        let j = ((y + 1) * side + x) * 3;
                        for c in 0..3 {
                            sum += (img[i + c] - img[j + c]).abs();
                        }
                        count += 3;
                    }
                }
            }
            sum / count as f64
        };

        for (level, scale) in [(4u32, 16usize), (5u32, 32usize)] {
            let side = tw as usize / scale;
            let mut true_avg = vec![0.0f64; side * side * 3];
            for by in 0..side {
                for bx in 0..side {
                    let mut acc = [0.0f64; 3];
                    for dy in 0..scale {
                        for dx in 0..scale {
                            let idx = ((by * scale + dy) * tw as usize + bx * scale + dx) * 3;
                            for c in 0..3 {
                                acc[c] += f64::from(tile_rgb[idx + c]);
                            }
                        }
                    }
                    let inv = 1.0 / (scale * scale) as f64;
                    let dst = (by * side + bx) * 3;
                    for c in 0..3 {
                        true_avg[dst + c] = acc[c] * inv;
                    }
                }
            }

            let tile = pollster::block_on(slide.tile(TileKey::new(level, 0, 0))).unwrap();
            let TileData::Rgba8(px) = &tile.data else {
                panic!("expected RGBA8 tile");
            };
            let mut got = vec![0.0f64; side * side * 3];
            let mut mae = 0.0;
            for by in 0..side {
                for bx in 0..side {
                    let src = (by * tile.width as usize + bx) * 4;
                    let dst = (by * side + bx) * 3;
                    for c in 0..3 {
                        got[dst + c] = f64::from(px[src + c]);
                        mae += (got[dst + c] - true_avg[dst + c]).abs();
                    }
                }
            }
            mae /= (side * side * 3) as f64;
            let true_nd = neighbor_diff(&true_avg, side);
            let got_nd = neighbor_diff(&got, side);
            assert!(
                mae < 5.0,
                "scale 1:{scale}: MAE {mae:.2} vs true average is too high"
            );
            assert!(
                got_nd < true_nd * 1.15,
                "scale 1:{scale}: neighbor diff {got_nd:.2} vs true {true_nd:.2} is too speckled"
            );
        }

        // Whole-slide 1:256 overview stays fast.
        let started = std::time::Instant::now();
        let overview = pollster::block_on(slide.tile(TileKey::new(8, 0, 0))).unwrap();
        assert!(
            started.elapsed() < std::time::Duration::from_secs(5),
            "1:256 overview took {:?}",
            started.elapsed()
        );
        assert_eq!((overview.width, overview.height), (294, 191));
    }
}
