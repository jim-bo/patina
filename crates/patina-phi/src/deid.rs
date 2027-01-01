//! De-identified copies (Phase 10c): a new file written from a signed-off
//! slide's answers ([`CopyPlan`]). The original is only ever read.
//!
//! - **Pyramid tiles are copied byte for byte**, except tiles a redaction
//!   region touches, which are decoded, blacked out and encoded again.
//! - **A blackout is solid zeros in every channel and every zoom level**,
//!   widened by [`MARGIN`] pixels of each level (a zoom level blends
//!   neighbours, so a tight box would leave a faint edge of the writing).
//!   In JPEG tiles it is widened to whole 16 x 16 blocks (the largest unit
//!   JPEG encodes together), so nothing of the writing rings into the
//!   pixels beside it.
//! - **Associated images** (label, macro, thumbnail) are left out unless
//!   the reviewer answered `keep`, and always when anything is blacked
//!   out: they are small pictures of the same glass. `crop` leaves the image out too, until
//!   cropping is built, and the result says so.
//! - **Metadata is rebuilt from an allowlist**: image layout, compression,
//!   resolution and colour tags. The Aperio description keeps its header
//!   and the fields in [`APERIO_KEEP`]; OME-XML loses people, instruments'
//!   serials, dates and annotations; any other description, and any other
//!   text tag, comes across only when the reviewer answered `keep`. A field
//!   answered `strip` never comes across.
//! - **Verified before it is offered**: the PHI check runs on the copy and
//!   must find nothing in its metadata the reviewer did not keep, and no
//!   label or macro image they did not keep; every tile of every image
//!   written is compared with the original's, and every blacked-out area
//!   is read back and must be empty; the original's size and modification
//!   time are checked unchanged. A copy that fails is deleted.
//!
//! An OME-Zarr folder is copied as OME-Zarr ([`crate::deid_zarr`]).
//!
//! Otherwise supported: pyramidal TIFF and Aperio SVS (classic or BigTIFF, either
//! byte order) and OME-TIFF without associated images. The copy is always
//! a little-endian BigTIFF; tiles whose stored samples depend on the
//! file's byte order are encoded again, losslessly, when the original is
//! big-endian. NDPI, MRXS, DICOM, TIFFs of several same-size pages without
//! OME-XML, and the rest are refused with the reason.

use std::collections::BTreeMap;
use std::io::{BufWriter, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use patina_core::review_sheet::CopyPlan;
use patina_slide::{Image, OmeTiffSlide, RawValue, SampleKind, Tiff};
use serde::{Deserialize, Serialize};

use crate::{Report, Severity};

/// The profile written into the copy's record.
pub const PROFILE: &str = "patina-basic-1";

/// Aperio description fields that identify no one and that readers use.
pub const APERIO_KEEP: &[&str] = &[
    "AppMag",
    "MPP",
    "StripeWidth",
    "OriginalWidth",
    "OriginalHeight",
    "Exposure Time",
    "Exposure Scale",
    "Gamma",
    "Filtered",
    "Focus Offset",
    "ICC Profile",
];

/// Tags copied as they are.
const ALLOWED: &[u16] = &[
    254,   // NewSubfileType
    256,   // ImageWidth
    257,   // ImageLength
    258,   // BitsPerSample
    259,   // Compression
    262,   // PhotometricInterpretation
    266,   // FillOrder
    274,   // Orientation
    277,   // SamplesPerPixel
    278,   // RowsPerStrip
    282,   // XResolution
    283,   // YResolution
    284,   // PlanarConfiguration
    296,   // ResolutionUnit
    317,   // Predictor
    322,   // TileWidth
    323,   // TileLength
    338,   // ExtraSamples
    339,   // SampleFormat
    530,   // YCbCrSubSampling
    531,   // YCbCrPositioning
    532,   // ReferenceBlackWhite
    32997, // ImageDepth
];
const DESCRIPTION: u16 = 270;
const STRIP_OFFSETS: u16 = 273;
const STRIP_COUNTS: u16 = 279;
const TILE_OFFSETS: u16 = 324;
const TILE_COUNTS: u16 = 325;
const SUB_IFDS: u16 = 330;
const JPEG_TABLES: u16 = 347;
const ICC: u16 = 34675;
const NDPI_MARKER: u16 = 65420;

/// How far a blackout reaches past the drawn box, in pixels of each level.
pub const MARGIN: u64 = 3;

/// The namespace of the annotation that records a copy's blackouts.
pub const BLACKOUT_NAMESPACE: &str = "patina.bio/Blackout";

/// What making a copy did.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CopyReport {
    pub path: String,
    /// Vendor fields carried into the copy's OME-XML as original metadata,
    /// by key, with the original's inventory location (for the check of
    /// the copy; not shown).
    #[serde(skip)]
    pub carried: BTreeMap<String, String>,
    pub profile: String,
    pub bytes: u64,
    /// IFDs written, and left out with why.
    pub images_kept: usize,
    pub images_dropped: Vec<String>,
    /// Metadata fields left out, by inventory location.
    pub fields_dropped: Vec<String>,
    /// Tiles copied byte for byte, and tiles redacted and encoded again.
    pub tiles_copied: usize,
    pub tiles_redacted: usize,
    /// Things worth saying, such as "the macro was dropped: cropping is not
    /// built yet".
    pub notes: Vec<String>,
    /// Regions blacked out. A copy with any needs a second person's look.
    pub blackouts: usize,
    /// Other slides of the same case with nothing blacked out, by name:
    /// an image of the same glass can show the same writing.
    pub related: Vec<String>,
    /// The PHI check of the copy.
    pub check: Option<Report>,
}

type R<T> = Result<T, String>;

fn e(x: impl std::fmt::Display) -> String {
    x.to_string()
}

/// One entry of an IFD being written.
struct Entry {
    tag: u16,
    typ: u16,
    count: u64,
    data: Vec<u8>,
}

fn type_size(typ: u16) -> usize {
    match typ {
        1 | 2 | 6 | 7 => 1,
        3 | 8 => 2,
        4 | 9 | 11 | 13 => 4,
        _ => 8,
    }
}

/// A numeric tag value back in its own type, little-endian.
fn numbers(tag: u16, typ: u16, v: &[f64]) -> Option<Entry> {
    let mut data = Vec::new();
    for &x in v {
        match typ {
            1 => data.push(x as u8),
            6 => data.push(x as i8 as u8),
            3 => data.extend((x as u16).to_le_bytes()),
            8 => data.extend((x as i16).to_le_bytes()),
            4 | 13 => data.extend((x as u32).to_le_bytes()),
            9 => data.extend((x as i32).to_le_bytes()),
            16 | 18 => data.extend((x as u64).to_le_bytes()),
            17 => data.extend((x as i64).to_le_bytes()),
            11 => data.extend((x as f32).to_le_bytes()),
            12 => data.extend(x.to_le_bytes()),
            5 | 10 => {
                // The largest power-of-ten denominator that keeps the
                // numerator in range.
                let mut den: u64 = 1;
                while den < 1_000_000 && (x.abs() * (den * 10) as f64) < f64::from(i32::MAX) {
                    den *= 10;
                }
                let num = (x * den as f64).round();
                if typ == 5 {
                    data.extend((num.max(0.0) as u32).to_le_bytes());
                } else {
                    data.extend((num as i32).to_le_bytes());
                }
                data.extend((den as u32).to_le_bytes());
            }
            _ => return None,
        }
    }
    Some(Entry {
        tag,
        typ,
        count: v.len() as u64,
        data,
    })
}

fn ascii(tag: u16, s: &str) -> Entry {
    let mut data = s.as_bytes().to_vec();
    data.push(0);
    Entry {
        tag,
        typ: 2,
        count: data.len() as u64,
        data,
    }
}

fn u64s(tag: u16, v: &[u64]) -> Entry {
    Entry {
        tag,
        typ: 16,
        count: v.len() as u64,
        data: v.iter().flat_map(|x| x.to_le_bytes()).collect(),
    }
}

/// The Aperio description with only allowed and kept fields; the header
/// stays unless answered `strip`.
fn aperio(loc: &str, d: &str, plan: &CopyPlan, dropped: &mut Vec<String>) -> String {
    let mut parts = d.trim().split('|');
    let header = parts.next().unwrap_or("").trim();
    let mut out = if plan
        .strip
        .iter()
        .any(|s| s == &format!("{loc}/aperio/header"))
    {
        dropped.push(format!("{loc}/aperio/header"));
        "Aperio Image Library".to_owned()
    } else {
        header.to_owned()
    };
    for p in parts {
        let (k, _) = p.split_once('=').unwrap_or((p, ""));
        let k = k.trim();
        let at = format!("{loc}/aperio/{k}");
        let kept = plan.keep.contains(&at) || APERIO_KEEP.contains(&k);
        if kept && !plan.strip.contains(&at) {
            out.push('|');
            out.push_str(p.trim());
        } else {
            dropped.push(at);
        }
    }
    out
}

/// OME-XML without people, dates, serial numbers and annotations.
fn scrub_ome(xml: &str) -> String {
    let rules: &[(&str, &str)] = &[
        (r"(?s)<Experimenter\b.*?(/>|</Experimenter>)", ""),
        (r"(?s)<ExperimenterGroup\b.*?(/>|</ExperimenterGroup>)", ""),
        (r"(?s)<ExperimenterRef\b[^>]*/>", ""),
        (r"(?s)<ExperimenterGroupRef\b[^>]*/>", ""),
        (
            r"(?s)<StructuredAnnotations\b.*?</StructuredAnnotations>",
            "",
        ),
        (r"(?s)<StructuredAnnotations\b[^>]*/>", ""),
        (r"(?s)<AnnotationRef\b[^>]*/>", ""),
        (r"(?s)<AcquisitionDate>.*?</AcquisitionDate>", ""),
        (r"(?s)<Description>.*?</Description>", ""),
        (
            r#"\s(SerialNumber|LotNumber|Manufacturer|Model)="[^"]*""#,
            "",
        ),
        (r#"(<Image\b[^>]*?\sName=)"[^"]*""#, r#"$1"image""#),
    ];
    let mut s = xml.to_owned();
    for (pat, with) in rules {
        let re = regex::Regex::new(pat).expect("OME scrub regex");
        s = re.replace_all(&s, *with).into_owned();
    }
    s
}

/// The plan's regions as whole level-0 pixels `[x, y, width, height]`,
/// for the record a copy carries of what was blacked out.
pub(crate) fn boxes(plan: &CopyPlan) -> Vec<[u64; 4]> {
    plan.redact
        .iter()
        .map(|b| {
            let (x, y) = (b[0].floor().max(0.0) as u64, b[1].floor().max(0.0) as u64);
            let (r, d) = (b[2].ceil().max(0.0) as u64, b[3].ceil().max(0.0) as u64);
            [x, y, r.saturating_sub(x), d.saturating_sub(y)]
        })
        .collect()
}

/// `xml` with a record of the blackouts as an OME `XMLAnnotation`: that
/// pixels were zeroed, and where, never what was there. Unchanged when the
/// plan blacks nothing out.
fn blackout_record(xml: &str, plan: &CopyPlan) -> R<String> {
    if plan.redact.is_empty() {
        return Ok(xml.to_owned());
    }
    let mut note = format!(
        "<XMLAnnotation ID=\"Annotation:Blackout\" Namespace=\"{BLACKOUT_NAMESPACE}\">\
         <Value><Blackout Fill=\"zero\" Margin=\"{MARGIN}\">"
    );
    for [x, y, w, h] in boxes(plan) {
        note.push_str(&format!(
            "<Box X=\"{x}\" Y=\"{y}\" Width=\"{w}\" Height=\"{h}\"/>"
        ));
    }
    note.push_str("</Blackout></Value></XMLAnnotation>");
    // The schema allows one StructuredAnnotations, after the images and
    // before any ROI.
    let (at, note) = if let Some(at) = xml.find("</StructuredAnnotations>") {
        (at, note)
    } else {
        let place = regex::Regex::new(r"<ROI\b|</OME\s*>").expect("OME record regex");
        let at = place
            .find(xml)
            .ok_or("the blackouts could not be recorded in the copy's OME-XML")?
            .start();
        (
            at,
            format!("<StructuredAnnotations>{note}</StructuredAnnotations>"),
        )
    };
    Ok(format!("{}{note}{}", &xml[..at], &xml[at..]))
}

/// The pixel size in an Aperio description (`|MPP = 0.2520|`).
fn aperio_mpp(desc: &str) -> Option<f64> {
    if !desc.trim_start().starts_with("Aperio") {
        return None;
    }
    desc.split('|')
        .filter_map(|f| f.split_once('='))
        .find(|(k, _)| k.trim() == "MPP")
        .and_then(|(_, v)| v.trim().parse::<f64>().ok())
        .filter(|m| (0.01..=100.0).contains(m))
}

fn ome_type(k: SampleKind) -> &'static str {
    match k {
        SampleKind::U8 => "uint8",
        SampleKind::U16 => "uint16",
        SampleKind::U32 => "uint32",
        SampleKind::I8 => "int8",
        SampleKind::I16 => "int16",
        SampleKind::I32 => "int32",
        SampleKind::F32 => "float",
        SampleKind::F64 => "double",
    }
}

