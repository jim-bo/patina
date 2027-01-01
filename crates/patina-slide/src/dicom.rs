//! DICOM whole-slide images (VL Whole Slide Microscopy), read through a
//! [`ByteSource`] so a series in a bucket streams like a TIFF does.
//!
//! A DICOM slide is a *series*: one file (instance) per pyramid level, plus
//! label, overview and thumbnail instances. Each level is a multi-frame
//! image whose frames are its tiles, in rows (`TILED_FULL`) or placed by
//! their positions (`TILED_SPARSE`). The Imaging Data Commons keeps every
//! series as a folder of `.dcm` files in `s3://idc-open-data/<uuid>/`.
//!
//! Compressed frames sit one per fragment in the encapsulated pixel data.
//! Finding frame *n* needs the frame offsets, which IDC's files (like many
//! converters' output) leave out: the Basic Offset Table is empty and there
//! is no Extended Offset Table. The reader then walks the fragments once to
//! build the table, in the background and in large reads, smallest level
//! first; a tile whose frame is not reached yet waits for it. The table is
//! kept next to the source's block cache, so the walk happens once per file.
//!
//! Supported: explicit and implicit VR little endian datasets; JPEG
//! baseline, JPEG 2000 and uncompressed frames, 8-bit RGB or 8- and 16-bit
//! monochrome; one focal plane (the first). Local DICOM folders open with
//! wsi-rs; this reader is for streaming.
//!
//! Multiplexed imaging keeps one monochrome instance per marker and level,
//! told apart by their optical path. Those become the channels of one slide.
//! Such a series can hold tens of gigabytes, so there a file's frames are
//! only looked up once its channel is shown.

use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex, OnceLock};

use async_trait::async_trait;
use patina_types::{
    ChannelInfo, Channels, LevelInfo, PatinaError, PixelType, Result, SlideInfo, StainRecord, Tile,
    TileData, TileKey, TileSource,
};

use crate::source::ByteSource;

pub mod ann;

fn bad(msg: impl Into<String>) -> PatinaError {
    PatinaError::Backend(format!("DICOM: {}", msg.into()))
}

fn unsupported(msg: impl Into<String>) -> PatinaError {
    PatinaError::Unsupported(format!("DICOM: {}", msg.into()))
}

/// True when `head` (the first 132 bytes or more) is a DICOM Part 10 file.
pub fn is_dicom(head: &[u8]) -> bool {
    head.len() >= 132 && &head[128..132] == b"DICM"
}

const TS_IMPLICIT: &str = "1.2.840.10008.1.2";
const TS_EXPLICIT: &str = "1.2.840.10008.1.2.1";
const TS_JPEG_BASELINE: &str = "1.2.840.10008.1.2.4.50";
const TS_JPEG_EXTENDED: &str = "1.2.840.10008.1.2.4.51";
const TS_J2K_LOSSLESS: &str = "1.2.840.10008.1.2.4.90";
const TS_J2K: &str = "1.2.840.10008.1.2.4.91";

/// How frames are coded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Codec {
    Native,
    Jpeg,
    J2k,
}

fn codec(ts: &str) -> Result<Codec> {
    match ts {
        TS_IMPLICIT | TS_EXPLICIT => Ok(Codec::Native),
        TS_JPEG_BASELINE | TS_JPEG_EXTENDED => Ok(Codec::Jpeg),
        TS_J2K_LOSSLESS | TS_J2K => Ok(Codec::J2k),
        t => Err(unsupported(format!("transfer syntax {t}"))),
    }
}

// ---------------------------------------------------------------------------
// A small dataset parser: enough of PS3.5 to read the WSI modules.

type Tag = (u16, u16);

#[derive(Debug, Clone)]
enum Value {
    Bytes(Vec<u8>),
    Items(Vec<Vec<Elem>>),
    /// A value left where it is: its place and length. Only for the tags a
    /// [`Reader`] is told to `leave`.
    Far(u64, u64),
}

#[derive(Debug, Clone)]
struct Elem {
    tag: Tag,
    value: Value,
}

const ITEM: Tag = (0xFFFE, 0xE000);
const ITEM_END: Tag = (0xFFFE, 0xE00D);
const SEQ_END: Tag = (0xFFFE, 0xE0DD);
/// Per-frame Functional Groups: what follows describes single frames (their
/// places, their offsets) and can be tens of megabytes in a big level.
const PER_FRAME: Tag = (0x5200, 0x9230);
const PIXEL_DATA: Tag = (0x7FE0, 0x0010);
const UNDEFINED: u32 = 0xFFFF_FFFF;

/// Ran out of bytes: read more of the file and try again.
#[derive(Debug)]
struct Short;

/// Where a [`Reader`] reads from.
trait Bytes {
    fn len(&self) -> usize;
    /// Fill `to` with what is at `at`, all of it within [`Self::len`].
    fn read_at(&mut self, at: usize, to: &mut [u8]) -> std::result::Result<(), Short>;
}

impl Bytes for &[u8] {
    fn len(&self) -> usize {
        <[u8]>::len(self)
    }

    fn read_at(&mut self, at: usize, to: &mut [u8]) -> std::result::Result<(), Short> {
        to.copy_from_slice(&self[at..at + to.len()]);
        Ok(())
    }
}

struct Reader<B> {
    b: B,
    pos: usize,
    explicit: bool,
    /// Stop at the top level before what describes single frames.
    brief: bool,
    /// Values not to read, only to say where they are ([`Value::Far`]).
    leave: &'static [Tag],
}

impl<B: Bytes> Reader<B> {
    /// Go past `n` bytes, giving where they start.
    fn skip(&mut self, n: usize) -> std::result::Result<usize, Short> {
        let at = self.pos;
        let end = at.checked_add(n).ok_or(Short)?;
        if end > self.b.len() {
            return Err(Short);
        }
        self.pos = end;
        Ok(at)
    }

    fn take(&mut self, n: usize) -> std::result::Result<Vec<u8>, Short> {
        let at = self.skip(n)?;
        let mut v = vec![0; n];
        self.b.read_at(at, &mut v)?;
        Ok(v)
    }

    fn array<const N: usize>(&mut self) -> std::result::Result<[u8; N], Short> {
        let at = self.skip(N)?;
        let mut v = [0; N];
        self.b.read_at(at, &mut v)?;
        Ok(v)
    }

    fn u16(&mut self) -> std::result::Result<u16, Short> {
        Ok(u16::from_le_bytes(self.array()?))
    }

    fn u32(&mut self) -> std::result::Result<u32, Short> {
        Ok(u32::from_le_bytes(self.array()?))
    }

    /// One element header: tag, VR (explicit only) and length.
    fn header(&mut self) -> std::result::Result<(Tag, [u8; 2], u32), Short> {
        let tag = (self.u16()?, self.u16()?);
        if tag.0 == 0xFFFE {
            return Ok((tag, *b"  ", self.u32()?));
        }
        if !self.explicit {
            return Ok((tag, *b"  ", self.u32()?));
        }
        let vr: [u8; 2] = self.array()?;
        let len = match &vr {
            b"OB" | b"OD" | b"OF" | b"OL" | b"OV" | b"OW" | b"SQ" | b"SV" | b"UC" | b"UN"
            | b"UR" | b"UT" | b"UV" => {
                self.skip(2)?;
                self.u32()?
            }
            _ => u32::from(self.u16()?),
        };
        Ok((tag, vr, len))
    }

    /// Elements until `end` (exclusive) or an item or sequence delimiter.
    /// Stops before Pixel Data at the top level, returning its position.
    fn elements(
        &mut self,
        end: Option<usize>,
        top: bool,
    ) -> std::result::Result<(Vec<Elem>, Option<usize>), Short> {
        let mut out = Vec::new();
        loop {
            if end.is_some_and(|e| self.pos >= e) {
                return Ok((out, None));
            }
            if end.is_none() && !top && self.pos + 8 > self.b.len() {
                return Err(Short);
            }
            if top && self.pos >= self.b.len() {
                return Err(Short);
            }
            let start = self.pos;
            let (tag, vr, len) = self.header()?;
            if tag == ITEM_END || tag == SEQ_END {
                return Ok((out, None));
            }
            if top && (tag == PIXEL_DATA || (self.brief && tag >= PER_FRAME)) {
                return Ok((out, Some(start)));
            }
            let is_seq = &vr == b"SQ" || (!self.explicit && len == UNDEFINED);
            if is_seq {
                let items = self.items(len)?;
                out.push(Elem {
                    tag,
                    value: Value::Items(items),
                });
            } else if len == UNDEFINED {
                // An undefined-length non-sequence (encapsulated data in a
                // nested element): skip its items.
                loop {
                    let (t, _, l) = self.header()?;
                    if t == SEQ_END {
                        break;
                    }
                    self.skip(l as usize)?;
                }
            } else {
                let len = len as usize;
                let value = if self.leave.contains(&tag) {
                    Value::Far(self.skip(len)? as u64, len as u64)
                } else {
                    Value::Bytes(self.take(len)?)
                };
                out.push(Elem { tag, value });
            }
        }
    }

