//! A small TIFF reader: enough of the format to read OME-TIFF planes.
//!
//! It reads classic and BigTIFF headers in either byte order, walks the IFD
//! chain and SubIFDs, and decodes strips or tiles stored uncompressed or with
//! LZW, Deflate, PackBits, JPEG or Zstandard, with or without a horizontal
//! predictor. Decoded chunks come back with samples in little-endian order,
//! whatever the file's byte order.
//!
//! wsi-rs reads tiled OME-TIFF already. This exists for the files it rejects:
//! striped (untiled) planes from older Bio-Formats exports, microscope
//! acquisition software and MCMICRO's raw CyCIF cycles.

use std::collections::HashMap;
use std::io::Read;
use std::path::Path;
use std::sync::Arc;

use patina_core::{PatinaError, Result};

use crate::source::{ByteSource, FileSource};

fn bad(msg: impl Into<String>) -> PatinaError {
    PatinaError::Backend(format!("TIFF: {}", msg.into()))
}

fn unsupported(msg: impl Into<String>) -> PatinaError {
    PatinaError::Unsupported(format!("TIFF: {}", msg.into()))
}

// Tags this reader uses.
const IMAGE_WIDTH: u16 = 256;
const IMAGE_LENGTH: u16 = 257;
const BITS_PER_SAMPLE: u16 = 258;
const COMPRESSION: u16 = 259;
const IMAGE_DESCRIPTION: u16 = 270;
const STRIP_OFFSETS: u16 = 273;
const SAMPLES_PER_PIXEL: u16 = 277;
const ROWS_PER_STRIP: u16 = 278;
const STRIP_BYTE_COUNTS: u16 = 279;
const PLANAR_CONFIG: u16 = 284;
const PREDICTOR: u16 = 317;
const TILE_WIDTH: u16 = 322;
const TILE_LENGTH: u16 = 323;
const TILE_OFFSETS: u16 = 324;
const TILE_BYTE_COUNTS: u16 = 325;
const SUB_IFDS: u16 = 330;
const X_RESOLUTION: u16 = 282;
const RESOLUTION_UNIT: u16 = 296;
const SAMPLE_FORMAT: u16 = 339;
const JPEG_TABLES: u16 = 347;

/// Upper bound on one decoded strip or tile. A plane stored as a single
/// compressed strip is decoded whole, so a huge one is refused rather than
/// exhausting memory.
const MAX_CHUNK_BYTES: u64 = 1 << 30;

/// Largest tag value [`Tiff::dump`] reads (bigger ones are listed, not read).
const MAX_RAW_TAG: u64 = 64 << 20;
/// Numeric arrays longer than this (tile offsets) are listed, not read.
const MAX_RAW_NUMBERS: u64 = 64;

/// One IFD entry as [`Tiff::dump`] lists it.
#[derive(Debug, Clone)]
pub struct RawTag {
    /// Where the IFD sits: `ifd[2]`, `ifd[0]/sub[1]`, `ifd[0]/exif[0]`.
    pub ifd: String,
    pub tag: u16,
    /// The TIFF field type (2 is ASCII, 7 UNDEFINED, and so on).
    pub typ: u16,
    pub count: u64,
    pub value: RawValue,
}

/// A raw tag value.
#[derive(Debug, Clone)]
pub enum RawValue {
    /// ASCII, split at NULs into its strings.
    Text(Vec<String>),
    /// BYTE, SBYTE or UNDEFINED.
    Bytes(Vec<u8>),
    /// Every numeric type, as f64.
    Numbers(Vec<f64>),
    /// Too large, or of a type this reader does not know.
    Skipped,
}

/// The strings in an ASCII value: split at NULs, empty ones dropped.
fn ascii_values(b: &[u8]) -> Vec<String> {
    b.split(|&c| c == 0)
        .filter(|s| !s.is_empty())
        .map(|s| String::from_utf8_lossy(s).into_owned())
        .collect()
}

