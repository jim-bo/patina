//! The Phase 10a gate corpus: synthetic slides with planted, made-up PHI
//! (names, MRNs, accession numbers, dates) in the places real slides carry
//! it, and the truth of what was planted where, so the check can be scored.
//!
//! Nothing here is real patient data: names come from short invented lists
//! and every number is drawn from a seeded generator. Labels are rendered
//! with a font from the system (DejaVu, Liberation, Arial or Helvetica) so
//! the corpus needs no downloaded assets.

use std::path::{Path, PathBuf};

use ab_glyph::{Font, FontArc, PxScale, ScaleFont};
use serde::{Deserialize, Serialize};

use crate::images::{Rgb, rotate};
use crate::synth::{Page, Tag, aperio_description, ome_xml, write_tiff};
use crate::{Report, Status};

const FIRST: [&str; 12] = [
    "Avery", "Jordan", "Riley", "Casey", "Morgan", "Quinn", "Rowan", "Harper", "Emerson", "Finley",
    "Sawyer", "Parker",
];
const LAST: [&str; 12] = [
    "Lindqvist",
    "Okafor",
    "Marchetti",
    "Nakamura",
    "Delacroix",
    "Brennan",
    "Haddad",
    "Sorensen",
    "Castellanos",
    "Whitfield",
    "Ivanova",
    "Mbeki",
];

/// One planted value.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Planted {
    /// `metadata`, `filename`, `label` (text or barcode on the label) or
    /// `slide-writing` (marker on the glass).
    pub place: String,
    /// A piece of the location a finding must have to count as caught
    /// (`aperio/Filename`, `name`, `image/label`, `image/overview`).
    pub location: String,
    /// The made-up value, for scoring OCR reads.
    pub value: String,
}

/// One slide of the corpus.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Truth {
    pub file: PathBuf,
    /// The slide has a label image with writing on it.
    pub label_with_text: bool,
    /// A clean control: nothing planted, blank label.
    pub control: bool,
    pub planted: Vec<Planted>,
}

/// A small seeded generator (SplitMix64).
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
    fn pick<'a>(&mut self, v: &[&'a str]) -> &'a str {
        v[self.below(v.len() as u64) as usize]
    }
}

/// A made-up patient.
struct Person {
    name: String,
    mrn: String,
    accession: String,
    dob: String,
}

fn person(rng: &mut Rng) -> Person {
    let year = 24 + rng.below(3);
    Person {
        name: format!("{} {}", rng.pick(&FIRST), rng.pick(&LAST)),
        mrn: format!("{:08}", 10_000_000 + rng.below(89_999_999)),
        accession: format!("S{year}-{:05}", rng.below(99_999)),
        dob: format!(
            "{:02}/{:02}/{}",
            1 + rng.below(12),
            1 + rng.below(28),
            1940 + rng.below(60)
        ),
    }
}

/// The first font found on this system.
pub fn system_font() -> Option<FontArc> {
    const CANDIDATES: [&str; 8] = [
        "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        "/usr/share/fonts/truetype/liberation/LiberationSans-Bold.ttf",
        "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
        "/System/Library/Fonts/Supplemental/Arial Bold.ttf",
        "/System/Library/Fonts/Supplemental/Arial.ttf",
        "/Library/Fonts/Arial.ttf",
        "C:\\Windows\\Fonts\\arialbd.ttf",
    ];
    CANDIDATES
        .iter()
        .find_map(|p| std::fs::read(p).ok())
        .and_then(|b| FontArc::try_from_vec(b).ok())
}

fn blank(w: u32, h: u32, rgb: [u8; 3]) -> Rgb {
    Rgb {
        width: w,
        height: h,
        pixels: rgb
            .iter()
            .copied()
            .cycle()
            .take((w * h * 3) as usize)
            .collect(),
    }
}

fn blend(img: &mut Rgb, x: i64, y: i64, color: [u8; 3], a: f32) {
    if x < 0 || y < 0 || x >= i64::from(img.width) || y >= i64::from(img.height) {
        return;
    }
    let i = ((y as u32 * img.width + x as u32) * 3) as usize;
    for c in 0..3 {
        let old = f32::from(img.pixels[i + c]);
        img.pixels[i + c] = (old * (1.0 - a) + f32::from(color[c]) * a) as u8;
    }
}

