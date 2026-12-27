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
//! * 8-bit RGB as [`Channels::Rgb`] and RGBA tiles; everything else as
//!   [`Channels::Multi`] with one plane per channel. 8, 16 and 32-bit unsigned
//!   and 32-bit float samples keep their type; signed integers and 64-bit
//!   floats are converted to 32-bit float.
//!
//! A set of several files, each with some of the channels (10x Genomics'
//! Xenium writes one per stain), opens whole from any of them: the others
//! are read from the same folder.
//!
//! Not supported yet: old-style JPEG compression, and picking another Z, T
//! or image.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use patina_core::{
    ChannelInfo, Channels, LevelInfo, LruCache, PatinaError, PixelType, Result, SlideInfo, Tile,
    TileData, TileKey, TileSource, Weigh,
};

use crate::source::ByteSource;
use crate::tiff::{Image, NdpiImage, SampleKind, Tiff};
use crate::wsi::TILE_SIZE;

/// Decoded compressed chunks kept for neighbouring tiles. Strips span the
/// full image width, so one strip serves a whole row of tiles.
const CHUNK_CACHE_BYTES: usize = 256 << 20;
/// Tiles of the averaged levels.
const VIRTUAL_CACHE_BYTES: usize = 256 << 20;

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
    kind: SampleKind,
    out_type: PixelType,
    planes: Vec<PlaneRef>,
    /// Images per channel and stored level; parsed on first use.
    images: Vec<Vec<Mutex<Option<Arc<Image>>>>>,
    /// Number of levels stored in the file; the rest are averaged.
    stored_levels: usize,
    /// A plain pyramidal TIFF (no OME-XML): the IFDs of levels 1 and up,
    /// in the main chain rather than in SubIFDs. Their images may be
    /// padded to whole tiles.
    chain_levels: Option<Vec<u64>>,
    /// A Hamamatsu NDPI file: see [`Tiff::ndpi_level`].
    ndpi: bool,
    level0_tiled: bool,
    level0_jp2k: bool,
    /// Associated image name to the IFD offset of its first plane.
    associated: HashMap<String, u64>,
    /// By file, IFD offset and chunk.
    chunks: Mutex<LruCache<(usize, u64, usize), Bytes>>,
    virtual_tiles: Mutex<LruCache<(TileKey, usize), Bytes>>,
}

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
        let (ome, associated_idx, chain) =
            match tiff.description(first)?.filter(|d| d.contains("<OME")) {
                Some(xml) => {
                    let (ome, assoc) = parse_ome(&xml, &file_name)?;
                    (ome, assoc, None)
                }
                None => plain_pyramid(&tiff, &ifds, &file_name)?,
            };
        let chain_levels = chain
            .as_ref()
            .map(|c: &Vec<(u64, f64)>| c.iter().map(|l| l.0).collect::<Vec<u64>>());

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
                    let (name, color) = match (spp, s) {
                        (3, 0) => ("Red".to_string(), [255, 0, 0]),
                        (3, 1) => ("Green".to_string(), [0, 255, 0]),
                        (3, 2) => ("Blue".to_string(), [0, 0, 255]),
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
        let channels = if rgb {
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
                    (false, Some(_)) => "TIFF",
                    (false, None) => "OME-TIFF",
                }
                .into(),
            ),
            associated: associated_names,
            channels,
        };
        Ok(Self {
            level0_tiled: base0.tiled,
            level0_jp2k: base0.compression == 34712,
            files,
            info,
            rgb,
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
        self.chain_levels.as_deref()
    }

    /// 8-bit RGB stored in tiles: a layout wsi-rs reads well, so
    /// [`crate::open`] prefers it there, except in the JPEG 2000 that OME
    /// writers use, which it opens and then can't decode.
    pub fn is_tiled_rgb(&self) -> bool {
        self.rgb && self.level0_tiled && !self.level0_jp2k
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
            level_image(tiff, self.ndpi, chain[level - 1])?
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
                            self.chunks
                                .lock()
                                .map_err(|_| bad("lock poisoned"))?
                                .insert(key, d.clone());
                            d
                        }
                    };
                    copy_rows(&data.0, top, &mut out);
                }
            }
        }
        Ok(out)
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
            let img = self.image(channel, level)?;
            let p = self.planes[channel];
            let (w, h) = (u64::from(w), u64::from(h));
            if self.rgb && img.planar_config == 2 {
                // RGB stored as three separate sample planes: interleave.
                let parts = (0..3)
                    .map(|s| self.read_region(p.file, &img, s, 1, x, y, w, h))
                    .collect::<Result<Vec<_>>>()?;
                let mut out = Vec::with_capacity(parts[0].len() * 3);
                for i in 0..parts[0].len() {
                    out.extend([parts[0][i], parts[1][i], parts[2][i]]);
                }
                return Ok(Arc::new(out));
            }
            return Ok(Arc::new(self.read_region(
                p.file,
                &img,
                p.sample,
                self.samples(),
                x,
                y,
                w,
                h,
            )?));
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
                    src[d..d + cw as usize * px]
                        .copy_from_slice(&data[r * cw as usize * px..(r + 1) * cw as usize * px]);
                }
            }
        }
        let out = Arc::new(downsample2(
            &src,
            bw as usize,
            bh as usize,
            w as usize,
            h as usize,
            ns,
            self.kind,
        ));
        self.virtual_tiles
            .lock()
            .map_err(|_| bad("lock poisoned"))?
            .insert(ck, Bytes(out.clone()));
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
        d.root_element().attribute("UUID") == Some(other.uuid.as_str())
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
fn plain_pyramid(
    tiff: &Tiff,
    ifds: &[u64],
    file_name: &str,
) -> Result<(OmeImage, Vec<(String, usize)>, Option<Vec<(u64, f64)>>)> {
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
    let mut parsed = Vec::new();
    // IFDs used by images before this one, for files without TiffData.
    let mut ifd_base = 0usize;
    for img in &images {
        let p = parse_image(*img, file_name, ifd_base)?;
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

/// Parse one `Image`. Returns `None` if none of its Z=0, T=0 planes is in
/// this file or one is missing, and the number of planes it has (for files without TiffData).
fn parse_image(
    image: roxmltree::Node,
    file_name: &str,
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
                (!name.eq_ignore_ascii_case(file_name)).then(|| SetFile {
                    name,
                    uuid: u.text().unwrap_or_default().trim().to_owned(),
                })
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

    let mut ifd_index = Vec::with_capacity(eff_c);
    let mut elsewhere = Vec::with_capacity(eff_c);
    for c in 0..eff_c {
        match map.remove(&plane_index(c, 0, 0)) {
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

    let channels = (0..eff_c)
        .map(|c| {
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
}