/// The value of one IFD entry. Integers of every width are widened to u64.
#[derive(Debug, Clone)]
enum Value {
    Ints(Vec<u64>),
    Bytes(Vec<u8>),
    Floats(Vec<f64>),
}

/// How a sample is stored, after decoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SampleKind {
    U8,
    U16,
    U32,
    I8,
    I16,
    I32,
    F32,
    F64,
}

impl SampleKind {
    pub fn bytes(self) -> usize {
        match self {
            SampleKind::U8 | SampleKind::I8 => 1,
            SampleKind::U16 | SampleKind::I16 => 2,
            SampleKind::U32 | SampleKind::I32 | SampleKind::F32 => 4,
            SampleKind::F64 => 8,
        }
    }
}

/// One image (IFD): its layout and where its chunks are.
#[derive(Debug, Clone)]
pub struct Image {
    /// File offset of the IFD; identifies the image in caches.
    pub ifd_offset: u64,
    pub width: u64,
    pub height: u64,
    pub samples_per_pixel: u16,
    pub sample: SampleKind,
    pub compression: u16,
    pub predictor: u16,
    /// 1: samples interleaved in one chunk. 2: one chunk set per sample.
    pub planar_config: u16,
    /// Chunk size: the tile size, or `width` x rows-per-strip for strips.
    pub chunk_width: u64,
    pub chunk_height: u64,
    pub tiled: bool,
    pub offsets: Vec<u64>,
    pub byte_counts: Vec<u64>,
    pub jpeg_tables: Option<Vec<u8>>,
    pub sub_ifds: Vec<u64>,
}

impl Image {
    pub fn chunks_across(&self) -> u64 {
        self.width.div_ceil(self.chunk_width)
    }

    pub fn chunks_down(&self) -> u64 {
        self.height.div_ceil(self.chunk_height)
    }

    /// Samples held per pixel in one chunk.
    pub fn chunk_samples(&self) -> usize {
        if self.planar_config == 2 {
            1
        } else {
            usize::from(self.samples_per_pixel)
        }
    }

    /// Index into `offsets` of the chunk at (`cx`, `cy`) for `sample` (only
    /// meaningful with planar config 2).
    pub fn chunk_index(&self, cx: u64, cy: u64, sample: u16) -> usize {
        let per_plane = self.chunks_across() * self.chunks_down();
        let s = if self.planar_config == 2 {
            u64::from(sample)
        } else {
            0
        };
        (s * per_plane + cy * self.chunks_across() + cx) as usize
    }

    /// Pixel rows in chunk row `cy`. Strips at the bottom may be short;
    /// tiles are always full size, padded past the image edge.
    pub fn rows_in_chunk(&self, cy: u64) -> u64 {
        if self.tiled {
            self.chunk_height
        } else {
            self.chunk_height.min(self.height - cy * self.chunk_height)
        }
    }

    /// Bytes per pixel row of a chunk, as stored.
    pub fn chunk_row_bytes(&self) -> usize {
        self.chunk_width as usize * self.chunk_samples() * self.sample.bytes()
    }
}

/// An open TIFF file. Reads are positioned, so one handle serves many
/// threads. The bytes come from a [`ByteSource`]: a local file, or a URL
/// read with range requests.
pub struct Tiff {
    src: Arc<dyn ByteSource>,
    little_endian: bool,
    big_tiff: bool,
    first_ifd: u64,
    len: u64,
}

impl Tiff {
    pub fn open(path: &Path) -> Result<Self> {
        Self::from_source(Arc::new(FileSource::open(path)?))
    }

    /// Read a TIFF from any byte source.
    pub fn from_source(src: Arc<dyn ByteSource>) -> Result<Self> {
        let len = src.len();
        if len < 8 {
            return Err(bad("file too short"));
        }
        let n = len.min(16) as usize;
        let head = src.read_at(0, n)?;
        let little_endian = match &head[..2] {
            b"II" => true,
            b"MM" => false,
            _ => return Err(bad("not a TIFF file")),
        };
        let u16_at = |b: &[u8]| {
            if little_endian {
                u16::from_le_bytes([b[0], b[1]])
            } else {
                u16::from_be_bytes([b[0], b[1]])
            }
        };
        let (big_tiff, first_ifd) = match u16_at(&head[2..4]) {
            42 => (false, u64::from(read_u32(&head[4..8], little_endian))),
            43 if n >= 16 => (true, read_u64(&head[8..16], little_endian)),
            _ => return Err(bad("not a TIFF file")),
        };
        Ok(Self {
            src,
            little_endian,
            big_tiff,
            first_ifd,
            len,
        })
    }