#[allow(clippy::too_many_arguments)]
/// Draw text with its top-left at (x, y), `px` tall. `bold` draws it again
/// one pixel over, the way a marker line is wider than a printed one.
fn text(
    img: &mut Rgb,
    font: &FontArc,
    s: &str,
    x: f32,
    y: f32,
    px: f32,
    color: [u8; 3],
    bold: bool,
) {
    let scaled = font.as_scaled(PxScale::from(px));
    let mut caret = x;
    for ch in s.chars() {
        let id = font.glyph_id(ch);
        let g = id.with_scale_and_position(px, ab_glyph::point(caret, y + scaled.ascent()));
        caret += scaled.h_advance(id);
        let Some(o) = font.outline_glyph(g) else {
            continue;
        };
        let b = o.px_bounds();
        o.draw(|gx, gy, cov| {
            let (px_, py_) = (
                b.min.x as i64 + i64::from(gx),
                b.min.y as i64 + i64::from(gy),
            );
            blend(img, px_, py_, color, cov);
            if bold {
                blend(img, px_ + 1, py_, color, cov);
                blend(img, px_, py_ + 1, color, cov);
            }
        });
    }
}

/// Paste `src` into `dst` at (x, y).
fn paste(dst: &mut Rgb, src: &Rgb, x: u32, y: u32) {
    for sy in 0..src.height {
        for sx in 0..src.width {
            let (dx, dy) = (x + sx, y + sy);
            if dx < dst.width && dy < dst.height {
                let s = ((sy * src.width + sx) * 3) as usize;
                let d = ((dy * dst.width + dx) * 3) as usize;
                dst.pixels[d..d + 3].copy_from_slice(&src.pixels[s..s + 3]);
            }
        }
    }
}

/// A barcode of `content` in `format`, black on white, `size` pixels.
fn barcode(content: &str, format: rxing::BarcodeFormat, w: u32, h: u32) -> Option<Rgb> {
    use rxing::Writer;
    let m = rxing::MultiFormatWriter
        .encode(content, &format, w as i32, h as i32)
        .ok()?;
    let (mw, mh) = (m.width(), m.height());
    let mut img = blank(mw, mh, [255, 255, 255]);
    for y in 0..mh {
        for x in 0..mw {
            if m.get(x, y) {
                let i = ((y * mw + x) * 3) as usize;
                img.pixels[i..i + 3].copy_from_slice(&[0, 0, 0]);
            }
        }
    }
    Some(img)
}

/// Pink and purple blobs on white glass: something tissue-coloured for the
/// pyramid and the overview.
fn tissue(w: u32, h: u32, rng: &mut Rng) -> Rgb {
    let mut img = blank(w, h, [242, 240, 244]);
    for _ in 0..4 {
        let (cx, cy) = (
            rng.below(u64::from(w)) as f32,
            rng.below(u64::from(h)) as f32,
        );
        let (rx, ry) = (
            (w as f32) * (0.08 + rng.below(10) as f32 / 100.0),
            (h as f32) * (0.08 + rng.below(10) as f32 / 100.0),
        );
        for y in 0..h {
            for x in 0..w {
                let (dx, dy) = ((x as f32 - cx) / rx, (y as f32 - cy) / ry);
                let d = dx * dx + dy * dy;
                if d < 1.0 {
                    let speck = ((x * 7 + y * 13) % 17) as f32 / 17.0;
                    let c = if speck > 0.8 {
                        [120, 60, 150]
                    } else {
                        [222, 150, 190]
                    };
                    blend(&mut img, i64::from(x), i64::from(y), c, 0.9 - 0.3 * d);
                }
            }
        }
    }
    img
}

/// A label: white or coloured card, lines of text, maybe a barcode, maybe
/// written across the slide (turned a quarter).
fn label(
    font: &FontArc,
    lines: &[String],
    code: Option<(&str, rxing::BarcodeFormat)>,
    handwritten: bool,
    turn: u32,
) -> Rgb {
    let (w, h) = (420u32, 420u32);
    let mut img = blank(
        w,
        h,
        if handwritten {
            [236, 190, 80]
        } else {
            [250, 250, 250]
        },
    );
    let mut y = 24.0;
    for l in lines {
        let px = if handwritten { 54.0 } else { 34.0 };
        text(&mut img, font, l, 18.0, y, px, [20, 20, 30], handwritten);
        y += px * 1.35;
    }
    if let Some((c, f)) = code
        && let Some(b) = barcode(
            c,
            f,
            160,
            if f == rxing::BarcodeFormat::CODE_128 {
                60
            } else {
                160
            },
        )
    {
        paste(&mut img, &b, w - b.width - 16, h - b.height - 16);
    }
    rotate(&img, turn)
}