    fn items(&mut self, len: u32) -> std::result::Result<Vec<Vec<Elem>>, Short> {
        let end = (len != UNDEFINED).then(|| self.pos + len as usize);
        if end.is_some_and(|e| e > self.b.len()) {
            return Err(Short);
        }
        let mut items = Vec::new();
        loop {
            if end.is_some_and(|e| self.pos >= e) {
                break;
            }
            let (tag, _, ilen) = self.header()?;
            if tag == SEQ_END {
                break;
            }
            if tag != ITEM {
                // Not well formed; stop reading this sequence.
                break;
            }
            let iend = (ilen != UNDEFINED).then(|| self.pos + ilen as usize);
            let (elems, _) = self.elements(iend, false)?;
            if let Some(e) = iend {
                self.pos = e;
            }
            items.push(elems);
        }
        if let Some(e) = end {
            self.pos = e;
        }
        Ok(items)
    }
}

fn find(elems: &[Elem], tag: Tag) -> Option<&Value> {
    elems.iter().find(|e| e.tag == tag).map(|e| &e.value)
}

fn text(elems: &[Elem], tag: Tag) -> Option<String> {
    match find(elems, tag)? {
        Value::Bytes(b) => Some(
            String::from_utf8_lossy(b)
                .trim_matches(|c: char| c == '\0' || c.is_whitespace())
                .to_owned(),
        ),
        Value::Items(_) | Value::Far(..) => None,
    }
}

fn us(elems: &[Elem], tag: Tag) -> Option<u32> {
    match find(elems, tag)? {
        Value::Bytes(b) if b.len() >= 4 => Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]])),
        Value::Bytes(b) if b.len() >= 2 => Some(u32::from(u16::from_le_bytes([b[0], b[1]]))),
        _ => None,
    }
}

fn fl(elems: &[Elem], tag: Tag) -> Option<f64> {
    match find(elems, tag)? {
        Value::Bytes(b) => Some(f32::from_le_bytes(b.get(..4)?.try_into().ok()?).into()),
        Value::Items(_) | Value::Far(..) => None,
    }
}

/// The staining step of the specimen's preparation: the target by its coded
/// name, and the antibody where the maker of the file wrote it down.
fn stain_record(ds: &[Elem]) -> Option<Box<StainRecord>> {
    let coded = |e: &[Elem], seq: Tag| {
        items(e, seq)
            .first()
            .and_then(|c| text(c, (0x0008, 0x0104)))
            .map(|s| s.trim().to_owned())
    };
    let mut out = StainRecord::default();
    let mut staining = false;
    for specimen in items(ds, (0x0040, 0x0560)) {
        for step in items(specimen, (0x0040, 0x0610)) {
            for item in items(step, (0x0040, 0x0612)) {
                let Some(what) = coded(item, (0x0040, 0xA043)) else {
                    continue;
                };
                let code = coded(item, (0x0040, 0xA168));
                let words = text(item, (0x0040, 0xA160))
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty() && s != "NA");
                match (what.as_str(), code, words) {
                    ("Processing type", Some(c), _) => staining = c == "Staining",
                    ("Component investigated", Some(c), _) if staining => out.target = c,
                    ("Clone", _, Some(w)) if staining => out.clone = w,
                    ("Manufacturer Name", _, Some(w)) if staining => out.maker = w,
                    ("Brand Name", _, Some(w)) if staining => out.catalog = w,
                    ("Cycle", _, Some(w)) if staining => out.cycle = w,
                    _ => {}
                }
            }
        }
    }
    (out != StainRecord::default()).then(|| Box::new(out))
}

fn sl(elems: &[Elem], tag: Tag) -> Option<i64> {
    match find(elems, tag)? {
        Value::Bytes(b) if b.len() >= 4 => {
            Some(i64::from(i32::from_le_bytes([b[0], b[1], b[2], b[3]])))
        }
        _ => None,
    }
}

fn int_string(elems: &[Elem], tag: Tag) -> Option<u64> {
    text(elems, tag)?.parse().ok()
}

fn items(elems: &[Elem], tag: Tag) -> &[Vec<Elem>] {
    match find(elems, tag) {
        Some(Value::Items(i)) => i,
        _ => &[],
    }
}

// ---------------------------------------------------------------------------
// One instance.

/// What one instance holds, from its header.
#[derive(Debug, Clone)]
struct Instance {
    kind: String,
    codec: Codec,
    rgb_jpeg: bool,
    /// JPEG 2000 frames hold YCbCr that the codestream does not convert.
    ybr_j2k: bool,
    samples: u32,
    /// Bits stored per sample: 8 or 16.
    bits: u32,
    /// The optical path's identifier and description (the marker, in
    /// multiplexed imaging).
    path: String,
    path_name: Option<String>,
    /// How the path's stain was made, and its light, where recorded.
    stain: Option<Box<StainRecord>>,
    excitation_nm: Option<f64>,
    emission_nm: Option<f64>,
    /// Instance Number: the order the maker wrote the files in.
    number: u64,
    tile_w: u32,
    tile_h: u32,
    width: u64,
    height: u64,
    frames: u64,
    sparse: Option<HashMap<(u64, u64), u64>>,
    mm_per_px: Option<f64>,
    manufacturer: Option<String>,
    /// Where the pixel data's value starts (after its header), and whether
    /// it is encapsulated.
    data_start: u64,
    encapsulated: bool,
    /// Extended Offset Table, when the file has one.
    eot: Option<Vec<(u64, u32)>>,
    /// Read without what describes single frames: `sparse`, `data_start`
    /// and `eot` are not known.
    brief: bool,
}

impl Instance {
    /// `brief`: stop before what describes single frames, which tells the
    /// level's size and kind from the first few kilobytes.
    fn read(src: &dyn ByteSource, brief: bool) -> Result<Self> {
        let len = src.len();
        let mut want = (256u64 << 10).min(len);
        loop {
            let buf = src.read_at(0, want as usize)?;
            match Self::parse(&buf, brief) {
                Ok(Some(i)) => return Ok(i),
                Ok(None) if want < len => want = (want * 4).min(len).min(512 << 20),
                Ok(None) => return Err(bad(format!("{}: no pixel data", src.location()))),
                Err(e) => return Err(e),
            }
            if want >= (512 << 20) && want < len {
                return Err(bad(format!("{}: header over 512 MB", src.location())));
            }
        }
    }