    /// Offset of the first IFD.
    pub fn first_ifd(&self) -> u64 {
        self.first_ifd
    }

    pub fn little_endian(&self) -> bool {
        self.little_endian
    }

    /// Read `len` bytes at `offset`.
    pub fn read_at(&self, offset: u64, len: usize) -> Result<Vec<u8>> {
        if offset.saturating_add(len as u64) > self.len {
            return Err(bad(format!(
                "read of {len} bytes at {offset} is past the end of the file"
            )));
        }
        self.src.read_at(offset, len)
    }

    /// The byte source: its name and location.
    pub fn source(&self) -> &Arc<dyn ByteSource> {
        &self.src
    }

    /// Offsets of every IFD in the main chain, in order.
    pub fn ifd_offsets(&self) -> Result<Vec<u64>> {
        let mut out = Vec::new();
        let mut off = self.first_ifd;
        let (count_len, entry_len, ptr_len) = self.ifd_sizes();
        while off != 0 {
            if out.len() > 1_000_000 || out.contains(&off) {
                return Err(bad("IFD chain loops"));
            }
            out.push(off);
            let n = self.read_count(off)?;
            let next = self.read_at(off + count_len + n * entry_len, ptr_len as usize)?;
            off = self.ptr(&next);
        }
        Ok(out)
    }

    fn ifd_sizes(&self) -> (u64, u64, u64) {
        if self.big_tiff {
            (8, 20, 8)
        } else {
            (2, 12, 4)
        }
    }

    fn read_count(&self, off: u64) -> Result<u64> {
        let (count_len, ..) = self.ifd_sizes();
        let b = self.read_at(off, count_len as usize)?;
        Ok(if self.big_tiff {
            read_u64(&b, self.little_endian)
        } else {
            u64::from(read_u16(&b, self.little_endian))
        })
    }

    fn ptr(&self, b: &[u8]) -> u64 {
        if self.big_tiff {
            read_u64(b, self.little_endian)
        } else {
            u64::from(read_u32(b, self.little_endian))
        }
    }

    fn read_tags(&self, off: u64) -> Result<HashMap<u16, Value>> {
        let (count_len, entry_len, _) = self.ifd_sizes();
        let n = self.read_count(off)?;
        if n > 10_000 {
            return Err(bad(format!("IFD at {off} has {n} entries")));
        }
        let raw = self.read_at(off + count_len, (n * entry_len) as usize)?;
        let le = self.little_endian;
        let mut tags = HashMap::new();
        for e in raw.chunks_exact(entry_len as usize) {
            let tag = read_u16(&e[0..2], le);
            let typ = read_u16(&e[2..4], le);
            let (count, inline) = if self.big_tiff {
                (read_u64(&e[4..12], le), &e[12..20])
            } else {
                (u64::from(read_u32(&e[4..8], le)), &e[8..12])
            };
            let size: u64 = match typ {
                1 | 2 | 6 | 7 => 1,
                3 | 8 => 2,
                4 | 9 | 11 | 13 => 4,
                5 | 10 | 12 | 16 | 17 | 18 => 8,
                _ => continue, // unknown type: skip the entry
            };
            let total = size.saturating_mul(count);
            if total > self.len {
                return Err(bad(format!("tag {tag} is larger than the file")));
            }
            let data = if total <= inline.len() as u64 {
                inline[..total as usize].to_vec()
            } else {
                self.read_at(self.ptr(inline), total as usize)?
            };
            let value = match typ {
                1 | 2 | 6 | 7 => Value::Bytes(data),
                3 | 8 => Value::Ints(
                    data.as_chunks::<2>()
                        .0
                        .iter()
                        .map(|b| u64::from(read_u16(b, le)))
                        .collect(),
                ),
                4 | 9 | 13 => Value::Ints(
                    data.as_chunks::<4>()
                        .0
                        .iter()
                        .map(|b| u64::from(read_u32(b, le)))
                        .collect(),
                ),
                16..=18 => Value::Ints(
                    data.as_chunks::<8>()
                        .0
                        .iter()
                        .map(|b| read_u64(b, le))
                        .collect(),
                ),
                5 => Value::Floats(
                    data.as_chunks::<8>()
                        .0
                        .iter()
                        .map(|b| {
                            let d = read_u32(&b[4..], le);
                            if d == 0 {
                                0.0
                            } else {
                                f64::from(read_u32(&b[..4], le)) / f64::from(d)
                            }
                        })
                        .collect(),
                ),
                _ => continue, // other rationals and floats: not needed
            };
            tags.insert(tag, value);
        }
        Ok(tags)
    }