/// Text that is not text: control characters other than tab and line
/// breaks, or bytes that were not UTF-8.
fn is_binary(s: &str) -> bool {
    s.chars()
        .any(|c| c == '\u{FFFD}' || (c.is_control() && !matches!(c, '\t' | '\n' | '\r')))
}

/// Escaped for XML, less any character XML 1.0 does not allow.
pub(crate) fn xml_attr(s: &str) -> String {
    s.chars()
        .filter(|&c| {
            matches!(c, '\t' | '\n' | '\r')
                || matches!(c as u32, 0x20..=0xD7FF | 0xE000..=0xFFFD | 0x10000..=0x10FFFF)
        })
        .collect::<String>()
        .replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Fresh OME-XML for a converted copy: one Image per IFD in the main
/// chain (the slide, then kept label or macro), with name, size, sample
/// type and pixel size, and nothing else.
fn ome_xml(images: &[(String, Image, Option<f64>)], original: &BTreeMap<String, String>) -> String {
    let mut x = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\
         <OME xmlns=\"http://www.openmicroscopy.org/Schemas/OME/2016-06\" \
         xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\" \
         xsi:schemaLocation=\"http://www.openmicroscopy.org/Schemas/OME/2016-06 http://www.openmicroscopy.org/Schemas/OME/2016-06/ome.xsd\" \
         Creator=\"Patina de-identified copy\">",
    );
    for (i, (name, img, mpp)) in images.iter().enumerate() {
        let spp = img.samples_per_pixel;
        let size = match mpp {
            Some(m) => format!(
                " PhysicalSizeX=\"{m}\" PhysicalSizeXUnit=\"µm\" PhysicalSizeY=\"{m}\" PhysicalSizeYUnit=\"µm\""
            ),
            None => String::new(),
        };
        let interleaved = if spp > 1 { " Interleaved=\"true\"" } else { "" };
        x.push_str(&format!(
            "<Image ID=\"Image:{i}\" Name=\"{}\"><Pixels ID=\"Pixels:{i}\" DimensionOrder=\"XYCZT\" \
             Type=\"{}\" SizeX=\"{}\" SizeY=\"{}\" SizeC=\"{spp}\" SizeZ=\"1\" SizeT=\"1\"{interleaved}{size}>\
             <Channel ID=\"Channel:{i}:0\" SamplesPerPixel=\"{spp}\"><LightPath/></Channel>\
             <TiffData IFD=\"{i}\" PlaneCount=\"1\"/></Pixels></Image>",
            xml_attr(name),
            ome_type(img.sample),
            img.width,
            img.height,
        ));
    }
    if !original.is_empty() {
        // As Bio-Formats writes a file's original metadata, so QuPath and
        // other OME readers show it.
        x.push_str("<StructuredAnnotations>");
        for (i, (k, v)) in original.iter().enumerate() {
            x.push_str(&format!(
                "<XMLAnnotation ID=\"Annotation:{i}\" Namespace=\"openmicroscopy.org/OriginalMetadata\">\
                 <Value><OriginalMetadata><Key>{}</Key><Value>{}</Value></OriginalMetadata></Value></XMLAnnotation>",
                xml_attr(k),
                xml_attr(v)
            ));
        }
        x.push_str("</StructuredAnnotations>");
    }
    x.push_str("</OME>");
    x
}

/// The original's vendor metadata to carry into the copy: every text field
/// of the first image (TIFF tags, the Aperio description's fields, vendor
/// XML) that the PHI check passed, or that it flagged and the reviewer
/// answered `keep`. Anything answered `strip` is left out. Keys are readable (`Date`, `TIFF tag 306`) and
/// unique; `report.carried` maps each back to its location.
fn vendor_metadata(
    src: &Path,
    plan: &CopyPlan,
    rules: &crate::rules::Rules,
    report: &mut CopyReport,
) -> BTreeMap<String, String> {
    let (_, items) = crate::inventory::scan(src);
    let flagged = flagged_in_original(src, rules);
    let mut out = BTreeMap::new();
    for it in items {
        let Some(rest) = it.location.strip_prefix("tiff/ifd[0]/") else {
            continue;
        };
        let Some(v) = it.value.text() else { continue };
        if matches!(it.value, crate::inventory::ItemValue::Number(_)) {
            // Layout numbers (sizes, offsets) are in the TIFF itself.
            continue;
        }
        if is_binary(v) {
            // Binary blobs read as text (an ICC profile in tag 34675):
            // meaningless as metadata, and not valid XML text.
            continue;
        }
        // Stripped, or flagged and not kept by the reviewer: left out.
        if plan.strip.contains(&it.location)
            || (flagged.contains(&it.location) && !plan.keep.contains(&it.location))
        {
            continue;
        }
        let mut key = if let Some((_, k)) = rest.split_once("/aperio/") {
            k.to_owned()
        } else if let Some(t) = rest
            .strip_prefix("tag ")
            .filter(|t| t.parse::<u16>().is_ok())
        {
            format!("TIFF tag {t}")
        } else {
            rest.to_owned()
        };
        if key == "header" {
            key = "Aperio header".into();
        }
        if out.contains_key(&key) {
            key = rest.to_owned();
        }
        report.carried.insert(key.clone(), it.location.clone());
        out.insert(key, v.to_owned());
    }
    out
}

/// Locations the PHI check flags in the original, unclassified fields
/// included (each is an item on the decision sheet).
fn flagged_in_original(
    src: &Path,
    rules: &crate::rules::Rules,
) -> std::collections::BTreeSet<String> {
    crate::check(src, rules)
        .findings
        .into_iter()
        .map(|f| f.location)
        .collect()
}

/// Black out `rect` (chunk pixels, `[x0, y0, x1, y1)`) in a decoded chunk.
pub(crate) fn blank(buf: &mut [u8], row_bytes: usize, px_bytes: usize, rect: [u64; 4]) {
    for y in rect[1]..rect[3] {
        let row = y as usize * row_bytes;
        let a = row + rect[0] as usize * px_bytes;
        let b = (row + rect[2] as usize * px_bytes).min(buf.len());
        if a < b {
            buf[a..b].fill(0);
        }
    }
}

/// How one pyramid level is cut into chunks, and the size of the slide it
/// shows: what placing a blackout needs, for TIFF and Zarr alike.
pub(crate) struct Grid {
    pub width: u64,
    pub height: u64,
    pub chunk_width: u64,
    pub chunk_height: u64,
    /// Rows this chunk holds (a last strip may be short).
    pub rows: u64,
    /// Pixels a side that the codec encodes together.
    pub block: u64,
    /// Level-0 width and height, whose pixels regions are in.
    pub base: (u64, u64),
}

impl Grid {
    fn tiff(img: &Image, base: &Image, cy: u64) -> Self {
        Self {
            width: img.width,
            height: img.height,
            chunk_width: img.chunk_width,
            chunk_height: img.chunk_height,
            rows: img.rows_in_chunk(cy),
            block: if img.compression == 7 { 16 } else { 1 },
            base: (base.width, base.height),
        }
    }

    fn scale(&self) -> (f64, f64) {
        (
            self.base.0 as f64 / self.width as f64,
            self.base.1 as f64 / self.height as f64,
        )
    }

    /// The parts of chunk (`cx`, `cy`) to black out, in chunk pixels: each
    /// region scaled to this level, widened by [`MARGIN`] and to whole
    /// blocks. A region that reaches the image's right or bottom edge runs
    /// on over the chunk's padding, which often repeats the edge pixels.
    pub fn hits(&self, redact: &[[f64; 4]], cx: u64, cy: u64) -> Vec<[u64; 4]> {
        let (sx, sy) = self.scale();
        let (x0, y0) = (cx * self.chunk_width, cy * self.chunk_height);
        let block = self.block;
        // One axis: from `lo..hi` in level-0 pixels to the chunk's pixels.
        let span = |lo: f64, hi: f64, scale: f64, size: u64, at: u64, len: u64| {
            // Off the image altogether.
            if hi <= 0.0 || lo >= size as f64 * scale {
                return None;
            }
            let a = ((lo / scale).floor().max(0.0) as u64).saturating_sub(MARGIN);
            let b = (hi / scale).ceil() as u64 + MARGIN;
            let b = if b >= size { u64::MAX } else { b };
            let a = a.saturating_sub(at) / block * block;
            let b = b
                .saturating_sub(at)
                .min(len)
                .next_multiple_of(block)
                .min(len);
            (a < b).then_some((a, b))
        };
        redact
            .iter()
            .filter_map(|r| {
                let (l, rr) = span(r[0], r[2], sx, self.width, x0, self.chunk_width)?;
                let (t, b) = span(r[1], r[3], sy, self.height, y0, self.rows)?;
                Some([l, t, rr, b])
            })
            .collect()
    }

    /// The pixels of a chunk (`px` bytes each) outside `hits` are as they
    /// were, or in JPEG close to it.
    pub fn same_outside(
        &self,
        a: &[u8],
        b: &[u8],
        px: usize,
        hits: &[[u64; 4]],
        jpeg: bool,
    ) -> R<()> {
        if a.len() != b.len() {
            return Err("has a different size".into());
        }
        let row_bytes = self.chunk_width as usize * px;
        let (mut off, mut n) = (0u64, 0u64);
        let rows = a.chunks_exact(row_bytes).zip(b.chunks_exact(row_bytes));
        for (y, (ra, rb)) in rows.enumerate() {
            for (x, (qa, qb)) in ra.chunks_exact(px).zip(rb.chunks_exact(px)).enumerate() {
                let (x, y) = (x as u64, y as u64);
                if hits
                    .iter()
                    .any(|h| x >= h[0] && x < h[2] && y >= h[1] && y < h[3])
                {
                    continue;
                }
                if jpeg {
                    let d = qa.iter().zip(qb).map(|(p, q)| u64::from(p.abs_diff(*q)));
                    off += d.sum::<u64>();
                    n += px as u64;
                } else if qa != qb {
                    return Err("differs outside the blacked-out area".into());
                }
            }
        }
        // Encoding a JPEG again moves pixels a little; a wrong colour space
        // or a shifted tile moves them a lot.
        if n > 0 && off as f64 / n as f64 > 8.0 {
            return Err("differs outside the blacked-out area".into());
        }
        Ok(())
    }

