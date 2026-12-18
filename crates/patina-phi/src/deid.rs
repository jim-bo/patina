//! De-identified copies (Phase 10c): a new file written from a signed-off
//! slide's answers ([`CopyPlan`]). The original is only ever read.
//!
//! - **Pyramid tiles are copied byte for byte**, except tiles a redaction
//!   region touches, which are decoded, blacked out and encoded again.
//! - **Associated images** (label, macro, thumbnail) are left out unless
//!   the reviewer answered `keep`. `crop` leaves the image out too, until
//!   cropping is built, and the result says so.
//! - **Metadata is rebuilt from an allowlist**: image layout, compression,
//!   resolution and colour tags. The Aperio description keeps its header
//!   and the fields in [`APERIO_KEEP`]; OME-XML loses people, instruments'
//!   serials, dates and annotations; any other description, and any other
//!   text tag, comes across only when the reviewer answered `keep`. A field
//!   answered `strip` never comes across.
//! - **Verified before it is offered**: the PHI check runs on the copy and
//!   must find nothing in its metadata the reviewer did not keep, and no
//!   label or macro image they did not keep; every copied tile is compared
//!   with the original's bytes; the original's size and modification time
//!   are checked unchanged. A copy that fails is deleted.
//!
//! Supported: pyramidal TIFF and Aperio SVS (classic or BigTIFF, either
//! byte order) and OME-TIFF without associated images. The copy is always
//! a little-endian BigTIFF. NDPI, MRXS, DICOM and the rest are refused
//! with the reason.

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
fn xml_attr(s: &str) -> String {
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
fn blank(buf: &mut [u8], row_bytes: usize, px_bytes: usize, rect: [u64; 4]) {
    for y in rect[1]..rect[3] {
        let row = y as usize * row_bytes;
        let a = row + rect[0] as usize * px_bytes;
        let b = (row + rect[2] as usize * px_bytes).min(buf.len());
        if a < b {
            buf[a..b].fill(0);
        }
    }
}

/// Encode a blacked-out chunk again in the image's own compression.
fn encode(img: &Image, raw: &[u8], w: u64, h: u64) -> R<Vec<u8>> {
    if img.predictor != 1 {
        return Err(format!(
            "redacting tiles stored with predictor {} is not built yet",
            img.predictor
        ));
    }
    match img.compression {
        1 => Ok(raw.to_vec()),
        5 => weezl::encode::Encoder::with_tiff_size_switch(weezl::BitOrder::Msb, 8)
            .encode(raw)
            .map_err(e),
        8 | 32946 => {
            let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
            z.write_all(raw).map_err(e)?;
            z.finish().map_err(e)
        }
        7 if img.sample == SampleKind::U8 && matches!(img.samples_per_pixel, 1 | 3) => {
            let mut out = Vec::new();
            let mut enc = jpeg_encoder::Encoder::new(&mut out, 90);
            enc.set_sampling_factor(jpeg_encoder::SamplingFactor::F_1_1);
            // Photometric RGB stores R, G, B as they are: no colour
            // conversion, which "Ycbcr" input means to the encoder.
            let ct = match (img.samples_per_pixel, img.photometric) {
                (1, _) => jpeg_encoder::ColorType::Luma,
                (_, 2) => jpeg_encoder::ColorType::Ycbcr,
                _ => jpeg_encoder::ColorType::Rgb,
            };
            enc.encode(raw, w as u16, h as u16, ct).map_err(e)?;
            Ok(out)
        }
        c => Err(format!(
            "redacting tiles stored with compression {c} is not built yet"
        )),
    }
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
    let before = std::fs::metadata(src).map_err(e)?;
    let result = write_copy(src, dst, plan, rules).and_then(|mut r| {
        verify(src, dst, plan, rules, &mut r)?;
        Ok(r)
    });
    let after = std::fs::metadata(src).map_err(e)?;
    let unchanged = before.len() == after.len() && before.modified().ok() == after.modified().ok();
    match result {
        Ok(r) if unchanged => Ok(r),
        Ok(_) => {
            let _ = std::fs::remove_file(dst);
            Err("the original changed while the copy was made; try again".into())
        }
        Err(err) => {
            let _ = std::fs::remove_file(dst);
            Err(err)
        }
    }
}

fn write_copy(
    src: &Path,
    dst: &Path,
    plan: &CopyPlan,
    rules: &crate::rules::Rules,
) -> R<CopyReport> {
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
    let assoc: BTreeMap<u64, String> = slide
        .associated_ifds()
        .iter()
        .map(|(n, o)| (*o, n.clone()))
        .collect();
    let first_desc = tiff.description(ifds[0]).map_err(e)?.unwrap_or_default();
    let ome = first_desc.contains("<OME");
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
        if let Some(kind) = assoc.get(&off) {
            let kept = plan.keep_images.contains(kind);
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
        if i > 0 && !ome && !tiff.image(off).map_err(e)?.tiled {
            // An untiled extra image the reader does not offer: leave out.
            report.images_dropped.push(name);
            continue;
        }
        levels.push(src_of(name));
    }
    let base = tiff.image(ifds[0]).map_err(e)?;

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
        let xml = ome_xml(&images, &original);
        let mut subs = Vec::new();
        for l in levels.iter().skip(1) {
            let (at, _) = write_ifd(
                &tiff,
                &mut w,
                l,
                &base,
                plan,
                &mut report,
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
    Ok(report)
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
            entries.push(ascii(DESCRIPTION, &scrub_ome(t)));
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
    let ds = base.width as f64 / img.width as f64;
    let dsy = base.height as f64 / img.height as f64;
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
                let (x0, y0) = (cx * img.chunk_width, cy * img.chunk_height);
                let rows = img.rows_in_chunk(cy);
                let hits: Vec<[u64; 4]> = plan
                    .redact
                    .iter()
                    .filter(|_| o.redact)
                    .filter_map(|r| {
                        let (l, t, rr, b) = (r[0] / ds, r[1] / dsy, r[2] / ds, r[3] / dsy);
                        let a = [
                            (l.floor().max(x0 as f64) as u64).saturating_sub(x0),
                            (t.floor().max(y0 as f64) as u64).saturating_sub(y0),
                            (rr.ceil().min((x0 + img.chunk_width) as f64).max(0.0) as u64)
                                .saturating_sub(x0),
                            (b.ceil().min((y0 + rows) as f64).max(0.0) as u64).saturating_sub(y0),
                        ];
                        (a[0] < a[2] && a[1] < a[3]).then_some(a)
                    })
                    .collect();
                let bytes = if hits.is_empty() || len == 0 {
                    report.tiles_copied += 1;
                    if len == 0 {
                        Vec::new()
                    } else {
                        tiff.read_at(off, len as usize).map_err(e)?
                    }
                } else {
                    if planes > 1 {
                        return Err("redacting planar images is not built yet".into());
                    }
                    let mut raw = tiff.read_chunk(&img, cx, cy, 0).map_err(e)?;
                    for h in &hits {
                        blank(&mut raw, img.chunk_row_bytes(), px_bytes, *h);
                    }
                    report.tiles_redacted += 1;
                    encode(&img, &raw, img.chunk_width, rows)?
                };
                let at = w.write(&bytes)?;
                offsets.push(if bytes.is_empty() { 0 } else { at });
                counts.push(bytes.len() as u64);
            }
        }
    }
    let (o, c) = if img.tiled {
        (TILE_OFFSETS, TILE_COUNTS)
    } else {
        (STRIP_OFFSETS, STRIP_COUNTS)
    };
    entries.push(u64s(o, &offsets));
    entries.push(u64s(c, &counts));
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
    w.ifd(entries)
}