/// Halve an image (box filter).
fn half(img: &Rgb) -> Rgb {
    let (w, h) = (img.width / 2, img.height / 2);
    let mut out = Vec::with_capacity((w * h * 3) as usize);
    for y in 0..h {
        for x in 0..w {
            for c in 0..3 {
                let at = |xx: u32, yy: u32| {
                    u32::from(img.pixels[((yy * img.width + xx) * 3 + c) as usize])
                };
                out.push(
                    ((at(2 * x, 2 * y)
                        + at(2 * x + 1, 2 * y)
                        + at(2 * x, 2 * y + 1)
                        + at(2 * x + 1, 2 * y + 1))
                        / 4) as u8,
                );
            }
        }
    }
    Rgb {
        width: w,
        height: h,
        pixels: out,
    }
}

/// An Aperio-shaped SVS: a three-level tiled pyramid, then thumbnail,
/// label and macro as strips.
fn write_svs(path: &Path, base: &Rgb, desc: &str, label: Option<&Rgb>) -> std::io::Result<()> {
    let l1 = half(base);
    let l2 = half(&l1);
    let mut pages = vec![
        Page::image(base, vec![Tag::Ascii(270, desc.to_owned())], Some(256)),
        Page::image(
            &l2,
            vec![Tag::Ascii(270, format!("{desc}\nthumbnail"))],
            None,
        ),
        Page::image(
            &l1,
            vec![Tag::Ascii(270, desc.to_owned()), Tag::Long(254, vec![0])],
            Some(256),
        ),
        Page::image(
            &l2,
            vec![Tag::Ascii(270, desc.to_owned()), Tag::Long(254, vec![0])],
            Some(256),
        ),
    ];
    if let Some(l) = label {
        pages.push(Page::image(
            l,
            vec![
                Tag::Ascii(
                    270,
                    format!("Aperio Image Library\nlabel {}x{}", l.width, l.height),
                ),
                Tag::Long(254, vec![1]),
            ],
            None,
        ));
        // The macro: the label at the left of the whole glass.
        let mut m = blank(1200, 420, [235, 235, 235]);
        paste(&mut m, l, 0, 0);
        let t = half(&half(base));
        paste(&mut m, &t, 520, 40);
        pages.push(Page::image(
            &m,
            vec![
                Tag::Ascii(
                    270,
                    format!("Aperio Image Library\nmacro {}x{}", m.width, m.height),
                ),
                Tag::Long(254, vec![9]),
            ],
            None,
        ));
    }
    write_tiff(path, &pages)
}