    /// `Ok(None)` when `buf` ends before the pixel data.
    fn parse(buf: &[u8], brief: bool) -> Result<Option<Self>> {
        if !is_dicom(buf) {
            return Err(bad("not a DICOM file (no DICM at byte 128)"));
        }
        // File meta: always explicit VR little endian, group 0002.
        let mut r = Reader {
            b: buf,
            pos: 132,
            explicit: true,
            brief,
            leave: &[],
        };
        let mut meta = Vec::new();
        loop {
            let save = r.pos;
            let Ok(g) = r.u16() else { return Ok(None) };
            r.pos = save;
            if g != 0x0002 {
                break;
            }
            let Ok((tag, _, len)) = r.header() else {
                return Ok(None);
            };
            let Ok(v) = r.take(len as usize) else {
                return Ok(None);
            };
            meta.push(Elem {
                tag,
                value: Value::Bytes(v),
            });
        }
        let ts = text(&meta, (0x0002, 0x0010)).ok_or_else(|| bad("no transfer syntax"))?;
        if ts == "1.2.840.10008.1.2.2" || ts == "1.2.840.10008.1.2.1.99" {
            return Err(unsupported(format!("transfer syntax {ts}")));
        }
        let codec = codec(&ts)?;
        r.explicit = ts != TS_IMPLICIT;
        let (ds, pixel) = match r.elements(None, true) {
            Ok(v) => v,
            Err(Short) => return Ok(None),
        };
        let Some(pixel) = pixel else { return Ok(None) };
        // The Pixel Data header itself.
        r.pos = pixel;
        let Ok((tag, _, plen)) = r.header() else {
            return Ok(None);
        };
        let brief = tag != PIXEL_DATA;
        let encapsulated = codec != Codec::Native;
        if !brief && encapsulated != (plen == UNDEFINED) {
            return Err(bad(
                "pixel data encapsulation does not match the transfer syntax",
            ));
        }

        let kind = text(&ds, (0x0008, 0x0008)).unwrap_or_default();
        let kind = kind.split('\\').nth(2).unwrap_or("").to_uppercase();
        let samples = us(&ds, (0x0028, 0x0002)).unwrap_or(1);
        let pi = text(&ds, (0x0028, 0x0004)).unwrap_or_default();
        let bits = us(&ds, (0x0028, 0x0100)).unwrap_or(8);
        if bits != 8 && !(bits == 16 && samples == 1) {
            return Err(unsupported(format!(
                "{bits} bits per sample, {samples} samples"
            )));
        }
        let optical = items(&ds, (0x0048, 0x0105)).first();
        let tile_h = us(&ds, (0x0028, 0x0010)).ok_or_else(|| bad("no Rows"))?;
        let tile_w = us(&ds, (0x0028, 0x0011)).ok_or_else(|| bad("no Columns"))?;
        let frames = int_string(&ds, (0x0028, 0x0008)).unwrap_or(1);
        let width = us(&ds, (0x0048, 0x0006)).map_or(u64::from(tile_w), u64::from);
        let height = us(&ds, (0x0048, 0x0007)).map_or(u64::from(tile_h), u64::from);
        let shared = items(&ds, (0x5200, 0x9229));
        let mm_per_px = shared
            .first()
            .and_then(|s| items(s, (0x0028, 0x9110)).first())
            .and_then(|m| text(m, (0x0028, 0x0030)))
            .and_then(|s| {
                s.split('\\')
                    .next()
                    .and_then(|v| v.trim().parse::<f64>().ok())
            })
            .filter(|v| *v > 0.0);
        let organisation = text(&ds, (0x0020, 0x9311)).unwrap_or_default();
        let sparse = if brief || organisation == "TILED_FULL" || frames == 1 {
            None
        } else {
            let per = items(&ds, (0x5200, 0x9230));
            let mut map = HashMap::new();
            for (i, f) in per.iter().enumerate() {
                let Some(pos) = items(f, (0x0048, 0x021A)).first() else {
                    continue;
                };
                let (Some(c), Some(r)) = (sl(pos, (0x0048, 0x021E)), sl(pos, (0x0048, 0x021F)))
                else {
                    continue;
                };
                if c < 1 || r < 1 {
                    continue;
                }
                let key = (
                    (c as u64 - 1) / u64::from(tile_w),
                    (r as u64 - 1) / u64::from(tile_h),
                );
                map.entry(key).or_insert(i as u64);
            }
            if map.is_empty() {
                return Err(unsupported("TILED_SPARSE without frame positions"));
            }
            Some(map)
        };
        let eot = match (find(&ds, (0x7FE0, 0x0001)), find(&ds, (0x7FE0, 0x0002))) {
            (Some(Value::Bytes(o)), Some(Value::Bytes(l))) if o.len() / 8 == l.len() / 8 => Some(
                o.as_chunks::<8>()
                    .0
                    .iter()
                    .zip(l.as_chunks::<8>().0)
                    .map(|(o, l)| (u64::from_le_bytes(*o), u64::from_le_bytes(*l) as u32))
                    .collect(),
            ),
            _ => None,
        };
        Ok(Some(Self {
            kind,
            codec,
            rgb_jpeg: pi == "RGB",
            ybr_j2k: pi.starts_with("YBR_FULL"),
            samples,
            bits,
            path: optical
                .and_then(|o| text(o, (0x0048, 0x0106)))
                .unwrap_or_default(),
            path_name: optical
                .and_then(|o| text(o, (0x0048, 0x0107)))
                .filter(|s| !s.is_empty()),
            stain: stain_record(&ds),
            excitation_nm: optical
                .and_then(|o| fl(o, (0x0022, 0x0055)))
                .filter(|v| *v > 0.0),
            emission_nm: optical
                .and_then(|o| us(o, (0x0022, 0x0001)))
                .filter(|v| *v > 0)
                .map(f64::from),
            number: int_string(&ds, (0x0020, 0x0013)).unwrap_or(0),
            tile_w,
            tile_h,
            width,
            height,
            frames,
            sparse,
            mm_per_px,
            manufacturer: text(&ds, (0x0008, 0x0070)).filter(|s| !s.is_empty()),
            data_start: r.pos as u64,
            encapsulated,
            eot,
            brief,
        }))
    }

    fn frame_bytes(&self) -> u64 {
        u64::from(self.tile_w) * u64::from(self.tile_h) * self.pixel_bytes() as u64
    }

    /// Bytes per decoded pixel.
    fn pixel_bytes(&self) -> usize {
        (self.samples * self.bits / 8) as usize
    }

    fn tiles_across(&self) -> u64 {
        self.width.div_ceil(u64::from(self.tile_w))
    }

    fn tiles_down(&self) -> u64 {
        self.height.div_ceil(u64::from(self.tile_h))
    }

    /// The frame holding tile (`col`, `row`), if there is one.
    fn frame_at(&self, col: u64, row: u64) -> Option<u64> {
        match &self.sparse {
            Some(m) => m.get(&(col, row)).copied(),
            None => {
                let f = row * self.tiles_across() + col;
                (f < self.frames).then_some(f)
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Frame offsets.

#[derive(Default)]
struct IndexState {
    /// (offset, length) of each frame found so far.
    frames: Vec<(u64, u32)>,
    done: bool,
    error: Option<String>,
}

/// Where each frame of one instance is, found in the background when the
/// file does not say.
struct FrameIndex {
    state: Mutex<IndexState>,
    grew: Condvar,
}

/// Walk a level's frames only when one of them is asked for
/// ([`crate::read_frames_on_demand`]).
pub(crate) static ON_DEMAND: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Bytes read per step of the walk.
const WALK_CHUNK: u64 = 8 << 20;

impl FrameIndex {
    fn known(frames: Vec<(u64, u32)>) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(IndexState {
                frames,
                done: true,
                error: None,
            }),
            grew: Condvar::new(),
        })
    }

    fn pending() -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(IndexState::default()),
            grew: Condvar::new(),
        })
    }

    /// Wait for frame `n`.
    fn get(&self, n: u64) -> Result<(u64, u32)> {
        let mut s = self.state.lock().map_err(|_| bad("lock poisoned"))?;
        loop {
            if let Some(f) = s.frames.get(n as usize) {
                return Ok(*f);
            }
            if let Some(e) = &s.error {
                return Err(bad(e.clone()));
            }
            if s.done {
                return Err(bad(format!("frame {n} is past the last frame")));
            }
            s = self.grew.wait(s).map_err(|_| bad("lock poisoned"))?;
        }
    }

    fn push(&self, found: &mut Vec<(u64, u32)>) {
        if let Ok(mut s) = self.state.lock() {
            s.frames.append(found);
        }
        self.grew.notify_all();
    }

    fn finish(&self, error: Option<String>) {
        if let Ok(mut s) = self.state.lock() {
            s.done = true;
            s.error = error;
        }
        self.grew.notify_all();
    }

    fn snapshot(&self) -> Vec<(u64, u32)> {
        self.state
            .lock()
            .map(|s| s.frames.clone())
            .unwrap_or_default()
    }
}

/// The side file a source's frame table is kept in.
fn side_name() -> &'static str {
    "dicom-frames-v1.bin"
}

fn load_side(src: &dyn ByteSource, want: u64) -> Option<Vec<(u64, u32)>> {
    let path = src.side_path(side_name())?;
    let b = std::fs::read(path).ok()?;
    if b.len() as u64 != want * 12 {
        return None;
    }
    Some(
        b.as_chunks::<12>()
            .0
            .iter()
            .map(|c| {
                let (o, l) = c.split_at(8);
                (
                    u64::from_le_bytes(o.try_into().unwrap_or_default()),
                    u32::from_le_bytes(l.try_into().unwrap_or_default()),
                )
            })
            .collect(),
    )
}

fn save_side(src: &dyn ByteSource, frames: &[(u64, u32)]) {
    let Some(path) = src.side_path(side_name()) else {
        return;
    };
    let mut b = Vec::with_capacity(frames.len() * 12);
    for (o, l) in frames {
        b.extend_from_slice(&o.to_le_bytes());
        b.extend_from_slice(&l.to_le_bytes());
    }
    let tmp = path.with_extension("tmp");
    if std::fs::write(&tmp, &b).is_ok() {
        let _ = std::fs::rename(tmp, path);
    }
}

/// Fetches the bytes from `start` to the end of a source in fixed chunks,
/// several at once and a few ahead of the reader, handing them over in
/// order. The walk is sequential (each item says where the next starts),
/// but the bytes it reads are not, so they can be fetched in parallel.
struct Prefetch<'a> {
    src: &'a dyn ByteSource,
    start: u64,
    chunks: u64,
    /// Chunks fetched and not yet taken, and the next chunk the reader
    /// wants.
    ready: Mutex<Ready>,
    landed: Condvar,
    stop: std::sync::atomic::AtomicBool,
    next: std::sync::atomic::AtomicU64,
}

type Ready = (std::collections::BTreeMap<u64, Result<Vec<u8>>>, u64);

/// Chunks fetched at once.
const WALK_THREADS: u64 = 8;

