//! The inventory: every text value and every non-pyramid image a slide
//! holds, found by reading the file itself rather than through the slide
//! reader, which normalises and so hides private tags, vendor XML and
//! images it does not use.
//!
//! Each [`Item`] has a location such as `tiff/ifd[0]/tag 270/aperio/Filename`,
//! `dicom/(0010,0010)` or `mrxs/Slidedat.ini/[GENERAL]/SLIDE_NAME`. Rules
//! match on locations (see [`crate::rules`]).

use std::path::{Path, PathBuf};

use patina_slide::{ByteSource, RawValue, Tiff};

/// One value found in a slide.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    /// Where it is, as rules match it.
    pub location: String,
    pub value: ItemValue,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ItemValue {
    /// A text value.
    Text(String),
    /// A number, or a short list of them, written as text.
    Number(String),
    /// A non-pyramid image (`label`, `macro`), read in a later step.
    Image,
    /// Bytes that are not text (an ICC profile, JPEG tables).
    Binary(usize),
}

impl ItemValue {
    /// The text detectors look at, if any.
    pub fn text(&self) -> Option<&str> {
        match self {
            ItemValue::Text(s) | ItemValue::Number(s) => Some(s),
            _ => None,
        }
    }
}

fn text(location: impl Into<String>, value: impl Into<String>) -> Item {
    Item {
        location: location.into(),
        value: ItemValue::Text(value.into()),
    }
}

/// What kind of file it is, as far as the scan goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Format {
    Tiff,
    Dicom,
    Mrxs,
    Zarr,
    /// Key=value text (Hamamatsu VMS and VMU).
    Ini,
    /// Something the scanners cannot read; only the name and path are checked.
    Other,
}

/// Scan a slide: the file name and folders, then the file's own metadata.
/// Errors reading the metadata come back as items under `error/` so that a
/// file the scanner cannot read is never passed as clean.
pub fn scan(path: &Path) -> (Format, Vec<Item>) {
    if let Some(url) = path.to_str().filter(|s| patina_slide::is_stream_url(s)) {
        return scan_url(url);
    }
    let mut items = name_items(path);
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let format = if path.is_dir()
        && (ext == "zarr" || path.join(".zattrs").exists() || path.join("zarr.json").exists())
    {
        Format::Zarr
    } else if path.is_dir() || ext == "dcm" || is_dicom(path) {
        Format::Dicom
    } else if ext == "mrxs" {
        Format::Mrxs
    } else if matches!(ext.as_str(), "vms" | "vmu") {
        Format::Ini
    } else if is_tiff(path) {
        Format::Tiff
    } else {
        Format::Other
    };
    let found = match format {
        Format::Tiff => tiff(path),
        Format::Dicom => dicom(path),
        Format::Mrxs => mrxs(path),
        Format::Zarr => zarr(path),
        Format::Ini => ini(path),
        Format::Other => Err(format!(
            "{}: not a format the PHI check can read",
            path.display()
        )),
    };
    match found {
        Ok(v) => items.extend(v),
        Err(err) => items.push(text("error/scan", err)),
    }
    (format, items)
}

/// Scan a slide streamed from a URL (`s3://`, `gs://`, `https://`): the
/// object's name and the folders above it, then the TIFF's own metadata
/// read with range requests. Only TIFF-based slides stream, so anything
/// else is an `error/` item and is never passed as clean.
fn scan_url(url: &str) -> (Format, Vec<Item>) {
    let mut items = url_name_items(url);
    let found = patina_slide::HttpSource::open(url)
        .map_err(|e| e.to_string())
        .and_then(|src| {
            let head = src
                .read_at(0, src.len().min(4) as usize)
                .map_err(|e| e.to_string())?;
            if head == *b"II*\0" || head == *b"MM\0*" || head == *b"II+\0" || head == *b"MM\0+" {
                Ok(src)
            } else {
                Err(format!(
                    "{url}: only TIFF-based slides can be checked when streamed"
                ))
            }
        })
        .and_then(|src| {
            let t = Tiff::from_source(std::sync::Arc::new(src)).map_err(|e| e.to_string())?;
            tiff_items(&t, Path::new(url))
        });
    let format = if found.is_ok() {
        Format::Tiff
    } else {
        Format::Other
    };
    match found {
        Ok(v) => items.extend(v),
        Err(err) => items.push(text("error/scan", err)),
    }
    (format, items)
}