/// Check the copy: the PHI check finds nothing the reviewer did not keep,
/// and every tile that was not redacted matches the original's bytes.
fn verify(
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
    // Tiles: compare every copied chunk with the original's, in order.
    if plan.redact.is_empty() {
        let a = Tiff::open(src).map_err(e)?;
        let b = Tiff::open(dst).map_err(e)?;
        let bo = b.ifd_offsets().map_err(e)?;
        let base = b.image(bo[0]).map_err(e)?;
        let orig = a.image(a.first_ifd()).map_err(e)?;
        if base.offsets.len() != orig.offsets.len() {
            return Err("the copy's full-resolution image has a different tile count".into());
        }
        for (i, (&o, &n)) in orig.byte_counts.iter().zip(&base.byte_counts).enumerate() {
            if o != n {
                return Err(format!("tile {i} differs in size in the copy"));
            }
            if o > 0
                && a.read_at(orig.offsets[i], o as usize).map_err(e)?
                    != b.read_at(base.offsets[i], n as usize).map_err(e)?
            {
                return Err(format!("tile {i} differs in the copy"));
            }
        }
    }
    report.check = Some(check);
    Ok(())
}

/// A new name for a copy: `deid-` and 12 letters, always `.ome.tif`. It
/// says nothing about the original.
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
    format!("deid-{id}.ome.tif")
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
/// location.
fn copy_answers(
    given: &BTreeMap<String, patina_core::review_sheet::Answer>,
    report: &CopyReport,
) -> BTreeMap<String, patina_core::review_sheet::Answer> {
    let mut out = given.clone();
    for k in report.carried.keys() {
        out.insert(
            format!("field:{}", carried_location(k)),
            patina_core::review_sheet::Answer::Keep,
        );
    }
    out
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
/// as signed off `deidentified` by `by` (the plan it carries out was), with
/// its own PHI check, and the original names it in `review.copy_slide`;
/// the copy says nothing about the original. The caller sets the copy's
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
    if !src.is_file() {
        return Err(PatinaError::Unsupported(format!(
            "{} is not a file on this computer, so it cannot be copied here",
            s.name
        )));
    }
    let dst = destination(out_dir, &src).map_err(|e| PatinaError::Io(std::io::Error::other(e)))?;
    let rules = crate::rules::Rules::default_rules();
    let report = copy(&src, &dst, &plan, &rules).map_err(PatinaError::Unsupported)?;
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
    store
        .set_metadata(
            project,
            one,
            patina_core::review::SOURCE,
            &[
                (sheet::KEY_OUTCOME.into(), "deidentified".into()),
                (patina_core::review::KEY_BY.into(), by.into()),
                (patina_core::review::KEY_AT.into(), now),
                ("review.copy_profile".into(), report.profile.clone()),
                // The reviewer's answers stand for what came across, at the
                // copy's own locations (carried fields are kept fields, or
                // ones the check passed), so the copy's sheet reads as
                // answered.
                sheet::answers_pair(&copy_answers(&sheet::answers(&s), &report)),
            ],
        )
        .await?;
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