impl Prefetch<'_> {
    fn chunk_range(&self, i: u64) -> (u64, u64) {
        let a = self.start + i * WALK_CHUNK;
        (a, (a + WALK_CHUNK).min(self.src.len()))
    }

    /// A worker: take the next chunk number, wait while it is too far
    /// ahead of the reader, fetch it.
    fn work(&self) {
        use std::sync::atomic::Ordering;
        loop {
            if self.stop.load(Ordering::Relaxed) {
                return;
            }
            let i = self.next.fetch_add(1, Ordering::Relaxed);
            if i >= self.chunks {
                return;
            }
            {
                let Ok(mut g) = self.ready.lock() else { return };
                while i >= g.1 + 2 * WALK_THREADS && !self.stop.load(Ordering::Relaxed) {
                    let Ok(n) = self.landed.wait(g) else { return };
                    g = n;
                }
            }
            if self.stop.load(Ordering::Relaxed) {
                return;
            }
            let (a, b) = self.chunk_range(i);
            let r = self.src.read_at(a, (b - a) as usize);
            if let Ok(mut g) = self.ready.lock() {
                g.0.insert(i, r);
            }
            self.landed.notify_all();
        }
    }

    /// Chunk `i`, waiting for it.
    fn take(&self, i: u64) -> Result<Vec<u8>> {
        let mut g = self.ready.lock().map_err(|_| bad("lock poisoned"))?;
        loop {
            if let Some(r) = g.0.remove(&i) {
                g.1 = i + 1;
                drop(g);
                self.landed.notify_all();
                return r;
            }
            g = self.landed.wait(g).map_err(|_| bad("lock poisoned"))?;
        }
    }
}

/// Walk the fragments of encapsulated pixel data from `start` (the Basic
/// Offset Table item), one fragment per frame, adding frames to `index` as
/// they are found.
fn walk(src: &dyn ByteSource, start: u64, frames: u64, index: &Arc<FrameIndex>) -> Result<()> {
    let len = src.len();
    let pf = Prefetch {
        src,
        start,
        chunks: (len - start).div_ceil(WALK_CHUNK),
        ready: Mutex::new((std::collections::BTreeMap::new(), 0)),
        landed: Condvar::new(),
        stop: std::sync::atomic::AtomicBool::new(false),
        next: std::sync::atomic::AtomicU64::new(0),
    };
    std::thread::scope(|s| {
        for _ in 0..WALK_THREADS {
            s.spawn(|| pf.work());
        }
        let r = walk_chunks(&pf, frames, index);
        pf.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        pf.landed.notify_all();
        r
    })
}

fn walk_chunks(pf: &Prefetch<'_>, frames: u64, index: &Arc<FrameIndex>) -> Result<()> {
    // A window of the bytes: `buf` starts at `buf_at`; whole chunks are
    // added at the end and dropped from the front.
    let mut buf: Vec<u8> = Vec::new();
    let mut buf_at = pf.start;
    let mut next_chunk = 0u64;
    let mut pos = pf.start;
    let mut first = true;
    let mut found = Vec::new();
    let mut count = 0u64;
    while count < frames {
        // Make bytes pos..pos+8 present.
        while pos + 8 > buf_at + buf.len() as u64 {
            // The slide was closed: only this walk still holds the index.
            if Arc::strong_count(index) == 1 {
                return Err(bad("the slide was closed"));
            }
            if next_chunk >= pf.chunks {
                return Err(bad("pixel data ends without a sequence delimiter"));
            }
            let (a, _) = pf.chunk_range(next_chunk);
            let c = pf.take(next_chunk)?;
            next_chunk += 1;
            if pos >= a + c.len() as u64 {
                // Skipped over wholly.
                buf.clear();
                buf_at = a + c.len() as u64;
                continue;
            }
            if pos >= buf_at + buf.len() as u64 {
                buf = c;
                buf_at = a;
            } else {
                let keep = (pos - buf_at) as usize;
                buf.drain(..keep);
                buf_at = pos;
                buf.extend_from_slice(&c);
            }
        }
        let i = (pos - buf_at) as usize;
        let h = &buf[i..i + 8];
        let g = u16::from_le_bytes([h[0], h[1]]);
        let e = u16::from_le_bytes([h[2], h[3]]);
        let l = u32::from_le_bytes([h[4], h[5], h[6], h[7]]);
        if (g, e) == SEQ_END {
            break;
        }
        if (g, e) != ITEM {
            return Err(bad(format!("expected an item at byte {pos}")));
        }
        if first {
            first = false;
        } else {
            found.push((pos + 8, l));
            count += 1;
            if found.len() >= 256 {
                index.push(&mut found);
            }
        }
        pos += 8 + u64::from(l);
    }
    index.push(&mut found);
    if count < frames {
        return Err(bad(format!("found {count} of {frames} frames")));
    }
    Ok(())
}

/// The frames a Basic Offset Table points at: each entry is a frame's
/// offset from the first fragment, so its length is the way to the next one
/// less the item header; the last frame's own header says how long it is.
/// `None` when the table cannot be used that way: more or fewer entries than
/// frames, offsets that wrapped (they are 32-bit), or frames in several
/// fragments.
fn table_frames(
    src: &dyn ByteSource,
    table_at: u64,
    first_fragment: u64,
    frames: u64,
) -> Option<Vec<(u64, u32)>> {
    if frames == 0 || first_fragment - table_at != frames * 4 {
        return None;
    }
    let raw = src
        .read_at(table_at, (first_fragment - table_at) as usize)
        .ok()?;
    let offsets: Vec<u64> = raw
        .as_chunks::<4>()
        .0
        .iter()
        .map(|b| u64::from(u32::from_le_bytes(*b)))
        .collect();
    if offsets[0] != 0 || !offsets.windows(2).all(|w| w[1] >= w[0] + 8) {
        return None;
    }
    // The length in the item header of the fragment at `at`.
    let item = |at: u64| -> Option<u32> {
        let h = src.read_at(first_fragment + at, 8).ok()?;
        let tag = (
            u16::from_le_bytes([h[0], h[1]]),
            u16::from_le_bytes([h[2], h[3]]),
        );
        (tag == ITEM).then(|| u32::from_le_bytes([h[4], h[5], h[6], h[7]]))
    };
    let mut out: Vec<(u64, u32)> = offsets
        .windows(2)
        .map(|w| (first_fragment + w[0] + 8, (w[1] - w[0] - 8) as u32))
        .collect();
    let last = *offsets.last()?;
    out.push((first_fragment + last + 8, item(last)?));
    // One fragment per frame, going by the first.
    (item(0)? == out[0].1).then_some(out)
}

/// The frame table of one instance: from the file when it has one, from the
/// side file, or walked in the background.
fn frame_index(src: &Arc<dyn ByteSource>, inst: &Instance) -> Result<(Arc<FrameIndex>, bool)> {
    if !inst.encapsulated {
        let fb = inst.frame_bytes();
        let frames = (0..inst.frames)
            .map(|i| (inst.data_start + i * fb, fb as u32))
            .collect();
        return Ok((FrameIndex::known(frames), false));
    }
    // The Basic Offset Table item.
    let h = src.read_at(inst.data_start, 8)?;
    let bot_len = u64::from(u32::from_le_bytes([h[4], h[5], h[6], h[7]]));
    let first_fragment = inst.data_start + 8 + bot_len;
    if let Some(eot) = &inst.eot
        && eot.len() as u64 == inst.frames
    {
        // Offsets from the first fragment's item; the data follows its
        // 8-byte header.
        let frames = eot
            .iter()
            .map(|(o, l)| (first_fragment + o + 8, (*l).saturating_sub(8)))
            .collect();
        return Ok((FrameIndex::known(frames), false));
    }
    if let Some(frames) = load_side(src.as_ref(), inst.frames) {
        return Ok((FrameIndex::known(frames), false));
    }
    if let Some(frames) = table_frames(
        src.as_ref(),
        inst.data_start + 8,
        first_fragment,
        inst.frames,
    ) {
        return Ok((FrameIndex::known(frames), false));
    }
    Ok((FrameIndex::pending(), true))
}

// ---------------------------------------------------------------------------
// The slide.

/// Where an instance's frames are.
struct Frames {
    /// The instance, read whole.
    inst: Instance,
    index: Arc<FrameIndex>,
    /// The frames have to be walked, and nobody has asked for one yet.
    unwalked: std::sync::atomic::AtomicBool,
}

/// One instance, and where its frames are once that is known.
struct Level {
    src: Arc<dyn ByteSource>,
    inst: Instance,
    frames: OnceLock<std::result::Result<Frames, String>>,
}

impl Level {
    fn open(src: Arc<dyn ByteSource>, inst: Instance) -> Self {
        Self {
            src,
            inst,
            frames: OnceLock::new(),
        }
    }

    /// Where the frames are; read from the file on the first call.
    fn frames(&self) -> Result<&Frames> {
        self.frames
            .get_or_init(|| {
                let read = || {
                    let inst = if self.inst.brief {
                        Instance::read(self.src.as_ref(), false)?
                    } else {
                        self.inst.clone()
                    };
                    let (index, needs_walk) = frame_index(&self.src, &inst)?;
                    Ok::<_, PatinaError>(Frames {
                        inst,
                        index,
                        unwalked: needs_walk.into(),
                    })
                };
                read().map_err(|e| e.to_string())
            })
            .as_ref()
            .map_err(|e| bad(e.clone()))
    }