/// A URL's object name and the path parts above it (nearest first, up to
/// five), as `name` and `path/<n>` like a file's.
fn url_name_items(url: &str) -> Vec<Item> {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let rest = rest.split(['?', '#']).next().unwrap_or(rest);
    let mut parts: Vec<&str> = rest.split('/').filter(|p| !p.is_empty()).collect();
    let mut out = Vec::new();
    if let Some(name) = parts.pop() {
        out.push(text("name", name));
    }
    for (i, d) in parts.iter().rev().take(5).enumerate() {
        let above = parts.len().checked_sub(i + 2).map(|k| parts[k]);
        if !named_by_patina(d, above) {
            out.push(text(format!("path/{i}"), *d));
        }
    }
    out
}

/// The folder a server keeps the de-identified copies of its projects in, a
/// folder to each, named by the project's id.
pub const COPIES: &str = "deidentified";

/// Whether Patina named folder `name` in `above` itself: a project's id is
/// random, so it says nothing about anyone, whatever digits it holds.
fn named_by_patina(name: &str, above: Option<&str>) -> bool {
    let parts: Vec<&str> = name.split('-').collect();
    above == Some(COPIES)
        && parts.iter().map(|p| p.len()).eq([8, 4, 4, 4, 12])
        && parts
            .iter()
            .all(|p| p.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
}

/// The file name (without extensions, and with them) and every folder above
/// it, from the nearest up to five levels.
fn name_items(path: &Path) -> Vec<Item> {
    let mut out = Vec::new();
    if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
        out.push(text("name", name));
    }
    let mut dir = path.parent();
    let mut i = 0;
    while let Some(d) = dir
        && i < 5
    {
        let name = |p: &Path| p.file_name().and_then(|n| n.to_str()).map(str::to_owned);
        if let Some(n) = name(d)
            && !named_by_patina(&n, d.parent().and_then(name).as_deref())
        {
            out.push(text(format!("path/{i}"), n));
        }
        dir = d.parent();
        i += 1;
    }
    out
}

fn is_tiff(path: &Path) -> bool {
    let mut head = [0u8; 4];
    std::fs::File::open(path)
        .and_then(|mut f| std::io::Read::read_exact(&mut f, &mut head))
        .is_ok()
        && (head == *b"II*\0" || head == *b"MM\0*" || head == *b"II+\0" || head == *b"MM\0+")
}

fn is_dicom(path: &Path) -> bool {
    let mut head = [0u8; 132];
    path.is_file()
        && std::fs::File::open(path)
            .and_then(|mut f| std::io::Read::read_exact(&mut f, &mut head))
            .is_ok()
        && &head[128..] == b"DICM"
}

// ---------------------------------------------------------------- TIFF

const IMAGE_DESCRIPTION: u16 = 270;
const XMP: u16 = 700;
const NDPI_PROPERTIES: u16 = 65449;

/// Every tag of every IFD. ImageDescription and XMP are parsed when they
/// are a known shape (Aperio, XML, key=value lines); NDPI's property list
/// is split into its keys.
fn tiff(path: &Path) -> Result<Vec<Item>, String> {
    let t = Tiff::open(path).map_err(|e| e.to_string())?;
    let mut out = tiff_items(&t, path)?;
    // An OME-TIFF set shows channels from the files beside it, which can
    // carry details of their own.
    if let Ok(slide) = patina_slide::OmeTiffSlide::open(path) {
        for name in slide.other_files() {
            let other = path.with_file_name(name);
            let t = Tiff::open(&other).map_err(|e| format!("{name}: {e}"))?;
            out.push(text(format!("set/{name}/name"), name));
            out.extend(tiff_items(&t, &other)?.into_iter().map(|mut i| {
                i.location = format!("set/{name}/{}", i.location);
                i
            }));
        }
    }
    Ok(out)
}