    /// Every entry of every IFD in the file, raw, for metadata scans (the PHI
    /// check): the main chain, SubIFDs, and the EXIF, GPS and interoperability
    /// IFDs they point to. Unlike [`Tiff::image`] this keeps private tags and
    /// every value type. Long numeric arrays (tile offsets and the like) keep
    /// their count but not their values.
    pub fn dump(&self) -> Result<Vec<RawTag>> {
        let mut out = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut todo: Vec<(String, u64)> = self
            .ifd_offsets()?
            .into_iter()
            .enumerate()
            .map(|(i, off)| (format!("ifd[{i}]"), off))
            .collect();
        todo.reverse();
        while let Some((name, off)) = todo.pop() {
            if !seen.insert(off) || seen.len() > 100_000 {
                continue;
            }
            let entries = self.raw_entries(off)?;
            let mut nested = Vec::new();
            for e in &entries {
                let kind = match e.tag {
                    SUB_IFDS => "sub",
                    34665 => "exif",
                    34853 => "gps",
                    40965 => "interop",
                    _ => continue,
                };
                if let RawValue::Numbers(v) = &e.value {
                    for (i, &o) in v.iter().enumerate() {
                        if o > 0.0 && (o as u64) < self.len {
                            nested.push((format!("{name}/{kind}[{i}]"), o as u64));
                        }
                    }
                }
            }
            out.extend(entries.into_iter().map(|mut e| {
                e.ifd.clone_from(&name);
                e
            }));
            todo.extend(nested.into_iter().rev());
        }
        Ok(out)
    }