    /// The frame walk, when it is needed and nobody has taken it yet.
    fn walk_job(&self) -> Result<Option<Walk>> {
        let f = self.frames()?;
        Ok(f.unwalked
            .swap(false, std::sync::atomic::Ordering::AcqRel)
            .then(|| (self.src.clone(), f.inst.clone(), f.index.clone())))
    }

    /// Bytes `(offset, length)` of frame `n`.
    fn frame(&self, n: u64) -> Result<(u64, u32)> {
        start_walks(self.walk_job()?.into_iter().collect())?;
        self.frames()?.index.get(n)
    }
}

type Walk = (Arc<dyn ByteSource>, Instance, Arc<FrameIndex>);

/// Find the frames of these instances in the background, in order.
fn start_walks(walks: Vec<Walk>) -> Result<()> {
    if walks.is_empty() {
        return Ok(());
    }
    std::thread::Builder::new()
        .name("dicom-frames".into())
        .spawn(move || {
            for (src, inst, index) in walks {
                // Closed before its turn came: nobody holds the index.
                if Arc::strong_count(&index) == 1 {
                    continue;
                }
                match walk(src.as_ref(), inst.data_start, inst.frames, &index) {
                    Ok(()) => {
                        save_side(src.as_ref(), &index.snapshot());
                        index.finish(None);
                    }
                    Err(e) => index.finish(Some(e.to_string())),
                }
            }
        })
        .map(|_| ())
        .map_err(|e| bad(format!("cannot start the frame walk: {e}")))
}

/// Pixel spacing above this (20 µm) is not a microscope's: some converters
/// write the image's width in its place.
const MAX_MM_PER_PX: f64 = 0.02;

/// The pyramid: for each size, largest first, one instance per channel (in
/// the same order at every size). `None` for the names when the slide is a
/// plain picture.
type Pyramid = (Vec<Vec<File>>, Option<Vec<ChannelInfo>>);

/// One instance and the file it is in.
type File = (Arc<dyn ByteSource>, Instance);

/// Sort the volume instances into levels and channels.
fn pyramid(mut volumes: Vec<File>) -> Pyramid {
    volumes.sort_by_key(|v| (std::cmp::Reverse(v.1.width), v.1.number));
    let base = volumes[0].1.clone();
    // A small level may be one frame cut to its own size.
    let same_tiles = |i: &Instance| {
        (i.tile_w == base.tile_w && i.tile_h == base.tile_h)
            || (i.tiles_across() == 1
                && i.tiles_down() == 1
                && i.tile_w <= base.tile_w
                && i.tile_h <= base.tile_h)
    };
    // The channels are the optical paths of the largest size.
    let mut paths: Vec<(String, ChannelInfo)> = Vec::new();
    if base.samples == 1 {
        for (_, i) in &volumes {
            if i.width == base.width
                && i.height == base.height
                && i.samples == 1
                && i.bits == base.bits
                && !paths.iter().any(|(p, _)| *p == i.path)
            {
                let info = ChannelInfo {
                    name: i
                        .path_name
                        .clone()
                        .unwrap_or_else(|| format!("Channel {}", paths.len() + 1)),
                    excitation_nm: i.excitation_nm,
                    emission_nm: i.emission_nm,
                    stain: i.stain.clone(),
                    ..Default::default()
                };
                paths.push((i.path.clone(), info));
            }
        }
    }
    if paths.len() < 2 && base.bits == 8 {
        // One picture: one instance per size (other focal planes or optical
        // paths are left out).
        let mut seen = std::collections::HashSet::new();
        volumes.retain(|(_, i)| {
            i.samples == base.samples
                && i.bits == base.bits
                && same_tiles(i)
                && seen.insert(i.width)
        });
        return (volumes.into_iter().map(|v| vec![v]).collect(), None);
    }
    let mut levels: Vec<Vec<Option<File>>> = Vec::new();
    let mut sizes: Vec<(u64, u64)> = Vec::new();
    for (src, i) in volumes {
        let Some(c) = paths.iter().position(|(p, _)| *p == i.path) else {
            continue;
        };
        if i.samples != 1 || i.bits != base.bits || !same_tiles(&i) {
            continue;
        }
        let size = (i.width, i.height);
        let l = sizes.iter().position(|s| *s == size).unwrap_or_else(|| {
            sizes.push(size);
            levels.push((0..paths.len()).map(|_| None).collect());
            sizes.len() - 1
        });
        if levels[l][c].is_none() {
            levels[l][c] = Some((src, i));
        }
    }
    // A size that lacks a channel cannot stand in for the whole slide.
    let levels = levels
        .into_iter()
        .filter_map(|l| l.into_iter().collect::<Option<Vec<_>>>())
        .collect();
    let names = paths.into_iter().map(|(_, info)| info).collect();
    (levels, Some(names))
}

/// A DICOM WSI series as a [`TileSource`].
pub struct DicomSlide {
    info: SlideInfo,
    /// Levels, largest first; each holds one instance per channel (one in
    /// all for a plain picture).
    levels: Vec<Vec<Level>>,
    associated: Vec<(String, Level)>,
}

impl DicomSlide {
    /// Open a series from its instances (in any order). Label, overview and
    /// thumbnail instances become associated images; other instances that
    /// are not part of the pyramid are left out.
    pub fn open_sources(name: &str, sources: Vec<Arc<dyn ByteSource>>) -> Result<Self> {
        if sources.is_empty() {
            return Err(bad(format!("{name}: no DICOM files")));
        }
        for s in &sources {
            s.one_of(sources.len());
        }
        let on_demand = ON_DEMAND.load(std::sync::atomic::Ordering::Relaxed);
        // Headers in parallel: each is a request or two. A multiplexed
        // series can have hundreds of files.
        let mut parsed: Vec<Result<Instance>> = Vec::with_capacity(sources.len());
        for some in sources.chunks(crate::OPEN_AT_ONCE) {
            std::thread::scope(|s| {
                let handles: Vec<_> = some
                    .iter()
                    .map(|src| s.spawn(move || Instance::read(src.as_ref(), on_demand)))
                    .collect();
                parsed.extend(handles.into_iter().map(|h| {
                    h.join()
                        .unwrap_or_else(|_| Err(bad("header reader panicked")))
                }));
            });
        }
        let mut volumes: Vec<(Arc<dyn ByteSource>, Instance)> = Vec::new();
        let mut assoc: Vec<(String, Arc<dyn ByteSource>, Instance)> = Vec::new();
        let mut first_err = None;
        for (src, p) in sources.into_iter().zip(parsed) {
            match p {
                Ok(i) => match i.kind.as_str() {
                    "LABEL" => assoc.push(("label".into(), src, i)),
                    "OVERVIEW" => assoc.push(("macro".into(), src, i)),
                    "THUMBNAIL" => assoc.push(("thumbnail".into(), src, i)),
                    _ => volumes.push((src, i)),
                },
                Err(e) => {
                    first_err.get_or_insert(e);
                }
            }
        }
        if volumes.is_empty() {
            return Err(first_err.unwrap_or_else(|| bad(format!("{name}: no pyramid levels"))));
        }
        let (sorted, names) = pyramid(volumes);
        let Some(base) = sorted.first().map(|l| l[0].1.clone()) else {
            return Err(bad(format!("{name}: no complete pyramid level")));
        };
        // An image in one frame is its own only tile, whatever its shape.
        let tile_size = if sorted.iter().flatten().all(|(_, i)| i.frames == 1) {
            base.tile_w.max(base.tile_h)
        } else if base.tile_w == base.tile_h {
            base.tile_w
        } else {
            return Err(unsupported(format!(
                "{}x{} tiles (Patina needs square tiles)",
                base.tile_w, base.tile_h
            )));
        };
        let mut levels = Vec::new();
        let mut walks = Vec::new();
        for planes in sorted {
            let mut level = Vec::with_capacity(planes.len());
            for (src, inst) in planes {
                let l = Level::open(src, inst);
                // A multiplexed slide's levels are walked when asked for.
                if !on_demand {
                    l.frames()?;
                    if names.is_none() {
                        walks.extend(l.walk_job()?);
                    }
                }
                level.push(l);
            }
            levels.push(level);
        }
        let mut associated = Vec::new();
        for (n, src, inst) in assoc {
            if associated.iter().any(|(a, _): &(String, Level)| *a == n)
                || inst.frames != 1
                || inst.bits != 8
            {
                continue;
            }
            let l = Level::open(src, inst);
            if !on_demand {
                walks.extend(l.walk_job()?);
            }
            associated.push((n, l));
        }
        // Smallest first: the overview levels are ready almost at once.
        walks.sort_by_key(|(s, _, _)| s.len());
        start_walks(walks)?;
        let base_w = base.width as f64;
        let info = SlideInfo {
            name: name.to_owned(),
            levels: levels
                .iter()
                .map(|l| LevelInfo {
                    width: l[0].inst.width,
                    height: l[0].inst.height,
                    downsample: base_w / l[0].inst.width as f64,
                })
                .collect(),
            tile_size,
            microns_per_pixel: base
                .mm_per_px
                .filter(|mm| *mm <= MAX_MM_PER_PX)
                .map(|mm| mm * 1000.0),
            vendor: base.manufacturer.clone().or_else(|| Some("DICOM".into())),
            associated: associated.iter().map(|(n, _)| n.clone()).collect(),
            channels: match names {
                None => Channels::Rgb,
                Some(channels) => Channels::Multi {
                    pixel_type: if base.bits == 16 {
                        PixelType::U16
                    } else {
                        PixelType::U8
                    },
                    channels,
                },
            },
        };
        Ok(Self {
            info,
            levels,
            associated,
        })
    }