/// The items of an open TIFF; `path` (a file or a URL) is opened again with
/// the slide reader to list the label and macro images.
fn tiff_items(t: &Tiff, path: &Path) -> Result<Vec<Item>, String> {
    let tags = t.dump().map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for tag in tags {
        let loc = format!("tiff/{}/tag {}", tag.ifd, tag.tag);
        match tag.value {
            RawValue::Text(strings) => {
                let joined = strings.join("\n");
                if tag.tag == IMAGE_DESCRIPTION || tag.tag == NDPI_PROPERTIES {
                    out.extend(description(&loc, &joined));
                } else {
                    out.push(text(loc, joined));
                }
            }
            RawValue::Bytes(b) => {
                let s = String::from_utf8_lossy(&b);
                let printable = b
                    .iter()
                    .filter(|&&c| {
                        c == b'\n'
                            || c == b'\r'
                            || c == b'\t'
                            || (0x20..0x7f).contains(&c)
                            || c >= 0x80
                    })
                    .count();
                if tag.tag == XMP || s.trim_start().starts_with('<') {
                    out.extend(xml_items(&format!("{loc}/xml"), s.trim_end_matches('\0')));
                } else if !b.is_empty() && printable * 10 >= b.len() * 9 {
                    out.push(text(loc, s.trim_end_matches('\0')));
                } else {
                    out.push(Item {
                        location: loc,
                        value: ItemValue::Binary(b.len()),
                    });
                }
            }
            RawValue::Numbers(n) => out.push(Item {
                location: loc,
                value: ItemValue::Number(
                    n.iter()
                        .map(|v| {
                            if v.fract() == 0.0 && v.abs() < 1e15 {
                                format!("{}", *v as i64)
                            } else {
                                format!("{v}")
                            }
                        })
                        .collect::<Vec<_>>()
                        .join(" "),
                ),
            }),
            RawValue::Skipped => out.push(Item {
                location: loc,
                value: ItemValue::Binary(tag.count as usize),
            }),
        }
    }
    // Images the reader exposes besides the pyramid (label, macro).
    if let Ok(src) = patina_slide::open(path) {
        for name in &src.info().associated {
            out.push(Item {
                location: format!("image/{name}"),
                value: ItemValue::Image,
            });
        }
    }
    Ok(out)
}

/// An ImageDescription (or NDPI property list) split into fields when its
/// shape is known, else kept whole.
pub(crate) fn description(loc: &str, s: &str) -> Vec<Item> {
    let t = s.trim();
    if t.is_empty() {
        return Vec::new();
    }
    if t.starts_with('<') {
        return xml_items(&format!("{loc}/xml"), t);
    }
    if t.starts_with("Aperio") || (t.contains('|') && t.contains(" = ")) {
        let mut parts = t.split('|');
        let mut out = vec![text(
            format!("{loc}/aperio/header"),
            parts.next().unwrap_or(""),
        )];
        for p in parts {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            out.push(text(format!("{loc}/aperio/{}", k.trim()), v.trim()));
        }
        return out;
    }
    let lines: Vec<&str> = t.lines().filter(|l| !l.trim().is_empty()).collect();
    if lines.len() > 1 && lines.iter().all(|l| l.contains('=')) {
        return lines
            .iter()
            .map(|l| {
                let (k, v) = l.split_once('=').unwrap_or((l, ""));
                text(format!("{loc}/kv/{}", k.trim()), v.trim())
            })
            .collect();
    }
    vec![text(loc, t)]
}

// ---------------------------------------------------------------- XML