/// Write `n` slides (plus one clean control in every six) into `dir` and
/// return the truth. Needs a system font; returns an error if none is found.
pub fn make(dir: &Path, n: usize, seed: u64) -> Result<Vec<Truth>, String> {
    let font = system_font().ok_or("no system font found (DejaVu, Liberation or Arial)")?;
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut rng = Rng(seed);
    let mut out = Vec::new();
    let (w, h) = (1536u32, 1024u32);
    for i in 0..n {
        let p = person(&mut rng);
        let kind = i % 6;
        let io = |e: std::io::Error| e.to_string();
        let mut planted = Vec::new();
        let mut plant = |place: &str, location: &str, value: &str| {
            planted.push(Planted {
                place: place.into(),
                location: location.into(),
                value: value.into(),
            });
        };
        let (file, label_with_text) = match kind {
            // Printed label with a DataMatrix, Aperio fields filled in.
            0..=2 => {
                let file = dir.join(format!("slide-{i:03}.svs"));
                let base = tissue(w, h, &mut rng);
                let desc = aperio_description(&[
                    ("AppMag", "20"),
                    ("MPP", "0.4990"),
                    ("Filename", &p.accession),
                    ("Date", "03/05/24"),
                    ("User", &p.name),
                ]);
                plant("metadata", "aperio/Filename", &p.accession);
                plant("metadata", "aperio/Date", "03/05/24");
                plant("metadata", "aperio/User", &p.name);
                let (lines, code, hand, turn) = match kind {
                    0 => (
                        vec![
                            p.name.clone(),
                            format!("MRN {}", p.mrn),
                            p.accession.clone(),
                        ],
                        Some((p.accession.as_str(), rxing::BarcodeFormat::DATA_MATRIX)),
                        false,
                        0,
                    ),
                    1 => (
                        vec![p.accession.clone()],
                        Some((p.mrn.as_str(), rxing::BarcodeFormat::QR_CODE)),
                        true,
                        1,
                    ),
                    _ => (
                        vec![p.accession.clone(), format!("DOB {}", p.dob)],
                        Some((p.accession.as_str(), rxing::BarcodeFormat::CODE_128)),
                        false,
                        3,
                    ),
                };
                for l in &lines {
                    plant("label", "image/label", l);
                }
                let lab = label(&font, &lines, code, hand, turn);
                write_svs(&file, &base, &desc, Some(&lab)).map_err(io)?;
                (file, true)
            }
            // OME-TIFF from a converter: an experimenter and the original
            // vendor fields carried over.
            3 => {
                let file = dir.join(format!("{}_cycle1.ome.tif", p.accession));
                plant("filename", "name", &p.accession);
                let extra = format!(
                    r#"<Experimenter ID="Experimenter:0" FirstName="{}" LastName="Tech"/>
<StructuredAnnotations><XMLAnnotation ID="Annotation:0"><Value><OriginalMetadata><Key>Patient Name</Key><Value>{}</Value></OriginalMetadata></Value></XMLAnnotation>
<XMLAnnotation ID="Annotation:1"><Value><OriginalMetadata><Key>Exposure time</Key><Value>120</Value></OriginalMetadata></Value></XMLAnnotation></StructuredAnnotations>"#,
                    p.name.split(' ').next().unwrap_or(""),
                    p.name
                );
                plant("metadata", "OME/Experimenter", &p.name);
                plant("metadata", "OriginalMetadata[Patient Name]", &p.name);
                let base = tissue(512, 512, &mut rng);
                let xml = ome_xml("cycle 1", 512, 512, &extra);
                write_tiff(
                    &file,
                    &[Page::image(&base, vec![Tag::Ascii(270, xml)], None)],
                )
                .map_err(io)?;
                (file, false)
            }
            // Philips-shaped XML and an unknown private tag.
            4 => {
                let file = dir.join(format!("slide-{i:03}.tiff"));
                let xml = format!(
                    r#"<?xml version="1.0" encoding="UTF-8" ?><DataObject ObjectType="DPUfsImport">
<Attribute Name="DICOM_PATIENT_NAME" Group="0x0010" Element="0x0010" PMSVR="IString">{}</Attribute>
<Attribute Name="DICOM_PATIENT_ID" Group="0x0010" Element="0x0020" PMSVR="IString">{}</Attribute>
<Attribute Name="PIM_DP_UFS_BARCODE" Group="0x301D" Element="0x1002" PMSVR="IString">{}</Attribute>
<Attribute Name="DICOM_MANUFACTURER" Group="0x0008" Element="0x0070" PMSVR="IString">PHILIPS</Attribute>
</DataObject>"#,
                    p.name.replace(' ', "^"),
                    p.mrn,
                    p.accession
                );
                plant("metadata", "Attribute[DICOM_PATIENT_NAME]", &p.name);
                plant("metadata", "Attribute[DICOM_PATIENT_ID]", &p.mrn);
                plant("metadata", "Attribute[PIM_DP_UFS_BARCODE]", &p.accession);
                plant("metadata", "tag 65000", &p.accession);
                let base = tissue(512, 512, &mut rng);
                write_tiff(
                    &file,
                    &[Page::image(
                        &base,
                        vec![
                            Tag::Ascii(270, xml),
                            Tag::Ascii(65000, format!("case {}", p.accession)),
                        ],
                        None,
                    )],
                )
                .map_err(io)?;
                (file, false)
            }
            // Marker writing on the glass over the tissue, blank label.
            _ => {
                let file = dir.join(format!("slide-{i:03}.svs"));
                let mut base = tissue(w, h, &mut rng);
                text(
                    &mut base,
                    &font,
                    &p.accession,
                    80.0,
                    80.0,
                    90.0,
                    [20, 40, 170],
                    true,
                );
                plant("slide-writing", "image/overview", &p.accession);
                // The whole slide is one small image, so its pixels are
                // given an overview's size: the accession is then about
                // 3 mm tall, as marker writing is (the ink pass measures in
                // mm; at 0.5 µm a pixel it would be a 45 µm speck).
                let desc = aperio_description(&[("AppMag", "20"), ("MPP", "32.0")]);
                let lab = blank(420, 420, [250, 250, 250]);
                write_svs(&file, &base, &desc, Some(&lab)).map_err(io)?;
                (file, false)
            }
        };
        out.push(Truth {
            file,
            label_with_text,
            control: false,
            planted,
        });
        if kind == 5 {
            // A clean control: nothing planted, a blank label, plain name.
            let file = dir.join(format!("control-{i:03}.svs"));
            let base = tissue(w, h, &mut rng);
            let desc = aperio_description(&[("AppMag", "20"), ("MPP", "0.4990")]);
            let lab = blank(420, 420, [250, 250, 250]);
            write_svs(&file, &base, &desc, Some(&lab)).map_err(|e| e.to_string())?;
            out.push(Truth {
                file,
                label_with_text: false,
                control: true,
                planted: Vec::new(),
            });
        }
    }
    let truth = serde_json::to_vec_pretty(&out).map_err(|e| e.to_string())?;
    std::fs::write(dir.join("truth.json"), truth).map_err(|e| e.to_string())?;
    Ok(out)
}