    /// Every pixel of a chunk that lies in a drawn region is black, to
    /// `most`. Worked out from each pixel's own place on the slide, not
    /// from the boxes that were written, so that a mistake there shows here.
    pub fn empty_inside(
        &self,
        px: &[u8],
        n: usize,
        redact: &[[f64; 4]],
        cx: u64,
        cy: u64,
        most: u8,
    ) -> R<()> {
        let (sx, sy) = self.scale();
        for (y, row) in px.chunks_exact(self.chunk_width as usize * n).enumerate() {
            let gy = cy * self.chunk_height + y as u64;
            let (t, b) = (gy as f64 * sy, (gy + 1) as f64 * sy);
            for r in redact.iter().filter(|r| b > r[1] && t < r[3]) {
                for (x, p) in row.chunks_exact(n).enumerate() {
                    let gx = cx * self.chunk_width + x as u64;
                    let (l, rr) = (gx as f64 * sx, (gx + 1) as f64 * sx);
                    if rr > r[0] && l < r[2] && p.iter().any(|&v| v > most) {
                        return Err("has a blacked-out area that is not empty".into());
                    }
                }
            }
        }
        Ok(())
    }
}

/// TIFF predictor 2 on little-endian samples: each sample less the one a
/// pixel before it.
fn horizontal(buf: &mut [u8], spp: usize, size: usize, row_bytes: usize) {
    for row in buf.chunks_exact_mut(row_bytes) {
        for i in (spp..row.len() / size).rev() {
            // Borrow byte by byte, so one loop serves every sample size.
            let mut borrow = 0i16;
            for b in 0..size {
                let d =
                    i16::from(row[i * size + b]) - i16::from(row[(i - spp) * size + b]) - borrow;
                borrow = i16::from(d < 0);
                row[i * size + b] = d.rem_euclid(256) as u8;
            }
        }
    }
}

/// TIFF predictor 3 on little-endian floats: each row's bytes in planes,
/// most significant first, then byte differences.
fn floating(buf: &mut [u8], spp: usize, size: usize, row_bytes: usize) {
    let mut tmp = vec![0u8; row_bytes];
    for row in buf.chunks_exact_mut(row_bytes) {
        let n = row.len() / size;
        for i in 0..n {
            for b in 0..size {
                tmp[b * n + i] = row[i * size + (size - 1 - b)];
            }
        }
        for i in (spp..tmp.len()).rev() {
            tmp[i] = tmp[i].wrapping_sub(tmp[i - spp]);
        }
        row.copy_from_slice(&tmp);
    }
}

/// The chroma subsampling of a JPEG stream: the first component's sampling
/// factors in its frame header.
fn jpeg_sampling(j: &[u8]) -> Option<(u8, u8)> {
    let mut i = 2;
    while i + 12 <= j.len() && j[i] == 0xFF {
        let len = usize::from(u16::from_be_bytes([j[i + 2], j[i + 3]]));
        if matches!(j[i + 1], 0xC0..=0xC2) {
            return Some((j[i + 11] >> 4, j[i + 11] & 15));
        }
        i += 2 + len;
    }
    None
}

/// Encode a decoded chunk (little-endian samples) again in the image's own
/// compression and predictor. `was` is the chunk as stored: a JPEG keeps
/// its chroma subsampling, which libtiff insists is the same in every tile.
fn encode(img: &Image, raw: &[u8], was: &[u8], w: u64, h: u64) -> R<Vec<u8>> {
    let spp = img.chunk_samples();
    let row_bytes = img.chunk_row_bytes();
    let mut buf = std::borrow::Cow::Borrowed(raw);
    if img.compression != 7 {
        match img.predictor {
            1 => {}
            2 if img.sample.bytes() <= 4 => {
                horizontal(buf.to_mut(), spp, img.sample.bytes(), row_bytes);
            }
            3 => floating(buf.to_mut(), spp, img.sample.bytes(), row_bytes),
            p => {
                return Err(format!(
                    "blacking out tiles stored with predictor {p} is not built yet"
                ));
            }
        }
    }
    match img.compression {
        1 => Ok(buf.into_owned()),
        5 => weezl::encode::Encoder::with_tiff_size_switch(weezl::BitOrder::Msb, 8)
            .encode(&buf)
            .map_err(e),
        8 | 32946 => {
            let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
            z.write_all(&buf).map_err(e)?;
            z.finish().map_err(e)
        }
        50000 => zstd::bulk::compress(&buf, 3).map_err(e),
        7 if img.sample == SampleKind::U8 && matches!(spp, 1 | 3) => {
            let mut out = Vec::new();
            let mut enc = jpeg_encoder::Encoder::new(&mut out, 90);
            use jpeg_encoder::SamplingFactor as F;
            enc.set_sampling_factor(match jpeg_sampling(was) {
                _ if spp == 1 => F::F_1_1,
                Some((1, 1)) => F::F_1_1,
                Some((2, 1)) => F::F_2_1,
                Some((1, 2)) => F::F_1_2,
                Some((2, 2)) => F::F_2_2,
                other => {
                    return Err(format!(
                        "blacking out JPEG tiles with sampling {other:?} is not built yet"
                    ));
                }
            });
            // Photometric RGB stores R, G, B as they are: no colour
            // conversion, which "Ycbcr" input means to the encoder.
            let ct = match (spp, img.photometric) {
                (1, _) => jpeg_encoder::ColorType::Luma,
                (_, 2) => jpeg_encoder::ColorType::Ycbcr,
                _ => jpeg_encoder::ColorType::Rgb,
            };
            enc.encode(raw, w as u16, h as u16, ct).map_err(e)?;
            Ok(out)
        }
        c => Err(format!(
            "blacking out tiles stored with compression {c}{} is not built yet",
            if matches!(c, 33003 | 33005 | 34712) {
                " (JPEG 2000)"
            } else {
                ""
            }
        )),
    }
}

/// True when a chunk's stored bytes mean something else in a little-endian
/// file: samples of more than one byte from a big-endian file, unless the
/// codec has an order of its own (JPEG 2000; the floating-point predictor).
fn order_matters(tiff: &Tiff, img: &Image) -> bool {
    !tiff.little_endian()
        && img.sample.bytes() > 1
        && img.predictor != 3
        && !matches!(img.compression, 7 | 33003 | 33005 | 34712)
}

/// One image written: its IFD in the original and in the copy, and whether
/// the plan's blackouts apply to it.
struct Pair {
    src: u64,
    dst: u64,
    redact: bool,
}

struct Writer {
    out: BufWriter<std::fs::File>,
    pos: u64,
}

impl Writer {
    fn write(&mut self, b: &[u8]) -> R<u64> {
        let at = self.pos;
        self.out.write_all(b).map_err(e)?;
        self.pos += b.len() as u64;
        Ok(at)
    }

    /// Pad to an even offset, as TIFF asks of values and IFDs.
    fn align(&mut self) -> R<()> {
        if self.pos % 2 == 1 {
            self.write(&[0])?;
        }
        Ok(())
    }

    fn patch(&mut self, at: u64, v: u64) -> R<()> {
        self.out.seek(SeekFrom::Start(at)).map_err(e)?;
        self.out.write_all(&v.to_le_bytes()).map_err(e)?;
        self.out.seek(SeekFrom::Start(self.pos)).map_err(e)?;
        Ok(())
    }

    /// Write an IFD and its out-of-line values; returns its offset and
    /// where its next-IFD pointer sits.
    fn ifd(&mut self, mut entries: Vec<Entry>) -> R<(u64, u64)> {
        entries.sort_by_key(|en| en.tag);
        entries.dedup_by_key(|en| en.tag);
        let mut where_: Vec<Option<u64>> = Vec::new();
        for en in &entries {
            if en.data.len() > 8 {
                self.align()?;
                where_.push(Some(self.write(&en.data)?));
            } else {
                where_.push(None);
            }
        }
        self.align()?;
        let at = self.pos;
        let mut b = Vec::with_capacity(8 + entries.len() * 20 + 8);
        b.extend((entries.len() as u64).to_le_bytes());
        for (en, w) in entries.iter().zip(&where_) {
            b.extend(en.tag.to_le_bytes());
            b.extend(en.typ.to_le_bytes());
            b.extend(en.count.to_le_bytes());
            match w {
                Some(off) => b.extend(off.to_le_bytes()),
                None => {
                    let mut v = en.data.clone();
                    v.resize(8, 0);
                    b.extend(v);
                }
            }
        }
        let next = at + b.len() as u64;
        b.extend(0u64.to_le_bytes());
        self.write(&b)?;
        Ok((at, next))
    }
}

/// Everything about one source IFD the writer needs.
struct Source<'a> {
    name: String,
    off: u64,
    tags: Vec<&'a patina_slide::RawTag>,
}

/// Make the copy at `dst`. Fails, leaving nothing at `dst`, when the
/// format is not supported or the check of the copy fails.
pub fn copy(src: &Path, dst: &Path, plan: &CopyPlan, rules: &crate::rules::Rules) -> R<CopyReport> {
    if src.canonicalize().ok() == dst.canonicalize().ok() && dst.exists() {
        return Err("the copy cannot overwrite the original".into());
    }
    if crate::deid_zarr::is_zarr(src) {
        return copy_zarr(src, dst, plan, rules);
    }
    let before = std::fs::metadata(src).map_err(e)?;
    let result = write_copy(src, dst, plan, rules).and_then(|(mut r, pairs)| {
        verify_check(src, dst, plan, rules, &mut r)?;
        verify_pixels(src, dst, plan, &pairs)?;
        Ok(r)
    });
    let after = std::fs::metadata(src).map_err(e)?;
    let unchanged = before.len() == after.len() && before.modified().ok() == after.modified().ok();
    finish(result, unchanged, || {
        let _ = std::fs::remove_file(dst);
    })
}

const CHANGED: &str = "the original changed while the copy was made; try again";

/// The report of a good copy; a bad one is deleted with `remove`.
fn finish(result: R<CopyReport>, unchanged: bool, remove: impl FnOnce()) -> R<CopyReport> {
    let result = result.and_then(|r| {
        if unchanged {
            Ok(r)
        } else {
            Err(CHANGED.into())
        }
    });
    if result.is_err() {
        remove();
    }
    result
}

/// [`copy`] for an OME-Zarr folder, written as a new OME-Zarr folder.
fn copy_zarr(
    src: &Path,
    dst: &Path,
    plan: &CopyPlan,
    rules: &crate::rules::Rules,
) -> R<CopyReport> {
    // A failed copy's folder is deleted, so it must be this copy's own.
    if dst.exists() {
        return Err("there is already something where the copy would go".into());
    }
    let state = || {
        let f = crate::fingerprint(src);
        (f.size, f.head_sha256, f.attrs_sha256)
    };
    let before = state();
    let flagged = flagged_in_original(src, rules);
    let result = crate::deid_zarr::write(src, dst, plan, &flagged).and_then(|(mut r, files)| {
        verify_check(src, dst, plan, rules, &mut r)?;
        crate::deid_zarr::verify(src, dst, plan, &files)?;
        Ok(r)
    });
    finish(result, before == state(), || {
        let _ = std::fs::remove_dir_all(dst);
    })
}