/// Every attribute and text node of an XML document, located by element
/// path. Elements that name themselves (Philips `Attribute Name=`, OME
/// `OriginalMetadata` keys, `M K=` map entries) are located by that name,
/// so rules can say which ones are safe.
pub(crate) fn xml_items(loc: &str, s: &str) -> Vec<Item> {
    let doc = match roxmltree::Document::parse_with_options(
        s,
        roxmltree::ParsingOptions {
            allow_dtd: true,
            ..Default::default()
        },
    ) {
        Ok(d) => d,
        Err(err) => return vec![text(loc, format!("{s}\n(unparsed XML: {err})"))],
    };
    let mut out = Vec::new();
    walk(doc.root_element(), loc, &mut out);
    out
}

fn walk(node: roxmltree::Node, parent: &str, out: &mut Vec<Item>) {
    let tag = node.tag_name().name();
    // Only elements whose name attribute is a key, not a value: Philips
    // `<Attribute Name="PIM_DP_UFS_BARCODE">` and OME map entries `<M K="">`.
    // An OME `Image Name=` is a value (often the original file name).
    let named = match tag {
        "Attribute" => node.attribute("Name"),
        "M" => node.attribute("K"),
        _ => None,
    };
    let here = match named {
        Some(n) => format!("{parent}/{tag}[{n}]"),
        None => format!("{parent}/{tag}"),
    };
    // OME OriginalMetadata: <OriginalMetadata><Key>k</Key><Value>v</Value>.
    if tag == "OriginalMetadata" {
        let child = |n: &str| {
            node.children()
                .find(|c| c.tag_name().name() == n)
                .and_then(|c| c.text())
                .unwrap_or("")
                .to_owned()
        };
        out.push(text(
            format!("{parent}/OriginalMetadata[{}]", child("Key")),
            child("Value"),
        ));
        return;
    }
    for a in node.attributes() {
        if Some(a.value()) == named && matches!(a.name(), "Name" | "K") {
            continue;
        }
        if a.namespace()
            .is_some_and(|ns| ns == "http://www.w3.org/2000/xmlns/")
            || a.name() == "schemaLocation"
        {
            continue;
        }
        out.push(text(format!("{here}@{}", a.name()), a.value()));
    }
    let own: String = node
        .children()
        .filter(|c| c.is_text())
        .filter_map(|c| c.text())
        .collect::<String>();
    let own = own.trim();
    if !own.is_empty() {
        // Philips keeps label and macro JPEGs base64-encoded in the XML.
        if own.len() > 4096 && !own.contains(char::is_whitespace) && tag == "Attribute" {
            out.push(Item {
                location: format!("{here}#data"),
                value: ItemValue::Binary(own.len()),
            });
        } else {
            out.push(text(here.clone(), own));
        }
    }
    for c in node.children().filter(|c| c.is_element()) {
        walk(c, &here, out);
    }
}

// ---------------------------------------------------------------- DICOM

/// The DICOM files of a slide: the file given, or every `.dcm` (or
/// extension-less DICOM) file in the folder given.
fn dicom_files(path: &Path) -> Vec<PathBuf> {
    if path.is_file() {
        let dir = path.parent().unwrap_or(Path::new("."));
        // A DICOM WSI is a folder of instances; check them all.
        let mut v = list_dicom(dir);
        if v.is_empty() {
            v.push(path.to_owned());
        }
        return v;
    }
    list_dicom(path)
}

fn list_dicom(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| is_dicom(p))
        .collect();
    v.sort();
    v
}