    fn raw_entries(&self, off: u64) -> Result<Vec<RawTag>> {
        let (count_len, entry_len, _) = self.ifd_sizes();
        let n = self.read_count(off)?;
        if n > 10_000 {
            return Err(bad(format!("IFD at {off} has {n} entries")));
        }
        let raw = self.read_at(off + count_len, (n * entry_len) as usize)?;
        let le = self.little_endian;
        let mut out = Vec::new();
        for e in raw.chunks_exact(entry_len as usize) {
            let tag = read_u16(&e[0..2], le);
            let typ = read_u16(&e[2..4], le);
            let (count, inline) = if self.big_tiff {
                (read_u64(&e[4..12], le), &e[12..20])
            } else {
                (u64::from(read_u32(&e[4..8], le)), &e[8..12])
            };
            let size: u64 = match typ {
                1 | 2 | 6 | 7 => 1,
                3 | 8 => 2,
                4 | 9 | 11 | 13 => 4,
                5 | 10 | 12 | 16 | 17 | 18 => 8,
                _ => {
                    out.push(RawTag {
                        ifd: String::new(),
                        tag,
                        typ,
                        count,
                        value: RawValue::Skipped,
                    });
                    continue;
                }
            };
            let total = size.saturating_mul(count);
            let numeric = !matches!(typ, 1 | 2 | 6 | 7);
            if total > self.len || total > MAX_RAW_TAG || (numeric && count > MAX_RAW_NUMBERS) {
                out.push(RawTag {
                    ifd: String::new(),
                    tag,
                    typ,
                    count,
                    value: RawValue::Skipped,
                });
                continue;
            }
            let data = if total <= inline.len() as u64 {
                inline[..total as usize].to_vec()
            } else {
                self.read_at(self.ptr(inline), total as usize)?
            };
            let value = match typ {
                2 => RawValue::Text(ascii_values(&data)),
                1 | 6 | 7 => RawValue::Bytes(data),
                3 | 8 => RawValue::Numbers(
                    data.as_chunks::<2>()
                        .0
                        .iter()
                        .map(|b| {
                            let v = read_u16(b, le);
                            if typ == 8 {
                                f64::from(v as i16)
                            } else {
                                f64::from(v)
                            }
                        })
                        .collect(),
                ),
                4 | 9 | 13 => RawValue::Numbers(
                    data.as_chunks::<4>()
                        .0
                        .iter()
                        .map(|b| {
                            let v = read_u32(b, le);
                            if typ == 9 {
                                f64::from(v as i32)
                            } else {
                                f64::from(v)
                            }
                        })
                        .collect(),
                ),
                11 => RawValue::Numbers(
                    data.as_chunks::<4>()
                        .0
                        .iter()
                        .map(|b| f64::from(f32::from_bits(read_u32(b, le))))
                        .collect(),
                ),
                12 => RawValue::Numbers(
                    data.as_chunks::<8>()
                        .0
                        .iter()
                        .map(|b| f64::from_bits(read_u64(b, le)))
                        .collect(),
                ),
                16..=18 => RawValue::Numbers(
                    data.as_chunks::<8>()
                        .0
                        .iter()
                        .map(|b| {
                            let v = read_u64(b, le);
                            if typ == 17 { v as i64 as f64 } else { v as f64 }
                        })
                        .collect(),
                ),
                _ => RawValue::Numbers(
                    data.as_chunks::<8>()
                        .0
                        .iter()
                        .map(|b| {
                            let (n, d) = (read_u32(&b[..4], le), read_u32(&b[4..], le));
                            let (n, d) = if typ == 10 {
                                (f64::from(n as i32), f64::from(d as i32))
                            } else {
                                (f64::from(n), f64::from(d))
                            };
                            if d == 0.0 { 0.0 } else { n / d }
                        })
                        .collect(),
                ),
            };
            out.push(RawTag {
                ifd: String::new(),
                tag,
                typ,
                count,
                value,
            });
        }
        Ok(out)
    }

    /// The ImageDescription of the IFD at `off`, if any.
    pub fn description(&self, off: u64) -> Result<Option<String>> {
        Ok(match self.read_tags(off)?.remove(&IMAGE_DESCRIPTION) {
            Some(Value::Bytes(b)) => {
                let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
                Some(String::from_utf8_lossy(&b[..end]).into_owned())
            }
            _ => None,
        })
    }

    /// Microns per pixel from XResolution and ResolutionUnit, when they
    /// give a plausible pixel size.
    pub fn mpp(&self, off: u64) -> Result<Option<f64>> {
        let tags = self.read_tags(off)?;
        let unit_um = match tags.get(&RESOLUTION_UNIT) {
            Some(Value::Ints(v)) if v.first() == Some(&3) => 10_000.0,
            Some(Value::Ints(v)) if v.first() == Some(&1) => return Ok(None),
            _ => 25_400.0, // inches, the default
        };
        Ok(match tags.get(&X_RESOLUTION) {
            Some(Value::Floats(v)) => v
                .first()
                .filter(|&&r| r > 0.0)
                .map(|r| unit_um / r)
                .filter(|m| (0.01..=100.0).contains(m)),
            _ => None,
        })
    }