fn write_copy(
    src: &Path,
    dst: &Path,
    plan: &CopyPlan,
    rules: &crate::rules::Rules,
) -> R<(CopyReport, Vec<Pair>)> {
    let ext = src
        .extension()
        .and_then(|x| x.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if !matches!(ext.as_str(), "svs" | "tif" | "tiff" | "btf" | "tf8") {
        return Err(format!(
            "de-identified copies of .{ext} files are not built yet (SVS and TIFF only)"
        ));
    }
    let tiff = Tiff::open(src).map_err(e)?;
    let dump = tiff.dump().map_err(e)?;
    if dump.iter().any(|t| t.tag == NDPI_MARKER) {
        return Err("de-identified copies of NDPI files are not built yet".into());
    }
    let ifds = tiff.ifd_offsets().map_err(e)?;
    let slide = OmeTiffSlide::from_tiff(Tiff::open(src).map_err(e)?).map_err(e)?;
    if slide.is_file_set() {
        return Err(
            "this slide's channels are spread over several OME-TIFF files; de-identified copies of such a set are not built yet"
                .into(),
        );
    }
    let assoc: BTreeMap<u64, String> = slide
        .associated_ifds()
        .iter()
        .map(|(n, o)| (*o, n.clone()))
        .collect();
    let first_desc = tiff.description(ifds[0]).map_err(e)?.unwrap_or_default();
    let ome = first_desc.contains("<OME");
    let blackout = !plan.redact.is_empty();
    let base = tiff.image(ifds[0]).map_err(e)?;
    if ome && blackout {
        // A box is drawn on the image the reviewer saw. Any other image in
        // the file shows some other field, unseen, at some other scale.
        let doc = roxmltree::Document::parse(&first_desc).map_err(e)?;
        let images = doc.descendants().filter(|n| n.has_tag_name("Image"));
        let mut same = true;
        for &off in &ifds {
            let i = tiff.image(off).map_err(e)?;
            same &= (i.width, i.height) == (base.width, base.height);
        }
        if images.count() > 1 || !same {
            return Err(
                "this OME-TIFF holds more than one image, and the boxes were drawn on only one of them; blacking out part of such a file is not built yet"
                    .into(),
            );
        }
    }
    let chain: Vec<u64> = slide.chain_level_ifds().unwrap_or_default().to_vec();
    let mut report = CopyReport {
        path: dst.display().to_string(),
        profile: PROFILE.into(),
        ..Default::default()
    };
    // Which main-chain IFDs to keep: pyramid levels (or OME planes), and
    // associated images the reviewer kept.
    let mut levels = Vec::new();
    let mut extras: Vec<(String, Source)> = Vec::new();
    for (i, &off) in ifds.iter().enumerate() {
        let name = format!("ifd[{i}]");
        let src_of = |name: String| Source {
            tags: dump.iter().filter(|t| t.ifd == name).collect(),
            name,
            off,
        };
        if i > 0 && !ome {
            let page = tiff.image(off).map_err(e)?;
            if (page.width, page.height) == (base.width, base.height) {
                // Channels, most likely: one would be read as the slide and
                // the rest lost or taken for zoom levels.
                return Err(
                    "this TIFF has several pages of the same size and no OME-XML to say what they are (channels, perhaps), so a copy could lose some; convert it to OME-TIFF first"
                        .into(),
                );
            }
        }
        if let Some(kind) = assoc.get(&off) {
            let mut kept = plan.keep_images.contains(kind);
            if kept && blackout {
                kept = false;
                report.notes.push(format!(
                    "The {kind} image was left out although it was answered keep: it can show what was blacked out."
                ));
            }
            if ome && !kept {
                return Err(format!(
                    "this OME-TIFF holds a {kind} image; leaving it out of an OME-TIFF is not built yet"
                ));
            }
            if plan.crop_images.contains(kind) {
                report.notes.push(format!(
                    "The {kind} image was left out: cropping to tissue is not built yet."
                ));
            }
            if !kept {
                report.images_dropped.push(format!("{kind} ({name})"));
            } else if ome {
                levels.push(src_of(name));
            } else {
                extras.push((kind.clone(), src_of(name)));
            }
            continue;
        }
        if i > 0 && !ome && !chain.contains(&off) {
            // An extra image the reader does not show: leave out.
            report.images_dropped.push(name);
            continue;
        }
        levels.push(src_of(name));
    }
    let mut pairs = Vec::new();

    let file = std::fs::File::create(dst).map_err(e)?;
    let mut w = Writer {
        out: BufWriter::with_capacity(1 << 20, file),
        pos: 0,
    };
    w.write(b"II")?;
    w.write(&43u16.to_le_bytes())?;
    w.write(&8u16.to_le_bytes())?;
    w.write(&0u16.to_le_bytes())?;
    let mut next_ptr = w.write(&0u64.to_le_bytes())?;
    if ome {
        // Already OME-TIFF: the same layout, OME-XML scrubbed.
        for s in &levels {
            let img = tiff.image(s.off).map_err(e)?;
            let mut subs = Vec::new();
            for (j, &so) in img.sub_ifds.iter().enumerate() {
                let sname = format!("{}/sub[{j}]", s.name);
                let sub = Source {
                    tags: dump.iter().filter(|t| t.ifd == sname).collect(),
                    name: sname,
                    off: so,
                };
                let (at, _) = write_ifd(
                    &tiff,
                    &mut w,
                    &sub,
                    &base,
                    plan,
                    &mut report,
                    &mut pairs,
                    IfdOpts {
                        subs: None,
                        desc: Desc::Drop,
                        subfile: None,
                        redact: true,
                        kept_text: false,
                    },
                )?;
                subs.push(at);
            }
            let (at, next) = write_ifd(
                &tiff,
                &mut w,
                s,
                &base,
                plan,
                &mut report,
                &mut pairs,
                IfdOpts {
                    subs: Some(&subs),
                    desc: Desc::Source,
                    subfile: None,
                    redact: true,
                    kept_text: false,
                },
            )?;
            w.patch(next_ptr, at)?;
            next_ptr = next;
            report.images_kept += 1;
        }
    } else {
        // SVS or plain TIFF becomes OME-TIFF: the full-resolution image
        // with its levels as SubIFDs, kept associated images after it, and
        // OME-XML that holds only the layout and the pixel size.
        let mpp = aperio_mpp(&first_desc).or_else(|| tiff.mpp(ifds[0]).ok().flatten());
        // A plain name: the file's generated id can look like a number
        // to the PHI check, and says nothing anyway.
        let stem = "slide".to_owned();
        let mut images = vec![(stem, base.clone(), mpp)];
        for (kind, x) in &extras {
            images.push((kind.clone(), tiff.image(x.off).map_err(e)?, None));
        }
        let original = vendor_metadata(src, plan, rules, &mut report);
        let xml = blackout_record(&ome_xml(&images, &original), plan)?;
        let mut subs = Vec::new();
        for l in levels.iter().skip(1) {
            let (at, _) = write_ifd(
                &tiff,
                &mut w,
                l,
                &base,
                plan,
                &mut report,
                &mut pairs,
                IfdOpts {
                    subs: None,
                    desc: Desc::Drop,
                    subfile: Some(1),
                    redact: true,
                    kept_text: false,
                },
            )?;
            subs.push(at);
            report.images_kept += 1;
        }
        let (at, next) = write_ifd(
            &tiff,
            &mut w,
            &levels[0],
            &base,
            plan,
            &mut report,
            &mut pairs,
            IfdOpts {
                subs: Some(&subs),
                desc: Desc::Set(xml),
                subfile: Some(0),
                redact: true,
                kept_text: false,
            },
        )?;
        w.patch(next_ptr, at)?;
        next_ptr = next;
        report.images_kept += 1;
        for (_, x) in &extras {
            let (at, next) = write_ifd(
                &tiff,
                &mut w,
                x,
                &base,
                plan,
                &mut report,
                &mut pairs,
                IfdOpts {
                    subs: None,
                    desc: Desc::Drop,
                    subfile: Some(0),
                    redact: false,
                    kept_text: false,
                },
            )?;
            w.patch(next_ptr, at)?;
            next_ptr = next;
            report.images_kept += 1;
        }
        // Report the Aperio fields that did not come across.
        if first_desc.trim().starts_with("Aperio") {
            aperio(
                &format!("tiff/ifd[0]/tag {DESCRIPTION}"),
                &first_desc,
                &CopyPlan::default(),
                &mut report.fields_dropped,
            );
        }
        report.notes.push("Written as OME-TIFF: the pyramid's tiles as they were, new OME-XML with the image size and pixel size, and the vendor metadata (less what was stripped) as original metadata.".into());
    }
    w.out.flush().map_err(e)?;
    report.bytes = w.pos;
    let carried: std::collections::BTreeSet<&String> = report.carried.values().collect();
    let dropped: Vec<String> = report
        .fields_dropped
        .iter()
        .filter(|f| !carried.contains(f))
        .cloned()
        .collect();
    report.fields_dropped = dropped;
    report.fields_dropped.sort();
    report.fields_dropped.dedup();
    Ok((report, pairs))
}

/// What to do with an IFD's description.
enum Desc {
    /// Rebuild it from the source's (Aperio allowlist, OME scrub, or kept).
    Source,
    /// Write this instead (the copy's own OME-XML).
    Set(String),
    /// Leave it out.
    Drop,
}

struct IfdOpts<'a> {
    subs: Option<&'a [u64]>,
    desc: Desc,
    /// NewSubfileType to write instead of the source's.
    subfile: Option<u32>,
    /// Apply the plan's redaction regions (pyramid levels only).
    redact: bool,
    /// Carry other text tags the reviewer kept (not into a new OME-TIFF,
    /// whose metadata is its OME-XML).
    kept_text: bool,
}