    fn decode(level: &Level, frame: u64) -> Result<Vec<u8>> {
        let (off, len) = level.frame(frame)?;
        let raw = level.src.read_at(off, len as usize)?;
        let i = &level.inst;
        let (w, h) = (i.tile_w as usize, i.tile_h as usize);
        let px: Vec<u8> = match i.codec {
            Codec::Native => raw,
            Codec::Jpeg => decode_jpeg(raw, i.samples, i.rgb_jpeg)?.0,
            Codec::J2k => decode_j2k(&raw, i)?,
        };
        if px.len() < w * h * i.pixel_bytes() {
            return Err(bad(format!("frame {frame} decoded short")));
        }
        Ok(px)
    }

    fn level(&self, key: TileKey) -> Result<&[Level]> {
        let level = self
            .levels
            .get(key.level as usize)
            .ok_or_else(|| PatinaError::NotFound(format!("level {}", key.level)))?;
        let i = &level[0].inst;
        if key.col >= i.tiles_across() || key.row >= i.tiles_down() {
            return Err(PatinaError::NotFound(format!(
                "tile {},{} of level {}",
                key.col, key.row, key.level
            )));
        }
        Ok(level)
    }

    /// Size of tile `key` in pixels, cropped at the slide's edge.
    fn tile_extent(&self, key: TileKey, i: &Instance) -> (usize, usize) {
        let w = u64::from(i.tile_w).min(i.width - key.col * u64::from(i.tile_w));
        let h = u64::from(i.tile_h).min(i.height - key.row * u64::from(i.tile_h));
        (w as usize, h as usize)
    }

    /// One channel's samples for tile `key`, little-endian.
    fn plane(&self, key: TileKey, level: &Level) -> Result<Vec<u8>> {
        let i = &level.inst;
        let (w, h) = self.tile_extent(key, i);
        let n = i.pixel_bytes();
        let Some(frame) = level.frames()?.inst.frame_at(key.col, key.row) else {
            return Ok(vec![0; w * h * n]);
        };
        let px = Self::decode(level, frame)?;
        let stride = i.tile_w as usize * n;
        let mut out = Vec::with_capacity(w * h * n);
        for row in px.chunks_exact(stride).take(h) {
            out.extend_from_slice(&row[..w * n]);
        }
        Ok(out)
    }

    /// Tile `key` with only `channels`, read side by side.
    fn planes(&self, key: TileKey, pixel_type: PixelType, channels: &[u32]) -> Result<Tile> {
        let level = self.level(key)?;
        let wanted = channels
            .iter()
            .map(|c| {
                level
                    .get(*c as usize)
                    .ok_or_else(|| PatinaError::NotFound(format!("channel {c}")))
            })
            .collect::<Result<Vec<_>>>()?;
        let planes = if let [one] = wanted[..] {
            vec![self.plane(key, one)?]
        } else {
            std::thread::scope(|s| {
                let reads: Vec<_> = wanted
                    .iter()
                    .map(|l| s.spawn(move || self.plane(key, l)))
                    .collect();
                reads
                    .into_iter()
                    .map(|r| {
                        r.join()
                            .unwrap_or_else(|_| Err(bad("tile reader panicked")))
                    })
                    .collect::<Result<Vec<_>>>()
            })?
        };
        let (w, h) = self.tile_extent(key, &level[0].inst);
        Ok(Tile {
            width: w as u32,
            height: h as u32,
            data: TileData::Channels {
                pixel_type,
                channels: channels.to_vec(),
                planes,
            },
        })
    }
}