fn dicom(path: &Path) -> Result<Vec<Item>, String> {
    use dicom_dictionary_std::tags;
    let files = dicom_files(path);
    if files.is_empty() {
        return Err(format!("{}: no DICOM files", path.display()));
    }
    let mut out = Vec::new();
    for (i, f) in files.iter().enumerate() {
        let obj = dicom_object::OpenFileOptions::new()
            .read_until(tags::PIXEL_DATA)
            .open_file(f)
            .map_err(|e| format!("{}: {e}", f.display()))?;
        let file_loc = format!("dicom/file[{i}]");
        let meta = obj.meta();
        for (tag, value) in [
            ("(0002,0002)", meta.media_storage_sop_class_uid()),
            ("(0002,0003)", meta.media_storage_sop_instance_uid()),
            ("(0002,0010)", meta.transfer_syntax()),
        ] {
            out.push(text(
                format!("{file_loc}/{tag}"),
                value.trim_end_matches('\0'),
            ));
        }
        if let Some(ae) = &meta.source_application_entity_title {
            out.push(text(format!("{file_loc}/(0002,0016)"), ae.trim()));
        }
        dicom_walk(&obj, &file_loc, &mut out);
        // LABEL and OVERVIEW instances are images to read, like a TIFF label.
        let kind = obj
            .element(tags::IMAGE_TYPE)
            .ok()
            .and_then(|e| e.to_str().ok().map(|s| s.to_uppercase()))
            .unwrap_or_default();
        for (word, name) in [("LABEL", "label"), ("OVERVIEW", "macro")] {
            if kind.contains(word) {
                out.push(Item {
                    location: format!("image/{name}"),
                    value: ItemValue::Image,
                });
            }
        }
    }
    Ok(out)
}

fn dicom_walk(obj: &dicom_object::InMemDicomObject, loc: &str, out: &mut Vec<Item>) {
    use dicom_core::header::Header;
    use dicom_core::value::Value;
    for el in obj {
        let tag = el.tag();
        if tag == dicom_dictionary_std::tags::PIXEL_DATA {
            continue;
        }
        let here = format!("{loc}/({:04X},{:04X})", tag.group(), tag.element());
        match el.value() {
            Value::Sequence(seq) => {
                for (j, item) in seq.items().iter().enumerate() {
                    dicom_walk(item, &format!("{here}/{j}"), out);
                }
            }
            Value::PixelSequence(_) => {}
            Value::Primitive(p) => {
                use dicom_core::VR;
                let vr = el.vr();
                let binary = matches!(
                    vr,
                    VR::OB | VR::OW | VR::OF | VR::OD | VR::OL | VR::OV | VR::UN
                );
                if binary {
                    out.push(Item {
                        location: here,
                        value: ItemValue::Binary(p.calculate_byte_len()),
                    });
                    continue;
                }
                let s = p.to_str();
                let s = s.trim_end_matches(['\0', ' ']);
                let numeric = matches!(
                    vr,
                    VR::US
                        | VR::SS
                        | VR::UL
                        | VR::SL
                        | VR::FL
                        | VR::FD
                        | VR::UV
                        | VR::SV
                        | VR::DS
                        | VR::IS
                        | VR::AT
                );
                out.push(Item {
                    location: here,
                    value: if numeric {
                        ItemValue::Number(s.to_owned())
                    } else {
                        ItemValue::Text(s.to_owned())
                    },
                });
            }
        }
    }
}

// ---------------------------------------------------------------- MRXS