#[allow(clippy::too_many_arguments)]
fn write_ifd(
    tiff: &Tiff,
    w: &mut Writer,
    s: &Source,
    base: &Image,
    plan: &CopyPlan,
    report: &mut CopyReport,
    pairs: &mut Vec<Pair>,
    o: IfdOpts,
) -> R<(u64, u64)> {
    let subs = o.subs;
    let img = tiff.image(s.off).map_err(e)?;
    let mut entries = Vec::new();
    let loc = |tag: u16| format!("tiff/{}/tag {tag}", s.name);
    for t in &s.tags {
        let at = loc(t.tag);
        if t.tag == 254 && o.subfile.is_some() {
            continue;
        }
        if ALLOWED.contains(&t.tag) {
            if let RawValue::Numbers(v) = &t.value
                && let Some(en) = numbers(t.tag, t.typ, v)
            {
                entries.push(en);
            }
            continue;
        }
        match t.tag {
            DESCRIPTION | STRIP_OFFSETS | STRIP_COUNTS | TILE_OFFSETS | TILE_COUNTS | SUB_IFDS => {}
            JPEG_TABLES => {}
            ICC => {
                if let RawValue::Bytes(b) = &t.value {
                    entries.push(Entry {
                        tag: ICC,
                        typ: 7,
                        count: b.len() as u64,
                        data: b.clone(),
                    });
                }
            }
            _ => {
                // Any other text tag only when the reviewer kept it.
                match &t.value {
                    RawValue::Text(v)
                        if o.kept_text && plan.keep.contains(&at) && !plan.strip.contains(&at) =>
                    {
                        entries.push(ascii(t.tag, &v.join("\n")));
                    }
                    _ => report.fields_dropped.push(at),
                }
            }
        }
    }
    if let Some(t) = &img.jpeg_tables {
        entries.push(Entry {
            tag: JPEG_TABLES,
            typ: 7,
            count: t.len() as u64,
            data: t.clone(),
        });
    }
    if let Some(n) = o.subfile {
        entries.extend(numbers(254, 4, &[f64::from(n)]));
    }
    // ImageDescription.
    let source_desc = match o.desc {
        Desc::Source => tiff.description(s.off).map_err(e)?,
        Desc::Set(x) => {
            entries.push(ascii(DESCRIPTION, &x));
            None
        }
        Desc::Drop => {
            if tiff
                .description(s.off)
                .map_err(e)?
                .is_some_and(|d| !d.trim().is_empty())
            {
                report.fields_dropped.push(loc(DESCRIPTION));
            }
            None
        }
    };
    if let Some(d) = source_desc {
        let at = loc(DESCRIPTION);
        let t = d.trim();
        if t.starts_with("Aperio") || (t.contains('|') && t.contains(" = ")) {
            entries.push(ascii(
                DESCRIPTION,
                &aperio(&at, t, plan, &mut report.fields_dropped),
            ));
        } else if t.contains("<OME") {
            entries.push(ascii(DESCRIPTION, &blackout_record(&scrub_ome(t), plan)?));
            report.notes.push(
                "OME-XML kept without people, dates, serial numbers, descriptions and annotations."
                    .into(),
            );
        } else if !t.is_empty() && plan.keep.contains(&at) && !plan.strip.contains(&at) {
            entries.push(ascii(DESCRIPTION, t));
        } else if !t.is_empty() {
            report.fields_dropped.push(at);
        }
    }
    // The chunks: copied, or redacted and encoded again.
    let swap = order_matters(tiff, &img);
    let redact: &[[f64; 4]] = if o.redact { &plan.redact } else { &[] };
    let (across, down) = (img.chunks_across(), img.chunks_down());
    let planes = if img.planar_config == 2 {
        u64::from(img.samples_per_pixel)
    } else {
        1
    };
    let px_bytes = img.chunk_samples() * img.sample.bytes();
    let mut offsets = Vec::new();
    let mut counts = Vec::new();
    for plane in 0..planes {
        for cy in 0..down {
            for cx in 0..across {
                let i = img.chunk_index(cx, cy, plane as u16);
                let (off, len) = (img.offsets[i], img.byte_counts[i]);
                let rows = img.rows_in_chunk(cy);
                let hits = Grid::tiff(&img, base, cy).hits(redact, cx, cy);
                // A chunk never written (length 0) reads as zeros already.
                let bytes = if len == 0 {
                    report.tiles_copied += 1;
                    Vec::new()
                } else if hits.is_empty() && !swap {
                    report.tiles_copied += 1;
                    tiff.read_at(off, len as usize).map_err(e)?
                } else {
                    let mut raw = tiff.read_chunk(&img, cx, cy, plane as u16).map_err(e)?;
                    for h in &hits {
                        blank(&mut raw, img.chunk_row_bytes(), px_bytes, *h);
                    }
                    if hits.is_empty() {
                        report.tiles_copied += 1;
                    } else {
                        report.tiles_redacted += 1;
                    }
                    let was = tiff.read_at(off, len as usize).map_err(e)?;
                    encode(&img, &raw, &was, img.chunk_width, rows)?
                };
                let at = w.write(&bytes)?;
                offsets.push(if bytes.is_empty() { 0 } else { at });
                counts.push(bytes.len() as u64);
            }
        }
    }
    let (at_tag, count_tag) = if img.tiled {
        (TILE_OFFSETS, TILE_COUNTS)
    } else {
        (STRIP_OFFSETS, STRIP_COUNTS)
    };
    entries.push(u64s(at_tag, &offsets));
    entries.push(u64s(count_tag, &counts));
    if let Some(subs) = subs.filter(|s| !s.is_empty()) {
        let mut en = u64s(SUB_IFDS, subs);
        en.typ = 18;
        entries.push(en);
    }
    debug_assert!(
        entries
            .iter()
            .all(|en| en.data.len() as u64 == en.count * type_size(en.typ) as u64)
    );
    let (at, next) = w.ifd(entries)?;
    pairs.push(Pair {
        src: s.off,
        dst: at,
        redact: o.redact,
    });
    Ok((at, next))
}

/// Read the copy back and compare it with the original, image by image:
/// tiles no blackout touches must be the same (the same bytes, or the same
/// pixels where the byte order changed), blacked-out areas must be empty,
/// and what surrounds them in a touched tile must be unchanged, or close
/// to it in JPEG.
fn verify_pixels(src: &Path, dst: &Path, plan: &CopyPlan, pairs: &[Pair]) -> R<()> {
    let a = Tiff::open(src).map_err(e)?;
    let b = Tiff::open(dst).map_err(e)?;
    let base = a.image(a.first_ifd()).map_err(e)?;
    // Every image reachable in the copy is one that was meant to be there.
    let mut found = Vec::new();
    for off in b.ifd_offsets().map_err(e)? {
        found.push(off);
        found.extend(b.image(off).map_err(e)?.sub_ifds);
    }
    let mut meant: Vec<u64> = pairs.iter().map(|p| p.dst).collect();
    found.sort_unstable();
    meant.sort_unstable();
    if found != meant {
        return Err("the copy does not hold the images it should".into());
    }
    for p in pairs {
        let ia = a.image(p.src).map_err(e)?;
        let ib = b.image(p.dst).map_err(e)?;
        if (ia.width, ia.height, ia.offsets.len()) != (ib.width, ib.height, ib.offsets.len()) {
            return Err("an image in the copy has a different size".into());
        }
        let redact: &[[f64; 4]] = if p.redact { &plan.redact } else { &[] };
        let swap = order_matters(&a, &ia);
        let planes = if ia.planar_config == 2 {
            ia.samples_per_pixel
        } else {
            1
        };
        for plane in 0..planes {
            for cy in 0..ia.chunks_down() {
                for cx in 0..ia.chunks_across() {
                    let i = ia.chunk_index(cx, cy, plane);
                    let grid = Grid::tiff(&ia, &base, cy);
                    let hits = grid.hits(redact, cx, cy);
                    let (la, lb) = (ia.byte_counts[i], ib.byte_counts[i]);
                    if la == 0 && lb == 0 {
                        continue;
                    }
                    if hits.is_empty() && !swap {
                        if la != lb
                            || a.read_at(ia.offsets[i], la as usize).map_err(e)?
                                != b.read_at(ib.offsets[i], lb as usize).map_err(e)?
                        {
                            return Err(format!("tile {i} differs in the copy"));
                        }
                        continue;
                    }
                    let pa = a.read_chunk(&ia, cx, cy, plane).map_err(e)?;
                    let pb = b.read_chunk(&ib, cx, cy, plane).map_err(e)?;
                    let px = ia.chunk_samples() * ia.sample.bytes();
                    let jpeg = ia.compression == 7;
                    grid.same_outside(&pa, &pb, px, &hits, jpeg)
                        .and_then(|()| {
                            grid.empty_inside(&pb, px, redact, cx, cy, if jpeg { 2 } else { 0 })
                        })
                        .map_err(|why| format!("tile {i} of the copy {why}"))?;
                }
            }
        }
    }
    Ok(())
}

/// The PHI check finds nothing in the copy that the reviewer did not keep.
fn verify_check(
    src: &Path,
    dst: &Path,
    plan: &CopyPlan,
    rules: &crate::rules::Rules,
    report: &mut CopyReport,
) -> R<()> {
    let check = crate::check(dst, rules);
    let flagged = if report.carried.is_empty() {
        Default::default()
    } else {
        flagged_in_original(src, rules)
    };
    let mut left = Vec::new();
    for f in &check.findings {
        let loc = f.location.as_str();
        if loc.starts_with("path/") || loc == "name" {
            continue;
        }
        // A carried vendor field: fine if the reviewer kept it or the
        // original's check did not flag it.
        if let Some(key) = loc
            .split_once("/OriginalMetadata[")
            .and_then(|(_, k)| k.strip_suffix(']'))
            && let Some(orig) = report.carried.get(key)
        {
            if plan.strip.contains(orig) || (!plan.keep.contains(orig) && flagged.contains(orig)) {
                left.push(loc.to_owned());
            }
            continue;
        }
        let kept = plan.keep.iter().any(|k| k == loc);
        let image = loc
            .strip_prefix("image/")
            .map(|n| n.split('/').next().unwrap_or(n));
        match image {
            Some(n) if plan.keep_images.iter().any(|k| k == n) => continue,
            Some(_) => left.push(loc.to_owned()),
            None if kept || f.severity == Severity::Low => continue,
            None => left.push(loc.to_owned()),
        }
    }
    if !left.is_empty() {
        return Err(format!(
            "the PHI check still finds {} in the copy: {}; the copy was not kept",
            if left.len() == 1 {
                "one thing"
            } else {
                "these"
            },
            left.join(", ")
        ));
    }
    report.check = Some(check);
    Ok(())
}

/// A new name for a copy: `deid-` and 12 letters, then `.ome.zarr` for an
/// OME-Zarr folder and `.ome.tif` for the rest. It says nothing else about
/// the original.
pub fn new_name(src: &Path) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(src.to_string_lossy().as_bytes());
    h.update(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
            .to_le_bytes(),
    );
    h.update(std::process::id().to_le_bytes());
    let d = h.finalize();
    // Letters only: a run of digits in a file name looks like a record
    // number to the PHI check.
    let id: String = d
        .iter()
        .take(12)
        .map(|b| char::from(b'a' + b % 26))
        .collect();
    let ext = if crate::deid_zarr::is_zarr(src) {
        "zarr"
    } else {
        "tif"
    };
    format!("deid-{id}.ome.{ext}")
}

/// Where a copy goes: `dir/<new name>`, creating `dir`.
pub fn destination(dir: &Path, src: &Path) -> R<PathBuf> {
    std::fs::create_dir_all(dir).map_err(e)?;
    Ok(dir.join(new_name(src)))
}

/// Where a carried field sits in a converted copy's OME-XML, as the
/// inventory names it.
pub fn carried_location(key: &str) -> String {
    format!(
        "tiff/ifd[0]/tag 270/xml/OME/StructuredAnnotations/XMLAnnotation/Value/OriginalMetadata[{key}]"
    )
}

/// The original's answers, plus `keep` for every carried field at its new
/// location, and where each came from: the reviewer, or Patina for a field
/// the original's sheet never asked about.
fn copy_answers(
    given: &BTreeMap<String, patina_core::review_sheet::Answer>,
    plan: &CopyPlan,
    report: &CopyReport,
) -> (
    BTreeMap<String, patina_core::review_sheet::Answer>,
    BTreeMap<String, patina_core::review_sheet::AnswerFrom>,
) {
    use patina_core::review_sheet::{Answer, AnswerFrom};
    let mut out = given.clone();
    let mut from: BTreeMap<_, _> = given
        .keys()
        .map(|k| (k.clone(), AnswerFrom::Original))
        .collect();
    for (k, original) in &report.carried {
        let key = format!("field:{}", carried_location(k));
        out.insert(key.clone(), Answer::Keep);
        let by = if plan.keep.contains(original) {
            AnswerFrom::Original
        } else {
            AnswerFrom::Patina
        };
        from.insert(key, by);
    }
    (out, from)
}