/// How the check did on the corpus, against the Phase 10a gate.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Score {
    pub slides: usize,
    pub metadata_planted: usize,
    pub metadata_caught: usize,
    pub labels_with_text: usize,
    pub labels_caught: usize,
    /// Labels whose planted text OCR read back exactly (informational).
    pub label_lines: usize,
    pub label_lines_read: usize,
    pub filenames_planted: usize,
    pub filenames_caught: usize,
    pub writing_planted: usize,
    pub writing_caught: usize,
    /// Slides with a label that came back `no_findings` (must be 0).
    pub labelled_clean: usize,
    pub controls: usize,
    pub controls_flagged: usize,
    pub median_seconds: f64,
}

impl Score {
    pub fn metadata_recall(&self) -> f64 {
        self.metadata_caught as f64 / self.metadata_planted.max(1) as f64
    }
    pub fn label_recall(&self) -> f64 {
        self.labels_caught as f64 / self.labels_with_text.max(1) as f64
    }
    /// The gate: 100% of metadata, at least 95% of labels with text, and
    /// no labelled slide passed as clean.
    pub fn passes(&self) -> bool {
        self.metadata_caught == self.metadata_planted
            && self.filenames_caught == self.filenames_planted
            && self.label_recall() >= 0.95
            && self.labelled_clean == 0
    }
}

/// Score reports (with the raw OCR text where available) against the truth.
/// `read` gives, per slide, the text OCR read on the label, for the exact
/// read rate; pass empty strings when not known.
pub fn score(truth: &[Truth], reports: &[(Report, String, f64)]) -> Score {
    let mut s = Score {
        slides: truth.len(),
        ..Score::default()
    };
    let mut times: Vec<f64> = Vec::new();
    for (t, (r, read, secs)) in truth.iter().zip(reports) {
        times.push(*secs);
        let has = |loc: &str| r.findings.iter().any(|f| f.location.contains(loc));
        if t.control {
            s.controls += 1;
            if r.status == Status::Flagged {
                s.controls_flagged += 1;
            }
        }
        if t.label_with_text {
            s.labels_with_text += 1;
            let caught = r.findings.iter().any(|f| {
                f.location.starts_with("image/label") || f.location.starts_with("image/macro")
            });
            if caught {
                s.labels_caught += 1;
            }
            if r.status == Status::NoFindings {
                s.labelled_clean += 1;
            }
        }
        for p in &t.planted {
            match p.place.as_str() {
                "metadata" => {
                    s.metadata_planted += 1;
                    if has(&p.location) {
                        s.metadata_caught += 1;
                    }
                }
                "filename" => {
                    s.filenames_planted += 1;
                    if has("name") {
                        s.filenames_caught += 1;
                    }
                }
                "label" => {
                    s.label_lines += 1;
                    // Read back when its digits (or, for a name, its
                    // letters) appear in what OCR read on the label.
                    let digits =
                        |x: &str| x.chars().filter(char::is_ascii_digit).collect::<String>();
                    let letters = |x: &str| {
                        x.chars()
                            .filter(|c| c.is_alphabetic())
                            .flat_map(char::to_lowercase)
                            .collect::<String>()
                    };
                    let want = digits(&p.value);
                    let ok = if want.len() >= 4 {
                        digits(read).contains(&want)
                    } else {
                        letters(read).contains(&letters(&p.value))
                    };
                    if ok {
                        s.label_lines_read += 1;
                    }
                }
                "slide-writing" => {
                    s.writing_planted += 1;
                    if has("image/overview") {
                        s.writing_caught += 1;
                    }
                }
                _ => {}
            }
        }
    }
    times.sort_by(f64::total_cmp);
    s.median_seconds = times.get(times.len() / 2).copied().unwrap_or(0.0);
    s
}