/// MRXS keeps its metadata in `Slidedat.ini` in the folder beside the
/// `.mrxs` file, named like it.
fn mrxs(path: &Path) -> Result<Vec<Item>, String> {
    let dir = path.with_extension("");
    let ini = dir.join("Slidedat.ini");
    let s = std::fs::read(&ini).map_err(|e| format!("{}: {e}", ini.display()))?;
    let s = String::from_utf8_lossy(&s);
    let mut out = Vec::new();
    let mut section = String::new();
    for line in s.lines() {
        let l = line.trim().trim_start_matches('\u{feff}');
        if l.is_empty() || l.starts_with(';') {
            continue;
        }
        if l.starts_with('[') && l.ends_with(']') {
            section = l.to_owned();
            continue;
        }
        let (k, v) = l.split_once('=').unwrap_or((l, ""));
        out.push(text(
            format!("mrxs/Slidedat.ini/{section}/{}", k.trim()),
            v.trim(),
        ));
    }
    if let Ok(src) = patina_slide::open(path) {
        for name in &src.info().associated {
            out.push(Item {
                location: format!("image/{name}"),
                value: ItemValue::Image,
            });
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------- VMS, VMU

/// Hamamatsu VMS and VMU: an INI-style text file naming the JPEG tiles.
fn ini(path: &Path) -> Result<Vec<Item>, String> {
    let s = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let s = String::from_utf8_lossy(&s);
    let mut out = Vec::new();
    let mut section = String::new();
    for line in s.lines() {
        let l = line.trim();
        if l.is_empty() || l.starts_with(';') || l.starts_with('#') {
            continue;
        }
        if l.starts_with('[') && l.ends_with(']') {
            section = l.to_owned();
            continue;
        }
        let (k, v) = l.split_once('=').unwrap_or((l, ""));
        out.push(text(format!("ini/{section}/{}", k.trim()), v.trim()));
    }
    if let Ok(src) = patina_slide::open(path) {
        for name in &src.info().associated {
            out.push(Item {
                location: format!("image/{name}"),
                value: ItemValue::Image,
            });
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------- Zarr

/// Every attribute file of an OME-Zarr folder (`.zattrs`, `zarr.json`,
/// `.zgroup`, `.zarray`) and bioformats2raw's `OME/METADATA.ome.xml`.
fn zarr(path: &Path) -> Result<Vec<Item>, String> {
    let mut out = Vec::new();
    let mut stack = vec![(path.to_owned(), 0)];
    let mut files = 0;
    while let Some((dir, depth)) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in rd.flatten() {
            let p = e.path();
            let name = e.file_name().to_string_lossy().into_owned();
            let rel = p
                .strip_prefix(path)
                .map(|r| r.to_string_lossy().replace('\\', "/"))
                .unwrap_or(name.clone());
            if p.is_dir() {
                // Chunk folders are numbers; skip them. A numbered folder
                // with attribute files is a group or an array (a
                // bioformats2raw series, a pyramid level), so it is read.
                let numbered = name.chars().all(|c| c.is_ascii_digit());
                let node = [".zattrs", "zarr.json", ".zgroup", ".zarray"]
                    .iter()
                    .any(|f| p.join(f).is_file());
                if depth < 6 && name != "c" && (!numbered || node) {
                    stack.push((p, depth + 1));
                }
            } else if matches!(
                name.as_str(),
                ".zattrs" | "zarr.json" | ".zgroup" | ".zarray"
            ) {
                files += 1;
                let s = std::fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))?;
                match serde_json::from_str::<serde_json::Value>(&s) {
                    Ok(v) => json_items(&format!("zarr/{rel}"), &v, &mut out),
                    Err(err) => out.push(text(
                        format!("zarr/{rel}"),
                        format!("{s}\n(unparsed JSON: {err})"),
                    )),
                }
            } else if name.ends_with(".xml") {
                let s = std::fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))?;
                out.extend(xml_items(&format!("zarr/{rel}/xml"), &s));
            }
        }
    }
    if files == 0 {
        return Err(format!("{}: no Zarr attribute files", path.display()));
    }
    // A bioformats2raw layout keeps the label, macro and thumbnail as
    // series beside the slide; the reader names them.
    if let Ok(src) = patina_slide::open(path) {
        for name in &src.info().associated {
            out.push(Item {
                location: format!("image/{name}"),
                value: ItemValue::Image,
            });
        }
    }
    Ok(out)
}

/// JSON leaves, located by key path; array indexes become `*` so a rule
/// covers every channel at once.
fn json_items(loc: &str, v: &serde_json::Value, out: &mut Vec<Item>) {
    use serde_json::Value;
    match v {
        Value::Object(m) => {
            for (k, x) in m {
                json_items(&format!("{loc}/{k}"), x, out);
            }
        }
        Value::Array(a) => {
            if a.iter().all(|x| x.is_number()) {
                out.push(Item {
                    location: loc.to_owned(),
                    value: ItemValue::Number(
                        a.iter()
                            .map(ToString::to_string)
                            .collect::<Vec<_>>()
                            .join(" "),
                    ),
                });
            } else {
                for x in a {
                    json_items(&format!("{loc}/*"), x, out);
                }
            }
        }
        Value::String(s) => out.push(text(loc, s.clone())),
        Value::Number(n) => out.push(Item {
            location: loc.to_owned(),
            value: ItemValue::Number(n.to_string()),
        }),
        Value::Bool(b) => out.push(Item {
            location: loc.to_owned(),
            value: ItemValue::Number(b.to_string()),
        }),
        Value::Null => {}
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn url_names_like_paths() {
        let v = url_name_items("s3://tcga-2-open/0609ae18/TCGA-FF-8047-01Z-00-DX1.75aa.svs");
        let t: Vec<(&str, &str)> = v
            .iter()
            .map(|i| (i.location.as_str(), i.value.text().unwrap_or("")))
            .collect();
        assert_eq!(
            t,
            vec![
                ("name", "TCGA-FF-8047-01Z-00-DX1.75aa.svs"),
                ("path/0", "0609ae18"),
                ("path/1", "tcga-2-open"),
            ]
        );
    }

    use super::*;

    /// A project's id with a run of digits is no record number, but a
    /// folder that a person named may hold one.
    #[test]
    fn a_folder_patina_named_is_not_flagged() {
        let rules = crate::rules::Rules::default_rules();
        let dir = tempfile::tempdir().unwrap();
        let id = "635747b0-1c2d-4e3f-8a9b-0c1d2e3f4a5b";
        let flagged = |folder: &str| {
            let at = dir.path().join(folder);
            std::fs::create_dir_all(&at).unwrap();
            let file = at.join("copy.ome.tif");
            std::fs::write(&file, b"not a slide").unwrap();
            let on_disk = crate::check(&file, &rules);
            let on_disk = on_disk.findings.iter().any(|f| f.location == "path/0");
            let url = url_name_items(&format!("s3://bucket/{folder}/copy.ome.tif"));
            assert_eq!(
                on_disk,
                url.iter().any(|i| i.location == "path/0"),
                "{folder}"
            );
            on_disk
        };
        assert!(!flagged(&format!("deidentified/{id}")));
        for person in [
            format!("slides/{id}"),
            "deidentified/MRN 635747".to_owned(),
            "deidentified/6357470".to_owned(),
        ] {
            assert!(flagged(&person), "{person}");
        }
    }

    #[test]
    fn aperio_descriptions_split_into_fields() {
        let items = description(
            "tiff/ifd[0]/tag 270",
            "Aperio Image Library v12\r\n46000x32914 JPEG/RGB Q=70|AppMag = 20|Filename = S24-01234|MPP = 0.499",
        );
        let locs: Vec<&str> = items.iter().map(|i| i.location.as_str()).collect();
        assert_eq!(
            locs,
            [
                "tiff/ifd[0]/tag 270/aperio/header",
                "tiff/ifd[0]/tag 270/aperio/AppMag",
                "tiff/ifd[0]/tag 270/aperio/Filename",
                "tiff/ifd[0]/tag 270/aperio/MPP"
            ]
        );
        assert_eq!(items[2].value, ItemValue::Text("S24-01234".into()));
    }

    #[test]
    fn xml_names_and_original_metadata_become_locations() {
        let items = xml_items(
            "x",
            r#"<DataObject><Attribute Name="PIM_DP_UFS_BARCODE">QUJD</Attribute>
               <StructuredAnnotations><XMLAnnotation><Value><OriginalMetadata><Key>Patient</Key><Value>Doe</Value></OriginalMetadata></Value></XMLAnnotation></StructuredAnnotations>
               <Image ID="Image:0" Name="slide 7"/></DataObject>"#,
        );
        let find = |l: &str| {
            items
                .iter()
                .find(|i| i.location == l)
                .map(|i| i.value.clone())
        };
        assert_eq!(
            find("x/DataObject/Attribute[PIM_DP_UFS_BARCODE]"),
            Some(ItemValue::Text("QUJD".into()))
        );
        assert_eq!(
            find(
                "x/DataObject/StructuredAnnotations/XMLAnnotation/Value/OriginalMetadata[Patient]"
            ),
            Some(ItemValue::Text("Doe".into()))
        );
        assert_eq!(
            find("x/DataObject/Image@Name"),
            Some(ItemValue::Text("slide 7".into()))
        );
    }
}