/// A copy made and added to its project.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Made {
    /// The copy's slide id and name.
    pub slide: String,
    pub name: String,
    pub report: CopyReport,
}

/// Make a de-identified copy of a signed-off slide in `out_dir` and add it
/// to the same project: the work every store shares. The copy is recorded
/// as `deidentified`, made by `by`, with its own PHI check, who signed the
/// original off and when, and which answers came from that sheet or were
/// filled in here: nobody signed the copy itself off. The original names it
/// in `review.copy_slide`; the copy doesn't name the original. The caller sets the copy's
/// PHI status to `deidentified`, as each store keeps status its own way.
pub async fn make_copy(
    store: &dyn patina_core::project::ProjectStore,
    project: &patina_core::project::ProjectId,
    slide: &patina_core::project::SlideId,
    out_dir: &Path,
    by: &str,
) -> patina_core::Result<Made> {
    use patina_core::PatinaError;
    use patina_core::review_sheet as sheet;
    let s = store.get_slide(project, slide).await?;
    let features = store.load_annotations(project, slide).await?.features;
    let plan = sheet::copy_plan(&s, &features).map_err(PatinaError::Forbidden)?;
    if patina_core::project::is_streamed(&s.uri) {
        return Err(PatinaError::Unsupported(format!(
            "{} is streamed from elsewhere, not a file here, so a de-identified copy can't be made of it; its copy step shows Not here and the run can finish. To make one, download the slide and add the file to the project.",
            s.name
        )));
    }
    let src = PathBuf::from(&s.uri);
    if !src.is_file() && !crate::deid_zarr::is_zarr(&src) {
        return Err(PatinaError::Unsupported(format!(
            "{} is not a file on this computer, so it cannot be copied here",
            s.name
        )));
    }
    let dst = destination(out_dir, &src).map_err(|e| PatinaError::Io(std::io::Error::other(e)))?;
    let rules = crate::rules::Rules::default_rules();
    let mut report = copy(&src, &dst, &plan, &rules).map_err(PatinaError::Unsupported)?;
    report.blackouts = plan.redact.len();
    report.related = related(store, project, &s).await?;
    let name = dst
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("copy")
        .to_owned();
    let id = store
        .add_slide(
            project,
            patina_core::project::NewSlide {
                name: name.clone(),
                uri: dst.to_string_lossy().into_owned(),
                ..Default::default()
            },
        )
        .await?;
    let one = std::slice::from_ref(&id);
    if let Some(check) = &report.check {
        store
            .set_metadata(
                project,
                one,
                crate::record::SOURCE,
                &crate::record::pairs(check),
            )
            .await?;
    }
    let now = patina_core::time::now_rfc3339().unwrap_or_default();
    let blackouts = match report.blackouts {
        0 => String::new(),
        n => n.to_string(),
    };
    let (answers, from) = copy_answers(&sheet::answers(&s), &plan, &report);
    let signed = |k: &str| {
        patina_core::review::pair(&s, k)
            .unwrap_or_default()
            .to_owned()
    };
    // A copy of a copy names who signed the first original off, unless a
    // person signed the copy it was made from.
    let first = sheet::copy_origin(&s).filter(|c| !c.signed_itself);
    let (signed_by, signed_at) = match first {
        Some(c) => (
            c.signed_by.unwrap_or_default(),
            c.signed_at.unwrap_or_default(),
        ),
        None => (
            signed(patina_core::review::KEY_BY),
            signed(patina_core::review::KEY_AT),
        ),
    };
    store
        .set_metadata(
            project,
            one,
            patina_core::review::SOURCE,
            &[
                (sheet::KEY_COPY_BLACKOUTS.into(), blackouts),
                (sheet::KEY_OUTCOME.into(), "deidentified".into()),
                (patina_core::review::KEY_BY.into(), by.into()),
                (patina_core::review::KEY_AT.into(), now),
                ("review.copy_profile".into(), report.profile.clone()),
                (
                    sheet::KEY_COPY_SIGN_OFF.into(),
                    sheet::SIGN_OFF_CARRIED.into(),
                ),
                (sheet::KEY_COPY_SIGNED_BY.into(), signed_by),
                (sheet::KEY_COPY_SIGNED_AT.into(), signed_at),
                // The reviewer's answers stand for what came across, at the
                // copy's own locations (carried fields are kept fields, or
                // ones the check passed), so the copy's sheet has nothing
                // open. It says whose they are.
                sheet::answers_pair(&answers),
                sheet::answers_from_pair(&from),
            ],
        )
        .await?;
    // A copy of this copy is held to what came across.
    let (_, made) = sheet::load(store, project, &id).await?;
    store
        .set_metadata(
            project,
            one,
            patina_core::review::SOURCE,
            &[sheet::signed_plan_pair(&made.plan)],
        )
        .await?;
    // The copy made before this one, if any, is not the one to share now.
    sheet::outdate_copies(store, project, &s, sheet::COPY_REPLACED).await?;
    store
        .set_metadata(
            project,
            std::slice::from_ref(slide),
            patina_core::review::SOURCE,
            &[
                (sheet::KEY_COPY.into(), "made".into()),
                (sheet::KEY_COPY_SLIDE.into(), id.clone()),
            ],
        )
        .await?;
    Ok(Made {
        slide: id,
        name,
        report,
    })
}