    /// Parse the IFD at `off` as an image.
    pub fn image(&self, off: u64) -> Result<Image> {
        let tags = self.read_tags(off)?;
        let int = |t: u16| -> Option<u64> {
            match tags.get(&t) {
                Some(Value::Ints(v)) => v.first().copied(),
                _ => None,
            }
        };
        let ints = |t: u16| -> Vec<u64> {
            match tags.get(&t) {
                Some(Value::Ints(v)) => v.clone(),
                _ => Vec::new(),
            }
        };
        let width = int(IMAGE_WIDTH).ok_or_else(|| bad("no ImageWidth"))?;
        let height = int(IMAGE_LENGTH).ok_or_else(|| bad("no ImageLength"))?;
        let samples_per_pixel = int(SAMPLES_PER_PIXEL).unwrap_or(1) as u16;
        let bits = int(BITS_PER_SAMPLE).unwrap_or(1);
        if ints(BITS_PER_SAMPLE).iter().any(|&b| b != bits) {
            return Err(unsupported("samples of different bit depths"));
        }
        let format = int(SAMPLE_FORMAT).unwrap_or(1);
        let sample = match (format, bits) {
            (1, 8) => SampleKind::U8,
            (1, 16) => SampleKind::U16,
            (1, 32) => SampleKind::U32,
            (2, 8) => SampleKind::I8,
            (2, 16) => SampleKind::I16,
            (2, 32) => SampleKind::I32,
            (3, 32) => SampleKind::F32,
            (3, 64) => SampleKind::F64,
            _ => {
                return Err(unsupported(format!(
                    "{bits}-bit samples of format {format}"
                )));
            }
        };
        let tiled = tags.contains_key(&TILE_OFFSETS);
        let (chunk_width, chunk_height, offsets, byte_counts) = if tiled {
            (
                int(TILE_WIDTH).ok_or_else(|| bad("no TileWidth"))?,
                int(TILE_LENGTH).ok_or_else(|| bad("no TileLength"))?,
                ints(TILE_OFFSETS),
                ints(TILE_BYTE_COUNTS),
            )
        } else {
            let rows = int(ROWS_PER_STRIP)
                .unwrap_or(height)
                .clamp(1, height.max(1));
            (width, rows, ints(STRIP_OFFSETS), ints(STRIP_BYTE_COUNTS))
        };
        if width == 0 || height == 0 || chunk_width == 0 || chunk_height == 0 {
            return Err(bad("empty image"));
        }
        let mut img = Image {
            ifd_offset: off,
            width,
            height,
            samples_per_pixel,
            sample,
            compression: int(COMPRESSION).unwrap_or(1) as u16,
            predictor: int(PREDICTOR).unwrap_or(1) as u16,
            planar_config: int(PLANAR_CONFIG).unwrap_or(1) as u16,
            chunk_width,
            chunk_height,
            tiled,
            offsets,
            byte_counts,
            jpeg_tables: match tags.get(&JPEG_TABLES) {
                Some(Value::Bytes(b)) => Some(b.clone()),
                _ => None,
            },
            sub_ifds: ints(SUB_IFDS),
        };
        if img.samples_per_pixel == 1 {
            img.planar_config = 1;
        }
        let planes = if img.planar_config == 2 {
            u64::from(img.samples_per_pixel)
        } else {
            1
        };
        let need = (img.chunks_across() * img.chunks_down() * planes) as usize;
        if img.offsets.len() < need || img.byte_counts.len() < need {
            return Err(bad(format!(
                "image at {off} lists {} chunks, needs {need}",
                img.offsets.len().min(img.byte_counts.len())
            )));
        }
        Ok(img)
    }