/// Decode a JPEG frame to RGB or grey samples.
fn decode_jpeg(mut data: Vec<u8>, samples: u32, rgb: bool) -> Result<(Vec<u8>, usize, usize)> {
    use zune_jpeg::JpegDecoder;
    use zune_jpeg::zune_core::bytestream::ZCursor;
    use zune_jpeg::zune_core::colorspace::ColorSpace;
    use zune_jpeg::zune_core::options::DecoderOptions;
    if rgb && samples == 3 {
        crate::tiff::mark_jpeg_rgb(&mut data);
    }
    let space = if samples == 1 {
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
    Ok((px, w, h))
}

/// Decode a JPEG 2000 frame to RGB or grey samples. With photometric
/// `YBR_FULL*` the samples are YCbCr; unless the codestream applies its own
/// colour transform they are turned into RGB here.
fn decode_j2k(raw: &[u8], inst: &Instance) -> Result<Vec<u8>> {
    let format = match (inst.samples, inst.bits) {
        (1, 16) => j2k_core::PixelFormat::Gray16,
        (1, _) => j2k_core::PixelFormat::Gray8,
        _ => j2k_core::PixelFormat::Rgb8,
    };
    let (mut px, ..) = crate::jpeg2000::decode(raw, format)?;
    if format == j2k_core::PixelFormat::Rgb8
        && !crate::jpeg2000::glass_where_empty(&mut px)
        && inst.ybr_j2k
        && !crate::tiff::codestream_mct(raw)
    {
        crate::tiff::ycbcr_to_rgb(&mut px);
    }
    Ok(px)
}

/// Samples (`samples` per pixel, rows of `src_w`) to RGBA, cropped to
/// `w` x `h`.
fn to_rgba(px: &[u8], samples: u32, src_w: usize, w: usize, h: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(w * h * 4);
    let s = samples as usize;
    for y in 0..h {
        for x in 0..w {
            let i = (y * src_w + x) * s;
            if s >= 3 {
                out.extend_from_slice(&[px[i], px[i + 1], px[i + 2], 255]);
            } else {
                out.extend_from_slice(&[px[i], px[i], px[i], 255]);
            }
        }
    }
    out
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl TileSource for DicomSlide {
    fn info(&self) -> &SlideInfo {
        &self.info
    }

    async fn tile(&self, key: TileKey) -> Result<Tile> {
        if let Channels::Multi {
            pixel_type,
            channels,
        } = &self.info.channels
        {
            let all: Vec<u32> = (0..channels.len() as u32).collect();
            return self.planes(key, *pixel_type, &all);
        }
        let level = &self.level(key)?[0];
        let i = &level.inst;
        let (w, h) = self.tile_extent(key, i);
        let Some(frame) = level.frames()?.inst.frame_at(key.col, key.row) else {
            // A sparse level with no frame here: empty glass.
            return Ok(Tile::rgba(w as u32, h as u32, vec![255; w * h * 4]));
        };
        let px = Self::decode(level, frame)?;
        Ok(Tile::rgba(
            w as u32,
            h as u32,
            to_rgba(&px, i.samples, i.tile_w as usize, w, h),
        ))
    }

    async fn tile_channels(&self, key: TileKey, channels: &[u32]) -> Result<Tile> {
        match &self.info.channels {
            Channels::Multi { pixel_type, .. } => self.planes(key, *pixel_type, channels),
            Channels::Rgb => self.tile(key).await,
        }
    }

    async fn associated(&self, name: &str) -> Result<Tile> {
        let (_, level) = self
            .associated
            .iter()
            .find(|(n, _)| n == name)
            .ok_or_else(|| PatinaError::NotFound(format!("associated image {name}")))?;
        let i = &level.inst;
        let (off, len) = level.frame(0)?;
        let raw = level.src.read_at(off, len as usize)?;
        let (px, w, h) = match i.codec {
            Codec::Native => (raw, i.tile_w as usize, i.tile_h as usize),
            Codec::Jpeg => decode_jpeg(raw, i.samples, i.rgb_jpeg)?,
            Codec::J2k => (decode_j2k(&raw, i)?, i.tile_w as usize, i.tile_h as usize),
        };
        let (w, h) = (w.min(i.width as usize), h.min(i.height as usize));
        Ok(Tile::rgba(
            w as u32,
            h as u32,
            to_rgba(&px, i.samples, w, w, h),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::MemorySource;

    /// Write a small DICOM WSI instance: explicit VR little endian
    /// dataset, `frames` given as already-coded frames (encapsulated when
    /// `ts` is compressed).
    pub(crate) fn instance(
        ts: &str,
        kind: &str,
        size: (u32, u32),
        tile: u32,
        frames: &[Vec<u8>],
    ) -> Vec<u8> {
        instance_of(ts, kind, size, tile, frames, None)
    }

    /// Like [`instance`]; with `marker` (path identifier, name) a 16-bit
    /// monochrome one for that optical path.
    fn instance_of(
        ts: &str,
        kind: &str,
        size: (u32, u32),
        tile: u32,
        frames: &[Vec<u8>],
        marker: Option<(&str, &str)>,
    ) -> Vec<u8> {
        fn el(out: &mut Vec<u8>, g: u16, e: u16, vr: &[u8; 2], v: &[u8]) {
            out.extend_from_slice(&g.to_le_bytes());
            out.extend_from_slice(&e.to_le_bytes());
            out.extend_from_slice(vr);
            let long = matches!(vr, b"OB" | b"OW" | b"SQ" | b"UN" | b"UT");
            if long {
                out.extend_from_slice(&[0, 0]);
                out.extend_from_slice(&(v.len() as u32).to_le_bytes());
            } else {
                out.extend_from_slice(&(v.len() as u16).to_le_bytes());
            }
            out.extend_from_slice(v);
        }
        fn pad(s: &str) -> Vec<u8> {
            let mut v = s.as_bytes().to_vec();
            if v.len() % 2 == 1 {
                v.push(b' ');
            }
            v
        }
        fn padz(s: &str) -> Vec<u8> {
            let mut v = s.as_bytes().to_vec();
            if v.len() % 2 == 1 {
                v.push(0);
            }
            v
        }
        let mut out = vec![0u8; 128];
        out.extend_from_slice(b"DICM");
        let mut meta = Vec::new();
        el(&mut meta, 0x0002, 0x0010, b"UI", &padz(ts));
        el(
            &mut out,
            0x0002,
            0x0000,
            b"UL",
            &(meta.len() as u32).to_le_bytes(),
        );
        out.extend_from_slice(&meta);
        el(
            &mut out,
            0x0008,
            0x0008,
            b"CS",
            &pad(&format!("ORIGINAL\\PRIMARY\\{kind}\\NONE")),
        );
        el(&mut out, 0x0008, 0x0070, b"LO", &pad("Patina test"));
        el(&mut out, 0x0020, 0x9311, b"CS", &pad("TILED_FULL"));
        let (samples, pi, bits) = match marker {
            None => (3u16, "RGB", 8u16),
            Some(_) => (1, "MONOCHROME2", 16),
        };
        el(&mut out, 0x0028, 0x0002, b"US", &samples.to_le_bytes());
        el(&mut out, 0x0028, 0x0004, b"CS", &pad(pi));
        el(
            &mut out,
            0x0028,
            0x0008,
            b"IS",
            &pad(&frames.len().to_string()),
        );
        el(
            &mut out,
            0x0028,
            0x0010,
            b"US",
            &(tile as u16).to_le_bytes(),
        );
        el(
            &mut out,
            0x0028,
            0x0011,
            b"US",
            &(tile as u16).to_le_bytes(),
        );
        el(&mut out, 0x0028, 0x0100, b"US", &bits.to_le_bytes());
        el(&mut out, 0x0048, 0x0006, b"UL", &size.0.to_le_bytes());
        el(&mut out, 0x0048, 0x0007, b"UL", &size.1.to_le_bytes());
        if let Some((id, name)) = marker {
            let mut path = Vec::new();
            el(&mut path, 0x0048, 0x0106, b"SH", &pad(id));
            el(&mut path, 0x0048, 0x0107, b"ST", &pad(name));
            let mut item = vec![0xFE, 0xFF, 0x00, 0xE0];
            item.extend_from_slice(&(path.len() as u32).to_le_bytes());
            item.extend_from_slice(&path);
            el(&mut out, 0x0048, 0x0105, b"SQ", &item);
            el(&mut out, 0x0020, 0x0013, b"IS", &pad(id));
        }
        // Shared functional groups > pixel measures > pixel spacing, as
        // undefined-length sequences and items.
        let mut spacing = Vec::new();
        el(
            &mut spacing,
            0x0028,
            0x0030,
            b"DS",
            &pad("0.00025\\0.00025"),
        );
        let seq = |inner: &[u8]| {
            let mut s = Vec::new();
            s.extend_from_slice(&[0xFE, 0xFF, 0x00, 0xE0]);
            s.extend_from_slice(&UNDEFINED.to_le_bytes());
            s.extend_from_slice(inner);
            s.extend_from_slice(&[0xFE, 0xFF, 0x0D, 0xE0, 0, 0, 0, 0]);
            s
        };
        let mut measures = Vec::new();
        measures.extend_from_slice(&0x0028u16.to_le_bytes());
        measures.extend_from_slice(&0x9110u16.to_le_bytes());
        measures.extend_from_slice(b"SQ\0\0");
        measures.extend_from_slice(&UNDEFINED.to_le_bytes());
        measures.extend_from_slice(&seq(&spacing));
        measures.extend_from_slice(&[0xFE, 0xFF, 0xDD, 0xE0, 0, 0, 0, 0]);
        out.extend_from_slice(&0x5200u16.to_le_bytes());
        out.extend_from_slice(&0x9229u16.to_le_bytes());
        out.extend_from_slice(b"SQ\0\0");
        out.extend_from_slice(&UNDEFINED.to_le_bytes());
        out.extend_from_slice(&seq(&measures));
        out.extend_from_slice(&[0xFE, 0xFF, 0xDD, 0xE0, 0, 0, 0, 0]);
        if ts == TS_EXPLICIT {
            let all: Vec<u8> = frames.concat();
            el(&mut out, 0x7FE0, 0x0010, b"OB", &all);
        } else {
            out.extend_from_slice(&0x7FE0u16.to_le_bytes());
            out.extend_from_slice(&0x0010u16.to_le_bytes());
            out.extend_from_slice(b"OB\0\0");
            out.extend_from_slice(&UNDEFINED.to_le_bytes());
            // Empty Basic Offset Table, as IDC writes it.
            out.extend_from_slice(&[0xFE, 0xFF, 0x00, 0xE0, 0, 0, 0, 0]);
            for f in frames {
                let mut f = f.clone();
                if f.len() % 2 == 1 {
                    f.push(0);
                }
                out.extend_from_slice(&[0xFE, 0xFF, 0x00, 0xE0]);
                out.extend_from_slice(&(f.len() as u32).to_le_bytes());
                out.extend_from_slice(&f);
            }
            out.extend_from_slice(&[0xFE, 0xFF, 0xDD, 0xE0, 0, 0, 0, 0]);
        }
        out
    }

    /// A flat RGB frame of one colour.
    fn flat(tile: u32, rgb: [u8; 3]) -> Vec<u8> {
        rgb.repeat((tile * tile) as usize)
    }

    fn src(name: &str, bytes: Vec<u8>) -> Arc<dyn ByteSource> {
        Arc::new(MemorySource::new(name, bytes))
    }

    #[test]
    fn reads_an_uncompressed_two_level_series() {
        // Base 20 x 12 in 8-pixel tiles: 3 x 2 frames; level 1 10 x 6: one.
        let base_frames: Vec<Vec<u8>> = (0..6u8).map(|i| flat(8, [i * 40, 10, 200])).collect();
        let base = instance(TS_EXPLICIT, "VOLUME", (20, 12), 8, &base_frames);
        let low = instance(TS_EXPLICIT, "VOLUME", (10, 6), 8, &[flat(8, [1, 2, 3])]);
        let label = instance(TS_EXPLICIT, "LABEL", (8, 8), 8, &[flat(8, [9, 9, 9])]);
        let s = DicomSlide::open_sources(
            "series",
            vec![
                src("low.dcm", low),
                src("base.dcm", base),
                src("label.dcm", label),
            ],
        )
        .unwrap();
        let info = s.info();
        assert_eq!(info.levels.len(), 2);
        assert_eq!((info.width(), info.height()), (20, 12));
        assert_eq!(info.levels[1].downsample, 2.0);
        assert_eq!(info.tile_size, 8);
        assert!((info.microns_per_pixel.unwrap() - 0.25).abs() < 1e-9);
        assert_eq!(info.vendor.as_deref(), Some("Patina test"));
        assert_eq!(info.associated, ["label"]);
        // Tile (2, 1) is frame 5, cropped to 4 x 4 at the corner.
        let t = pollster::block_on(s.tile(TileKey::new(0, 2, 1))).unwrap();
        assert_eq!((t.width, t.height), (4, 4));
        let patina_types::TileData::Rgba8(px) = t.data else {
            panic!()
        };
        assert_eq!(&px[..4], &[200, 10, 200, 255]);
        let l = pollster::block_on(s.associated("label")).unwrap();
        assert_eq!((l.width, l.height), (8, 8));
    }

    #[test]
    fn one_file_per_marker_becomes_channels() {
        let flat16 = |v: u16| v.to_le_bytes().repeat(64);
        let file = |size, frames: &[Vec<u8>], id, name| {
            instance_of(TS_EXPLICIT, "VOLUME", size, 8, frames, Some((id, name)))
        };
        // 12 x 8 in two tiles, and a 6 x 4 level; CD8 comes first in the
        // folder but second by number.
        let cd8 = file((12, 8), &[flat16(5000), flat16(6000)], "2", "CD8");
        let dna = file((12, 8), &[flat16(100), flat16(200)], "1", "DNA");
        let cd8_low = file((6, 4), &[flat16(5500)], "2", "CD8");
        let dna_low = file((6, 4), &[flat16(150)], "1", "DNA");
        // A size only one marker has is not a level.
        let stray = file((3, 2), &[flat16(1)], "1", "DNA");
        let s = DicomSlide::open_sources(
            "series",
            vec![
                src("a.dcm", cd8),
                src("b.dcm", stray),
                src("c.dcm", dna_low),
                src("d.dcm", dna),
                src("e.dcm", cd8_low),
            ],
        )
        .unwrap();
        let info = s.info();
        assert_eq!(info.levels.len(), 2);
        let Channels::Multi {
            pixel_type,
            channels,
        } = &info.channels
        else {
            panic!("{:?}", info.channels)
        };
        assert_eq!(*pixel_type, PixelType::U16);
        let names: Vec<_> = channels.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["DNA", "CD8"]);
        let first = |t: &Tile, plane: usize| {
            let TileData::Channels { planes, .. } = &t.data else {
                panic!()
            };
            assert_eq!(planes[plane].len(), (t.width * t.height * 2) as usize);
            u16::from_le_bytes([planes[plane][0], planes[plane][1]])
        };
        let t = pollster::block_on(s.tile(TileKey::new(0, 1, 0))).unwrap();
        assert_eq!((t.width, t.height), (4, 8));
        assert_eq!((first(&t, 0), first(&t, 1)), (200, 6000));
        let t = pollster::block_on(s.tile_channels(TileKey::new(1, 0, 0), &[1])).unwrap();
        assert_eq!((t.width, t.height, first(&t, 0)), (6, 4, 5500));
        assert!(pollster::block_on(s.tile_channels(TileKey::new(0, 0, 0), &[2])).is_err());
    }

    #[test]
    fn walks_encapsulated_frames_without_an_offset_table() {
        // JPEG frames: real ones, encoded here, one colour each.
        let jpeg = |rgb: [u8; 3]| {
            let mut out = Vec::new();
            let enc = jpeg_encoder::Encoder::new(&mut out, 95);
            enc.encode(&flat(16, rgb), 16, 16, jpeg_encoder::ColorType::Rgb)
                .unwrap();
            out
        };
        let frames: Vec<Vec<u8>> = [[250, 0, 0], [0, 250, 0], [0, 0, 250], [250, 250, 250]]
            .into_iter()
            .map(jpeg)
            .collect();
        // The JPEGs here are YCbCr; say so.
        let bytes = instance(TS_JPEG_BASELINE, "VOLUME", (32, 32), 16, &frames);
        let bytes = replace_pi(bytes);
        let s = DicomSlide::open_sources("s", vec![src("b.dcm", bytes)]).unwrap();
        for (i, want) in [[250u8, 0, 0], [0, 250, 0], [0, 0, 250], [250, 250, 250]]
            .iter()
            .enumerate()
        {
            let t =
                pollster::block_on(s.tile(TileKey::new(0, i as u64 % 2, i as u64 / 2))).unwrap();
            let patina_types::TileData::Rgba8(px) = t.data else {
                panic!()
            };
            for c in 0..3 {
                assert!(
                    (i32::from(px[c]) - i32::from(want[c])).abs() < 8,
                    "tile {i}: {:?} vs {want:?}",
                    &px[..3]
                );
            }
        }
    }

    /// Photometric "RGB" to "YBR_FULL_422" (same length), for JPEGs that
    /// are YCbCr.
    /// Fill in the empty offset table of `file`, whose frames are `frames`.
    fn with_table(mut file: Vec<u8>, offsets: &[u32]) -> Vec<u8> {
        let empty = [0xFE, 0xFF, 0x00, 0xE0, 0, 0, 0, 0];
        let at = file.windows(8).rposition(|w| w == empty).unwrap();
        let table: Vec<u8> = offsets.iter().flat_map(|o| o.to_le_bytes()).collect();
        file[at + 4..at + 8].copy_from_slice(&(table.len() as u32).to_le_bytes());
        file.splice(at + 8..at + 8, table);
        file
    }

    #[test]
    fn a_basic_offset_table_saves_the_walk() {
        let jpeg = |c: [u8; 3]| {
            let mut out = Vec::new();
            jpeg_encoder::Encoder::new(&mut out, 95)
                .encode(&flat(32, c), 32, 32, jpeg_encoder::ColorType::Rgb)
                .unwrap();
            if out.len() % 2 == 1 {
                out.push(0);
            }
            out
        };
        let frames = [jpeg([200, 0, 0]), jpeg([0, 200, 0]), jpeg([0, 0, 200])];
        let file = replace_pi(instance(TS_JPEG_BASELINE, "VOLUME", (96, 32), 32, &frames));
        let mut at = 0;
        let offsets: Vec<u32> = frames
            .iter()
            .map(|f| {
                let o = at;
                at += f.len() as u32 + 8;
                o
            })
            .collect();
        let read = |bytes: Vec<u8>| {
            let s = src("a.dcm", bytes);
            let i = Instance::read(s.as_ref(), false).unwrap();
            let (index, walk) = frame_index(&s, &i).unwrap();
            (walk, index.snapshot())
        };
        let (walk, found) = read(with_table(file.clone(), &offsets));
        assert!(!walk);
        assert_eq!(
            found.iter().map(|f| f.1 as usize).collect::<Vec<_>>(),
            frames.iter().map(Vec::len).collect::<Vec<_>>()
        );
        let slide =
            DicomSlide::open_sources("t", vec![src("a.dcm", with_table(file.clone(), &offsets))])
                .unwrap();
        let TileData::Rgba8(px) = pollster::block_on(slide.tile(TileKey::new(0, 2, 0)))
            .unwrap()
            .data
        else {
            panic!("rgba")
        };
        assert!(px[2] > 150 && px[0] < 60, "the blue frame: {:?}", &px[..4]);
        // Offsets that wrapped, or too few of them: walked as before.
        assert!(read(with_table(file.clone(), &[0, 900, 100])).0);
        assert!(read(with_table(file, &offsets[..2])).0);
    }

    #[test]
    fn a_level_opens_without_reading_about_its_frames() {
        // An offset table of 1 MB before the pixel data, as in a big level.
        let mut file = instance(
            TS_EXPLICIT,
            "VOLUME",
            (32, 16),
            16,
            &[flat(16, [200, 0, 0]), flat(16, [0, 0, 200])],
        );
        let at = file
            .windows(6)
            .rposition(|w| w == [0xE0, 0x7F, 0x10, 0x00, b'O', b'B'])
            .unwrap();
        let mut table = vec![0xE0, 0x7F, 0x01, 0x00, b'O', b'V', 0, 0];
        table.extend_from_slice(&(1u32 << 20).to_le_bytes());
        table.resize(12 + (1 << 20), 0);
        file.splice(at..at, table);
        let s = src("a.dcm", file);
        let brief = Instance::read(s.as_ref(), true).unwrap();
        let whole = Instance::read(s.as_ref(), false).unwrap();
        assert!(brief.brief && !whole.brief);
        assert_eq!((brief.width, brief.frames), (whole.width, whole.frames));
        assert_eq!(brief.mm_per_px, whole.mm_per_px);
        let level = Level::open(s.clone(), brief);
        let (off, len) = level.frame(1).unwrap();
        assert_eq!(s.read_at(off, len as usize).unwrap(), flat(16, [0, 0, 200]));
    }

    fn replace_pi(mut b: Vec<u8>) -> Vec<u8> {
        let tag = [0x28, 0x00, 0x04, 0x00, b'C', b'S'];
        let i = b.windows(6).position(|w| w == tag).unwrap();
        // Rewrite the element with the longer value: rebuild the buffer.
        let old_len = usize::from(u16::from_le_bytes([b[i + 6], b[i + 7]]));
        let new = b"YBR_FULL_422";
        let mut out = b[..i + 6].to_vec();
        out.extend_from_slice(&(new.len() as u16).to_le_bytes());
        out.extend_from_slice(new);
        out.extend_from_slice(&b[i + 8 + old_len..]);
        b = out;
        b
    }

    #[test]
    fn rejects_what_it_cannot_read() {
        assert!(!is_dicom(b"II*\0"));
        let e = DicomSlide::open_sources("x", vec![src("x", vec![0; 200])])
            .err()
            .unwrap();
        assert!(e.to_string().contains("DICM"), "{e}");
    }
}