/// The names of the case's other slides that have nothing to black out,
/// when `slide` has.
async fn related(
    store: &dyn patina_core::project::ProjectStore,
    project: &patina_core::project::ProjectId,
    slide: &patina_core::project::Slide,
) -> patina_core::Result<Vec<String>> {
    use patina_core::review_sheet::related_unredacted;
    let all = store
        .query_slides(project, &patina_core::project::SlideQuery::default())
        .await?;
    // By case first, so only that case's annotations are read.
    let mut out = Vec::new();
    for s in related_unredacted(slide, &all, |s| s.id == slide.id) {
        let features = store.load_annotations(project, &s.id).await?.features;
        if patina_core::review::slide_redactions(s, &features).is_empty() {
            out.push(s.name.clone());
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::synth::{Page, Tag, aperio_description, write_tiff};

    fn page(w: u32, h: u32, tags: Vec<Tag>, tile: Option<u32>) -> Page {
        let mut rgb = vec![0u8; (w * h * 3) as usize];
        for (i, p) in rgb.chunks_mut(3).enumerate() {
            let (x, y) = (i as u32 % w, i as u32 / w);
            p.copy_from_slice(&[200 - (x % 100) as u8, 150, 180 - (y % 100) as u8]);
        }
        Page {
            width: w,
            height: h,
            rgb,
            tags,
            tile,
        }
    }

    fn fake(dir: &Path) -> PathBuf {
        let desc = aperio_description(&[
            ("AppMag", "20"),
            ("MPP", "0.4990"),
            ("Date", "12/01/26"),
            ("S/N", "SS7788"),
            ("User", "Jane Testperson"),
        ]);
        let path = dir.join("Jane Testperson.svs");
        write_tiff(
            &path,
            &[
                page(
                    512,
                    512,
                    vec![
                        Tag::Ascii(270, desc.clone()),
                        Tag::Ascii(306, "2026:12:01 10:30:00".into()),
                        Tag::Ascii(40001, "MRN 4455667".into()),
                    ],
                    Some(256),
                ),
                page(256, 256, vec![Tag::Ascii(270, desc)], Some(256)),
                page(
                    120,
                    80,
                    vec![Tag::Ascii(270, "Aperio Image Library\nlabel 120x80".into())],
                    None,
                ),
            ],
        )
        .unwrap();
        path
    }

    #[test]
    fn copy_strips_drops_redacts_and_passes_the_check() {
        let dir = tempfile::tempdir().unwrap();
        let src = fake(dir.path());
        let before = std::fs::read(&src).unwrap();
        let rules = crate::rules::Rules::default_rules();
        let orig = crate::check(&src, &rules);
        assert!(
            orig.findings
                .iter()
                .any(|f| f.location.contains("aperio/Date"))
        );

        // Plain copy: no redaction.
        let dst = destination(&dir.path().join("out"), &src).unwrap();
        let plan = CopyPlan::default();
        let r = copy(&src, &dst, &plan, &rules).unwrap();
        assert_eq!(r.images_kept, 2, "{r:?}");
        assert_eq!(r.images_dropped.len(), 1, "{r:?}");
        assert!(r.fields_dropped.iter().any(|f| f.ends_with("aperio/Date")));
        assert!(r.fields_dropped.iter().any(|f| f.ends_with("tag 40001")));
        let bytes = std::fs::read(&dst).unwrap();
        for phi in [
            "12/01/26",
            "SS7788",
            "Jane Testperson",
            "MRN 4455667",
            "2026:12:01",
        ] {
            assert!(
                !bytes.windows(phi.len()).any(|w| w == phi.as_bytes()),
                "{phi} in the copy"
            );
        }
        assert!(String::from_utf8_lossy(&bytes).contains("PhysicalSizeX=\"0.499\""));
        assert_eq!(std::fs::read(&src).unwrap(), before, "original changed");
        // The copy opens and reads like the original.
        let a = OmeTiffSlide::open(&src).unwrap();
        let b = OmeTiffSlide::open(&dst).unwrap();
        use patina_core::TileSource;
        assert_eq!(a.info().width(), b.info().width());
        assert_eq!(a.info().levels.len(), b.info().levels.len());
        assert!(b.info().associated.is_empty(), "{:?}", b.info().associated);
        assert!(dst.to_string_lossy().ends_with(".ome.tif"));
        assert!(
            Tiff::open(&dst)
                .unwrap()
                .description(Tiff::open(&dst).unwrap().first_ifd())
                .unwrap()
                .unwrap()
                .contains("<OME"),
            "the copy is OME-TIFF"
        );

        // A label the reviewer kept comes across as an OME image of its own.
        let dst3 = destination(&dir.path().join("out"), &src).unwrap();
        let plan = CopyPlan {
            keep_images: vec!["label".into()],
            ..Default::default()
        };
        copy(&src, &dst3, &plan, &rules).unwrap();
        let c = OmeTiffSlide::open(&dst3).unwrap();
        assert_eq!(c.info().associated, ["label"]);
        assert_eq!(c.info().levels.len(), a.info().levels.len());

        // Redacted: the region is black, the rest is untouched.
        let dst2 = destination(&dir.path().join("out"), &src).unwrap();
        let plan = CopyPlan {
            redact: vec![[10.0, 10.0, 60.0, 40.0]],
            ..Default::default()
        };
        let r = copy(&src, &dst2, &plan, &rules).unwrap();
        assert_eq!(r.tiles_redacted, 2, "one tile per level: {r:?}");
        let t = Tiff::open(&dst2).unwrap();
        let img = t.image(t.first_ifd()).unwrap();
        let px = t.read_chunk(&img, 0, 0, 0).unwrap();
        let at = |x: usize, y: usize| &px[(y * 256 + x) * 3..(y * 256 + x) * 3 + 3];
        assert_eq!(at(20, 20), [0, 0, 0]);
        assert_ne!(at(100, 100), [0, 0, 0]);
    }

    /// A 512 x 512 JPEG-tiled BigTIFF with the given photometric, written
    /// with the module's own writer.
    fn jpeg_tiff(path: &Path, photometric: u16) {
        let file = std::fs::File::create(path).unwrap();
        let mut w = Writer {
            out: BufWriter::new(file),
            pos: 0,
        };
        w.write(b"II").unwrap();
        w.write(&43u16.to_le_bytes()).unwrap();
        w.write(&8u16.to_le_bytes()).unwrap();
        w.write(&0u16.to_le_bytes()).unwrap();
        let ptr = w.write(&0u64.to_le_bytes()).unwrap();
        let (mut offs, mut counts) = (Vec::new(), Vec::new());
        for _ in 0..4 {
            let tile = vec![170u8; 256 * 256 * 3];
            let mut out = Vec::new();
            let mut enc = jpeg_encoder::Encoder::new(&mut out, 90);
            enc.set_sampling_factor(jpeg_encoder::SamplingFactor::F_1_1);
            let ct = if photometric == 2 {
                jpeg_encoder::ColorType::Ycbcr
            } else {
                jpeg_encoder::ColorType::Rgb
            };
            enc.encode(&tile, 256, 256, ct).unwrap();
            offs.push(w.write(&out).unwrap());
            counts.push(out.len() as u64);
        }
        let n = |tag, typ, v: &[f64]| numbers(tag, typ, v).unwrap();
        let entries = vec![
            n(256, 3, &[512.0]),
            n(257, 3, &[512.0]),
            n(258, 3, &[8.0, 8.0, 8.0]),
            n(259, 3, &[7.0]),
            n(262, 3, &[f64::from(photometric)]),
            n(277, 3, &[3.0]),
            n(322, 3, &[256.0]),
            n(323, 3, &[256.0]),
            ascii(
                270,
                "Aperio Image Library v1\r\n512x512|MPP = 0.5|Date = 01/02/26",
            ),
            u64s(TILE_OFFSETS, &offs),
            u64s(TILE_COUNTS, &counts),
        ];
        let (at, _) = w.ifd(entries).unwrap();
        w.patch(ptr, at).unwrap();
        w.out.flush().unwrap();
    }

    #[test]
    fn redacting_jpeg_tiles_in_either_colour_space() {
        let dir = tempfile::tempdir().unwrap();
        let rules = crate::rules::Rules::default_rules();
        for ph in [2u16, 6] {
            let src = dir.path().join(format!("j{ph}.svs"));
            jpeg_tiff(&src, ph);
            let dst = dir.path().join(format!("out{ph}.svs"));
            let plan = CopyPlan {
                redact: vec![[300.0, 10.0, 400.0, 60.0]],
                ..Default::default()
            };
            let r = copy(&src, &dst, &plan, &rules).unwrap();
            assert_eq!(r.tiles_redacted, 1, "{r:?}");
            assert_eq!(r.tiles_copied, 3, "{r:?}");
            let t = Tiff::open(&dst).unwrap();
            let img = t.image(t.first_ifd()).unwrap();
            let px = t.read_chunk(&img, 1, 0, 0).unwrap();
            let at = |x: usize, y: usize| px[(y * 256 + x) * 3..(y * 256 + x) * 3 + 3].to_vec();
            assert!(
                at(100, 30).iter().all(|&c| c < 12),
                "{ph}: {:?}",
                at(100, 30)
            );
            assert!(
                at(200, 200).iter().all(|&c| c.abs_diff(170) < 6),
                "{ph}: {:?}",
                at(200, 200)
            );
            let d = t.description(t.first_ifd()).unwrap().unwrap();
            assert!(!d.contains("01/02/26"), "{d}");
        }
    }

    /// The value of the "writing" in [`multiplex`], as an 8-bit sample.
    const INK: u8 = 200;
    /// Where it is, in level-0 pixels.
    const INK_BOX: [f64; 4] = [100.0, 60.0, 180.0, 90.0];

    /// A 3-channel OME-TIFF of 300 x 300 pixels with a 150 x 150 level,
    /// one page per channel, or one page of 3 separate planes.
    fn multiplex(path: &Path, compression: u16, predictor: u16, float: bool, planar: bool) {
        let mut w = Writer {
            out: BufWriter::new(std::fs::File::create(path).unwrap()),
            pos: 0,
        };
        for b in [&b"II"[..], &[43, 0, 8, 0, 0, 0]] {
            w.write(b).unwrap();
        }
        let mut ptr = w.write(&0u64.to_le_bytes()).unwrap();
        let (kind, bytes) = if float {
            (SampleKind::F32, 4)
        } else {
            (SampleKind::U16, 2)
        };
        let spp: u16 = if planar { 3 } else { 1 };
        let page = |w: &mut Writer, size: u64, first: bool, subs: &[u64]| {
            let img = Image {
                ifd_offset: 0,
                width: size,
                height: size,
                samples_per_pixel: spp,
                sample: kind,
                compression,
                photometric: 1,
                predictor,
                planar_config: if planar { 2 } else { 1 },
                chunk_width: 128,
                chunk_height: 128,
                tiled: true,
                offsets: vec![],
                byte_counts: vec![],
                jpeg_tables: None,
                jpeg_header: None,
                sub_ifds: vec![],
            };
            let f = 300 / size;
            let (mut offs, mut counts) = (vec![], vec![]);
            for _ in 0..spp {
                for cy in 0..size.div_ceil(128) {
                    for cx in 0..size.div_ceil(128) {
                        let mut raw = Vec::new();
                        for y in 0..128 {
                            for x in 0..128 {
                                let (gx, gy) =
                                    (((cx * 128 + x) * f) as f64, ((cy * 128 + y) * f) as f64);
                                let ink = (INK_BOX[0]..INK_BOX[2]).contains(&gx)
                                    && (INK_BOX[1]..INK_BOX[3]).contains(&gy);
                                let v = if ink {
                                    INK
                                } else {
                                    20 + ((x * 7 + y * 3) % 40) as u8
                                };
                                if float {
                                    raw.extend((f32::from(v) / 3.0).to_le_bytes());
                                } else {
                                    raw.extend((u16::from(v) * 257).to_le_bytes());
                                }
                            }
                        }
                        let z = encode(&img, &raw, &[], 128, 128).unwrap();
                        counts.push(z.len() as u64);
                        offs.push(w.write(&z).unwrap());
                    }
                }
            }
            let n = |tag, v: f64| numbers(tag, 3, &[v]).unwrap();
            let bits = vec![f64::from(bytes * 8); usize::from(spp)];
            let mut entries = vec![
                n(256, size as f64),
                n(257, size as f64),
                numbers(258, 3, &bits).unwrap(),
                n(259, f64::from(compression)),
                n(262, 1.0),
                n(277, f64::from(spp)),
                n(284, if planar { 2.0 } else { 1.0 }),
                n(317, f64::from(predictor)),
                n(322, 128.0),
                n(323, 128.0),
                numbers(
                    339,
                    3,
                    &vec![if float { 3.0 } else { 1.0 }; usize::from(spp)],
                )
                .unwrap(),
                u64s(TILE_OFFSETS, &offs),
                u64s(TILE_COUNTS, &counts),
            ];
            if first {
                let (ty, chans) = (
                    ome_type(kind),
                    if planar {
                        r#"<Channel ID="C:0" SamplesPerPixel="3"/><TiffData IFD="0" PlaneCount="1"/>"#.to_owned()
                    } else {
                        (0..3)
                            .map(|c| format!(r#"<Channel ID="C:{c}" SamplesPerPixel="1"/>"#))
                            .chain((0..3).map(|c| {
                                format!(r#"<TiffData FirstC="{c}" IFD="{c}" PlaneCount="1"/>"#)
                            }))
                            .collect()
                    },
                );
                entries.push(ascii(
                    270,
                    &format!(
                        r#"<OME xmlns="http://www.openmicroscopy.org/Schemas/OME/2016-06"><Image ID="Image:0"><Pixels ID="Pixels:0" DimensionOrder="XYCZT" Type="{ty}" SizeX="300" SizeY="300" SizeC="3" SizeZ="1" SizeT="1">{chans}</Pixels></Image></OME>"#
                    ),
                ));
            }
            if !subs.is_empty() {
                let mut en = u64s(SUB_IFDS, subs);
                en.typ = 18;
                entries.push(en);
            }
            w.ifd(entries).unwrap()
        };
        for c in 0..if planar { 1 } else { 3 } {
            let (sub, _) = page(&mut w, 150, false, &[]);
            let (at, next) = page(&mut w, 300, c == 0, &[sub]);
            w.patch(ptr, at).unwrap();
            ptr = next;
        }
        w.out.flush().unwrap();
    }

    /// Every sample of every channel and level at a level-0 point.
    fn samples(path: &Path, x: u64, y: u64) -> Vec<f64> {
        let t = Tiff::open(path).unwrap();
        let mut out = vec![];
        for top in t.ifd_offsets().unwrap() {
            let subs = t.image(top).unwrap().sub_ifds;
            for off in std::iter::once(top).chain(subs) {
                let img = t.image(off).unwrap();
                let f = 300 / img.width;
                let (px, py) = (x / f, y / f);
                for plane in 0..img.samples_per_pixel {
                    let c = t.read_chunk(&img, px / 128, py / 128, plane).unwrap();
                    let i = (py % 128 * 128 + px % 128) as usize;
                    out.push(if img.sample == SampleKind::F32 {
                        f64::from(f32::from_le_bytes(c[i * 4..i * 4 + 4].try_into().unwrap()))
                    } else {
                        f64::from(u16::from_le_bytes(c[i * 2..i * 2 + 2].try_into().unwrap()))
                    });
                }
            }
        }
        out
    }

    #[test]
    fn a_blackout_empties_every_channel_and_level() {
        let dir = tempfile::tempdir().unwrap();
        let rules = crate::rules::Rules::default_rules();
        let plan = CopyPlan {
            redact: vec![INK_BOX],
            ..Default::default()
        };
        for (n, (compression, predictor, float, planar)) in [
            (1, 1, false, false),
            (5, 2, false, false),
            (8, 2, false, false),
            (8, 3, true, false),
            (50000, 1, true, false),
            (50000, 3, true, false),
            (5, 2, false, true),
        ]
        .into_iter()
        .enumerate()
        {
            let what = format!("compression {compression}, predictor {predictor}, planar {planar}");
            let src = dir.path().join(format!("m{n}.ome.tif"));
            multiplex(&src, compression, predictor, float, planar);
            let dst = dir.path().join(format!("m{n}-copy.ome.tif"));
            copy(&src, &dst, &plan, &rules).unwrap_or_else(|x| panic!("{what}: {x}"));
            // Inside, at its corners, and just outside, where the margin is.
            for (x, y) in [(140, 75), (100, 60), (179, 89), (98, 58), (181, 91)] {
                assert_eq!(samples(&dst, x, y), [0.0; 6], "{what} at {x}, {y}");
            }
            // Beyond it, in the same tile and in another.
            for (x, y) in [(60, 40), (100, 110), (290, 290)] {
                let was = samples(&src, x, y);
                assert!(was.iter().all(|v| *v > 0.0), "{what}: {was:?}");
                assert_eq!(samples(&dst, x, y), was, "{what} at {x}, {y}");
            }
        }
    }

    #[test]
    fn a_copy_records_its_blackouts_and_nothing_about_them() {
        let dir = tempfile::tempdir().unwrap();
        let rules = crate::rules::Rules::default_rules();
        let src = dir.path().join("m.ome.tif");
        multiplex(&src, 8, 2, false, false);
        let dst = dir.path().join("copy.ome.tif");
        let plan = CopyPlan {
            redact: vec![[100.4, 60.0, 180.0, 89.2]],
            ..Default::default()
        };
        copy(&src, &dst, &plan, &rules).unwrap();
        let t = Tiff::open(&dst).unwrap();
        let xml = t.description(t.ifd_offsets().unwrap()[0]).unwrap().unwrap();
        let doc = roxmltree::Document::parse(&xml).unwrap();
        let of = |n: &str| {
            doc.descendants()
                .filter(|x| x.tag_name().name() == n)
                .collect::<Vec<_>>()
        };
        assert_eq!(of("StructuredAnnotations").len(), 1, "{xml}");
        assert_eq!(of("Blackout")[0].attribute("Margin"), Some("3"));
        let b = of("Box")[0];
        let at = ["X", "Y", "Width", "Height"].map(|k| b.attribute(k).unwrap());
        assert_eq!(at, ["100", "60", "80", "30"]);
        // Nothing blacked out, nothing recorded.
        let plain = dir.path().join("plain.ome.tif");
        copy(&src, &plain, &CopyPlan::default(), &rules).unwrap();
        assert!(!String::from_utf8_lossy(&std::fs::read(&plain).unwrap()).contains("Blackout"));
    }

    #[test]
    fn the_record_joins_the_annotations_there_and_precedes_regions() {
        let plan = CopyPlan {
            redact: vec![INK_BOX],
            ..Default::default()
        };
        let x = "<OME><Image><ROIRef ID=\"ROI:0\"/></Image><ROI ID=\"ROI:0\"/></OME>";
        let s = blackout_record(x, &plan).unwrap();
        assert!(
            s.contains("</Image><StructuredAnnotations><XMLAnnotation"),
            "{s}"
        );
        assert!(s.contains("</StructuredAnnotations><ROI ID"), "{s}");
        let x = "<OME><StructuredAnnotations><A/></StructuredAnnotations></OME>";
        let s = blackout_record(x, &plan).unwrap();
        assert_eq!(s.matches("<StructuredAnnotations>").count(), 1, "{s}");
        assert!(blackout_record("<ome:OME></ome:OME>", &plan).is_err());
    }

    #[test]
    fn a_copy_whose_boxes_are_not_empty_fails_its_check() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("m.ome.tif");
        multiplex(&src, 8, 1, false, false);
        let rules = crate::rules::Rules::default_rules();
        let none = CopyPlan::default();
        let dst = dir.path().join("copy.ome.tif");
        let (_, pairs) = write_copy(&src, &dst, &none, &rules).unwrap();
        verify_pixels(&src, &dst, &none, &pairs).unwrap();
        // The same copy, held against a plan with a box it never had.
        let plan = CopyPlan {
            redact: vec![INK_BOX],
            ..Default::default()
        };
        let err = verify_pixels(&src, &dst, &plan, &pairs).unwrap_err();
        assert!(err.contains("not empty"), "{err}");
        // And a copy with a box, against a plan without one.
        let (_, pairs) = write_copy(&src, &dst, &plan, &rules).unwrap();
        assert!(verify_pixels(&src, &dst, &none, &pairs).is_err());
        // An image that was not meant to be there.
        assert!(verify_pixels(&src, &dst, &plan, &pairs[1..]).is_err());
    }

    /// A kept thumbnail shows the slide, writing and all.
    #[test]
    fn no_small_picture_comes_along_with_a_blackout() {
        let dir = tempfile::tempdir().unwrap();
        let src = fake(dir.path());
        let rules = crate::rules::Rules::default_rules();
        let dst = destination(&dir.path().join("out"), &src).unwrap();
        let plan = CopyPlan {
            keep_images: vec!["label".into()],
            redact: vec![[10.0, 10.0, 60.0, 40.0]],
            ..Default::default()
        };
        let r = copy(&src, &dst, &plan, &rules).unwrap();
        assert_eq!(r.images_dropped, ["label (ifd[2])"]);
        assert!(r.notes.iter().any(|n| n.contains("answered keep")), "{r:?}");
        assert!(
            OmeTiffSlide::open(&dst)
                .unwrap()
                .associated_ifds()
                .is_empty()
        );
    }

    #[test]
    fn same_size_pages_without_ome_xml_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let rules = crate::rules::Rules::default_rules();
        for tile in [None, Some(256)] {
            let src = dir.path().join("channels.tif");
            let one = || Page {
                rgb: vec![40; 512 * 512],
                ..page(512, 512, vec![], tile)
            };
            write_tiff(&src, &[one(), one(), one()]).unwrap();
            let dst = dir.path().join("out.ome.tif");
            let err = copy(&src, &dst, &CopyPlan::default(), &rules).unwrap_err();
            assert!(err.contains("same size"), "{err}");
            assert!(!dst.exists());
        }
    }

    /// The copy is little-endian, so 16-bit tiles of a big-endian original
    /// cannot come across as bytes.
    #[test]
    fn a_big_endian_original_keeps_its_values() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("be.tif");
        let mut b = b"MM\0*\0\0\0\x08".to_vec();
        let tags: [(u16, u32); 10] = [
            (256, 16),
            (257, 16),
            (258, 16),
            (259, 1),
            (262, 1),
            (277, 1),
            (322, 16),
            (323, 16),
            (324, 8 + 2 + 10 * 12 + 4),
            (325, 512),
        ];
        b.extend(10u16.to_be_bytes());
        for (t, v) in tags {
            b.extend(t.to_be_bytes());
            b.extend(4u16.to_be_bytes());
            b.extend(1u32.to_be_bytes());
            b.extend(v.to_be_bytes());
        }
        b.extend([0; 4]);
        for i in 0..256u16 {
            b.extend((i + 1000).to_be_bytes());
        }
        std::fs::write(&src, b).unwrap();
        let rules = crate::rules::Rules::default_rules();
        let dst = dir.path().join("out.ome.tif");
        copy(&src, &dst, &CopyPlan::default(), &rules).unwrap();
        let t = Tiff::open(&dst).unwrap();
        let img = t.image(t.first_ifd()).unwrap();
        let px = t.read_chunk(&img, 0, 0, 0).unwrap();
        assert_eq!(px[..4], [0xE8, 0x03, 0xE9, 0x03]);
    }

    /// N27: Aperio slides carry an ICC profile (tag 34675) whose bytes read
    /// as text with control characters. Carried into the OME-XML they made
    /// it unparseable, so the check of the copy saw the whole XML as one
    /// flagged field and the copy was refused.
    #[test]
    fn binary_tags_stay_out_and_the_copy_parses() {
        let dir = tempfile::tempdir().unwrap();
        let desc = aperio_description(&[("AppMag", "20"), ("MPP", "0.4990"), ("Date", "12/01/26")]);
        let mut icc = b"\x00\x02\x2a\xb0APPL\x02\x40\x00\x00scnrRGB Lab \x07\xd9".to_vec();
        // Mostly bytes over 0x7f, as in a real profile, so it reads as text.
        icc.extend((0..400u32).map(|i| 0x80 + (i % 0x7f) as u8));
        let src = dir.path().join("slide.svs");
        write_tiff(
            &src,
            &[page(
                512,
                512,
                vec![Tag::Ascii(270, desc), Tag::Bytes(34675, icc)],
                Some(256),
            )],
        )
        .unwrap();
        let rules = crate::rules::Rules::default_rules();
        // Every flagged field kept, as after a full sign-off.
        let plan = CopyPlan {
            keep: flagged_in_original(&src, &rules).into_iter().collect(),
            ..Default::default()
        };
        let dst = destination(&dir.path().join("out"), &src).unwrap();
        let r = copy(&src, &dst, &plan, &rules).unwrap();
        assert!(!r.carried.contains_key("TIFF tag 34675"), "{r:?}");
        let t = Tiff::open(&dst).unwrap();
        let xml = t.description(t.first_ifd()).unwrap().unwrap();
        roxmltree::Document::parse(&xml).unwrap();
        assert!(
            xml.contains("<Key>Date</Key><Value>12/01/26</Value>"),
            "{xml}"
        );
    }

    #[test]
    fn xml_attr_drops_characters_xml_forbids() {
        assert_eq!(xml_attr("a\u{0}b\u{7}<c>\td"), "ab&lt;c&gt;\td");
    }

    #[test]
    fn vendor_metadata_comes_across_less_what_was_stripped() {
        let dir = tempfile::tempdir().unwrap();
        let src = fake(dir.path());
        let rules = crate::rules::Rules::default_rules();
        let flagged = flagged_in_original(&src, &rules);
        let at = |k: &str| format!("tiff/ifd[0]/tag 270/aperio/{k}");
        assert!(flagged.contains(&at("Date")), "{flagged:?}");
        // The reviewer strips the date and keeps the serial; the user and
        // the other flagged fields stay out because nobody kept them.
        let plan = CopyPlan {
            strip: vec![at("Date")],
            keep: vec![at("S/N")],
            ..Default::default()
        };
        let dst = destination(&dir.path().join("out"), &src).unwrap();
        let r = copy(&src, &dst, &plan, &rules).unwrap();
        let t = Tiff::open(&dst).unwrap();
        let xml = t.description(t.first_ifd()).unwrap().unwrap();
        assert!(xml.contains("openmicroscopy.org/OriginalMetadata"), "{xml}");
        assert!(xml.contains("<Key>S/N</Key><Value>SS7788</Value>"), "{xml}");
        assert!(xml.contains("<Key>MPP</Key><Value>0.4990</Value>"), "{xml}");
        for gone in ["12/01/26", "Jane Testperson", "MRN 4455667"] {
            assert!(!xml.contains(gone), "{gone}: {xml}");
        }
        assert!(r.fields_dropped.contains(&at("Date")), "{r:?}");
        assert!(!r.fields_dropped.contains(&at("S/N")), "{r:?}");
        // The reader sees the carried fields as the slide's metadata.
        let (_, items) = crate::inventory::scan(&dst);
        assert!(
            items
                .iter()
                .any(|i| i.location.ends_with("OriginalMetadata[S/N]")),
            "{items:?}"
        );
    }

    #[test]
    fn unsupported_formats_are_refused_and_leave_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("x.ndpi");
        std::fs::write(&src, b"II*\0").unwrap();
        let dst = dir.path().join("out.tif");
        let rules = crate::rules::Rules::default_rules();
        let err = copy(&src, &dst, &CopyPlan::default(), &rules).unwrap_err();
        assert!(err.contains("not built yet"), "{err}");
        assert!(!dst.exists());
    }

    #[test]
    fn ome_scrub_removes_people_and_dates() {
        let x = r#"<OME><Experimenter ID="E:0" FirstName="Jane" LastName="Doe"/><Instrument><Microscope SerialNumber="SN123" Model="X"/></Instrument><Image ID="I:0" Name="Jane Doe 1234"><AcquisitionDate>2026-01-01T00:00:00</AcquisitionDate><Pixels/></Image></OME>"#;
        let s = scrub_ome(x);
        for bad in ["Jane", "SN123", "2026-01-01", "Doe"] {
            assert!(!s.contains(bad), "{bad}: {s}");
        }
        assert!(s.contains("<Pixels/>"));
    }
}