    /// Read and decode one chunk. The result holds `rows_in_chunk(cy)` rows
    /// of `chunk_row_bytes()` each, samples little-endian.
    pub fn read_chunk(&self, img: &Image, cx: u64, cy: u64, sample: u16) -> Result<Vec<u8>> {
        let i = img.chunk_index(cx, cy, sample);
        let (off, len) = (img.offsets[i], img.byte_counts[i]);
        let row_bytes = img.chunk_row_bytes();
        let want = img.rows_in_chunk(cy) as usize * row_bytes;
        if want as u64 > MAX_CHUNK_BYTES {
            return Err(unsupported(format!(
                "a {} MB strip; planes stored as one huge compressed strip are not supported",
                want >> 20
            )));
        }
        if len == 0 {
            // Sparse file: a chunk that was never written reads as zeros.
            return Ok(vec![0; want]);
        }
        let raw = self.read_at(off, len as usize)?;
        let mut out = match img.compression {
            1 => raw,
            5 => {
                let mut out = Vec::with_capacity(want);
                let mut dec =
                    weezl::decode::Decoder::with_tiff_size_switch(weezl::BitOrder::Msb, 8);
                let r = dec.into_vec(&mut out).decode(&raw);
                // Truncated streams are common; keep what decoded.
                if r.status.is_err() && out.is_empty() {
                    return Err(bad("LZW data is corrupt"));
                }
                out
            }
            8 | 32946 => {
                let mut out = Vec::with_capacity(want);
                flate2::read::ZlibDecoder::new(&raw[..])
                    .read_to_end(&mut out)
                    .map_err(|e| bad(format!("Deflate: {e}")))?;
                out
            }
            32773 => unpack_bits(&raw, want),
            7 => self.decode_jpeg(img, &raw)?,
            50000 => zstd::bulk::decompress(&raw, want).map_err(|e| bad(format!("Zstd: {e}")))?,
            c => {
                return Err(unsupported(format!(
                    "compression {c}{}",
                    match c {
                        6 => " (old-style JPEG)",
                        33003 | 33005 | 34712 => " (JPEG 2000)",
                        34887 => " (LERC)",
                        _ => "",
                    }
                )));
            }
        };
        out.resize(want, 0);
        if img.compression != 7 {
            match img.predictor {
                1 | 2 => {
                    if !self.little_endian {
                        swap_to_le(&mut out, img.sample.bytes());
                    }
                    if img.predictor == 2 {
                        undo_horizontal(&mut out, img, row_bytes);
                    }
                }
                // Byte-planar, most significant byte first, in any file
                // byte order; this writes little-endian samples directly.
                3 => undo_float_predictor(&mut out, img, row_bytes)?,
                p => return Err(unsupported(format!("predictor {p}"))),
            }
        }
        Ok(out)
    }

    fn decode_jpeg(&self, img: &Image, raw: &[u8]) -> Result<Vec<u8>> {
        use zune_jpeg::JpegDecoder;
        use zune_jpeg::zune_core::bytestream::ZCursor;
        use zune_jpeg::zune_core::colorspace::ColorSpace;
        use zune_jpeg::zune_core::options::DecoderOptions;

        if img.sample != SampleKind::U8 {
            return Err(unsupported("JPEG with more than 8 bits per sample"));
        }
        // JPEGTables holds the shared quantisation and Huffman tables as a
        // stream ending in EOI; each chunk is a stream starting with SOI.
        // Splice them into one stream.
        let data = match &img.jpeg_tables {
            Some(t) if t.len() > 4 && raw.len() > 2 => {
                let mut d = Vec::with_capacity(t.len() + raw.len());
                d.extend_from_slice(&t[..t.len() - 2]);
                d.extend_from_slice(&raw[2..]);
                d
            }
            _ => raw.to_vec(),
        };
        let space = if img.samples_per_pixel == 1 {
            ColorSpace::Luma
        } else {
            ColorSpace::RGB
        };
        let opts = DecoderOptions::default()
            .jpeg_set_out_colorspace(space)
            .set_max_width(1 << 20)
            .set_max_height(1 << 20);
        let mut dec = JpegDecoder::new_with_options(ZCursor::new(&data), opts);
        let px = dec.decode().map_err(|e| bad(format!("JPEG: {e:?}")))?;
        let (w, h) = dec
            .dimensions()
            .ok_or_else(|| bad("JPEG has no dimensions"))?;
        let spp = img.chunk_samples();
        // The JPEG may be smaller than the chunk (short last strip) or
        // padded; copy into the chunk's layout.
        let row = img.chunk_row_bytes();
        let rows = img.chunk_height as usize;
        let mut out = vec![0u8; row * rows];
        let src_row = w * spp;
        for y in 0..rows.min(h) {
            let n = src_row.min(row);
            out[y * row..y * row + n].copy_from_slice(&px[y * src_row..y * src_row + n]);
        }
        Ok(out)
    }
}

fn read_u16(b: &[u8], le: bool) -> u16 {
    let a = [b[0], b[1]];
    if le {
        u16::from_le_bytes(a)
    } else {
        u16::from_be_bytes(a)
    }
}

fn read_u32(b: &[u8], le: bool) -> u32 {
    let a = [b[0], b[1], b[2], b[3]];
    if le {
        u32::from_le_bytes(a)
    } else {
        u32::from_be_bytes(a)
    }
}

fn read_u64(b: &[u8], le: bool) -> u64 {
    let a: [u8; 8] = b[..8].try_into().unwrap_or([0; 8]);
    if le {
        u64::from_le_bytes(a)
    } else {
        u64::from_be_bytes(a)
    }
}

fn swap_to_le(buf: &mut [u8], size: usize) {
    if size > 1 {
        for s in buf.chunks_exact_mut(size) {
            s.reverse();
        }
    }
}

fn unpack_bits(src: &[u8], want: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(want);
    let mut i = 0;
    while i < src.len() && out.len() < want {
        let n = src[i] as i8;
        i += 1;
        if n >= 0 {
            let end = (i + n as usize + 1).min(src.len());
            out.extend_from_slice(&src[i..end]);
            i = end;
        } else if n != -128 {
            if let Some(&b) = src.get(i) {
                out.extend(std::iter::repeat_n(b, (1 - n as isize) as usize));
            }
            i += 1;
        }
    }
    out
}

/// Undo TIFF predictor 2 (horizontal differencing) on little-endian samples.
fn undo_horizontal(buf: &mut [u8], img: &Image, row_bytes: usize) {
    let spp = img.chunk_samples();
    let size = img.sample.bytes();
    for row in buf.chunks_exact_mut(row_bytes) {
        match size {
            1 => {
                for i in spp..row.len() {
                    row[i] = row[i].wrapping_add(row[i - spp]);
                }
            }
            2 => {
                let n = row.len() / 2;
                for i in spp..n {
                    let a = u16::from_le_bytes([row[2 * (i - spp)], row[2 * (i - spp) + 1]]);
                    let b = u16::from_le_bytes([row[2 * i], row[2 * i + 1]]);
                    row[2 * i..2 * i + 2].copy_from_slice(&b.wrapping_add(a).to_le_bytes());
                }
            }
            4 => {
                let n = row.len() / 4;
                let get = |r: &[u8], i: usize| {
                    u32::from_le_bytes([r[4 * i], r[4 * i + 1], r[4 * i + 2], r[4 * i + 3]])
                };
                for i in spp..n {
                    let v = get(row, i).wrapping_add(get(row, i - spp));
                    row[4 * i..4 * i + 4].copy_from_slice(&v.to_le_bytes());
                }
            }
            _ => {}
        }
    }
}

/// Undo TIFF predictor 3 (floating point): bytes of each row are stored
/// most-significant-byte plane first, then byte-differenced.
fn undo_float_predictor(buf: &mut [u8], img: &Image, row_bytes: usize) -> Result<()> {
    let size = img.sample.bytes();
    if !matches!(img.sample, SampleKind::F32 | SampleKind::F64) {
        return Err(unsupported("floating-point predictor on integer samples"));
    }
    let spp = img.chunk_samples();
    let mut tmp = vec![0u8; row_bytes];
    for row in buf.chunks_exact_mut(row_bytes) {
        for i in spp..row.len() {
            row[i] = row[i].wrapping_add(row[i - spp]);
        }
        let n = row.len() / size;
        tmp.copy_from_slice(row);
        for i in 0..n {
            for b in 0..size {
                // Plane 0 holds the most significant bytes.
                row[i * size + (size - 1 - b)] = tmp[b * n + i];
            }
        }
    }
    Ok(())
}
