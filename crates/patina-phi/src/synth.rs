//! Synthetic slides with planted, made-up PHI, for tests and for the
//! Phase 10a gate corpus. Nothing here comes from a real patient: names,
//! numbers and dates are invented.

use std::path::Path;

use crate::images::Rgb;

/// One TIFF tag to write.
#[derive(Debug, Clone)]
pub enum Tag {
    Ascii(u16, String),
    Long(u16, Vec<u32>),
    Short(u16, Vec<u16>),
    Bytes(u16, Vec<u8>),
}

impl Tag {
    fn id(&self) -> u16 {
        match self {
            Tag::Ascii(t, _) | Tag::Long(t, _) | Tag::Short(t, _) | Tag::Bytes(t, _) => *t,
        }
    }
}

/// One page of a synthetic TIFF: an 8-bit RGB image of `width` x `height`,
/// stored uncompressed as one strip or in square tiles, plus extra tags.
#[derive(Debug, Clone)]
pub struct Page {
    pub width: u32,
    pub height: u32,
    /// RGB pixels, `width * height * 3` bytes; grey when empty.
    pub rgb: Vec<u8>,
    pub tags: Vec<Tag>,
    /// Tile size, for a tiled page (a pyramid level); `None` for one strip.
    pub tile: Option<u32>,
}

impl Page {
    pub fn grey(width: u32, height: u32, tags: Vec<Tag>) -> Self {
        Self {
            width,
            height,
            rgb: Vec::new(),
            tags,
            tile: None,
        }
    }

    /// A page from an image.
    pub fn image(img: &Rgb, tags: Vec<Tag>, tile: Option<u32>) -> Self {
        Self {
            width: img.width,
            height: img.height,
            rgb: img.pixels.clone(),
            tags,
            tile,
        }
    }
}

/// Write a little-endian classic TIFF with the given pages.
pub fn write_tiff(path: &Path, pages: &[Page]) -> std::io::Result<()> {
    let mut out: Vec<u8> = b"II*\0\0\0\0\0".to_vec();
    let mut prev_next: usize = 4; // where to patch the next IFD's offset
    for p in pages {
        let n = (p.width * p.height * 3) as usize;
        let pixels = if p.rgb.len() == n {
            p.rgb.clone()
        } else {
            vec![200u8; n]
        };
        let mut tags: Vec<Tag> = vec![
            Tag::Long(256, vec![p.width]),
            Tag::Long(257, vec![p.height]),
            Tag::Short(258, vec![8, 8, 8]),
            Tag::Short(259, vec![1]),
            Tag::Short(262, vec![2]),
            Tag::Short(277, vec![3]),
        ];
        if let Some(ts) = p.tile {
            // Tiles, padded at the right and bottom edges.
            let (cols, rows) = (p.width.div_ceil(ts), p.height.div_ceil(ts));
            let (mut offs, mut counts) = (Vec::new(), Vec::new());
            for ty in 0..rows {
                for tx in 0..cols {
                    pad(&mut out);
                    offs.push(out.len() as u32);
                    for y in ty * ts..(ty + 1) * ts {
                        for x in tx * ts..(tx + 1) * ts {
                            if x < p.width && y < p.height {
                                let i = ((y * p.width + x) * 3) as usize;
                                out.extend_from_slice(&pixels[i..i + 3]);
                            } else {
                                out.extend_from_slice(&[255, 255, 255]);
                            }
                        }
                    }
                    counts.push(ts * ts * 3);
                }
            }
            tags.push(Tag::Long(322, vec![ts]));
            tags.push(Tag::Long(323, vec![ts]));
            tags.push(Tag::Long(324, offs));
            tags.push(Tag::Long(325, counts));
        } else {
            // One strip, word-aligned.
            pad(&mut out);
            let strip = out.len() as u32;
            out.extend_from_slice(&pixels);
            tags.push(Tag::Long(273, vec![strip]));
            tags.push(Tag::Long(278, vec![p.height]));
            tags.push(Tag::Long(279, vec![n as u32]));
        }
        tags.extend(p.tags.iter().cloned());
        tags.sort_by_key(Tag::id);
        // Out-of-line values.
        let mut entries: Vec<(u16, u16, u32, [u8; 4])> = Vec::new();
        for t in &tags {
            let (typ, count, bytes): (u16, u32, Vec<u8>) = match t {
                Tag::Ascii(_, s) => {
                    let mut b = s.as_bytes().to_vec();
                    b.push(0);
                    (2, b.len() as u32, b)
                }
                Tag::Long(_, v) => (
                    4,
                    v.len() as u32,
                    v.iter().flat_map(|x| x.to_le_bytes()).collect(),
                ),
                Tag::Short(_, v) => (
                    3,
                    v.len() as u32,
                    v.iter().flat_map(|x| x.to_le_bytes()).collect(),
                ),
                Tag::Bytes(_, v) => (7, v.len() as u32, v.clone()),
            };
            let mut inline = [0u8; 4];
            if bytes.len() <= 4 {
                inline[..bytes.len()].copy_from_slice(&bytes);
            } else {
                pad(&mut out);
                let off = out.len() as u32;
                out.extend_from_slice(&bytes);
                inline = off.to_le_bytes();
            }
            entries.push((t.id(), typ, count, inline));
        }
        pad(&mut out);
        let ifd = out.len() as u32;
        out[prev_next..prev_next + 4].copy_from_slice(&ifd.to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        for (tag, typ, count, inline) in entries {
            out.extend_from_slice(&tag.to_le_bytes());
            out.extend_from_slice(&typ.to_le_bytes());
            out.extend_from_slice(&count.to_le_bytes());
            out.extend_from_slice(&inline);
        }
        prev_next = out.len();
        out.extend_from_slice(&[0, 0, 0, 0]);
    }
    std::fs::write(path, out)
}

fn pad(out: &mut Vec<u8>) {
    if out.len() % 2 == 1 {
        out.push(0);
    }
}

/// An Aperio-style ImageDescription with the given fields after the header.
pub fn aperio_description(fields: &[(&str, &str)]) -> String {
    let mut s = String::from(
        "Aperio Image Library v12.0.15 \r\n2220x2967 [0,100 2220x2867] (240x240) JPEG/RGB Q=70",
    );
    for (k, v) in fields {
        s.push('|');
        s.push_str(k);
        s.push_str(" = ");
        s.push_str(v);
    }
    s
}

/// A minimal OME-XML document for one RGB image, with extra XML spliced
/// into the `<OME>` element and the image's name.
pub fn ome_xml(image_name: &str, width: u32, height: u32, extra: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<OME xmlns="http://www.openmicroscopy.org/Schemas/OME/2016-06" Creator="patina-phi synth">
{extra}
<Image ID="Image:0" Name="{image_name}"><Pixels ID="Pixels:0" DimensionOrder="XYCZT" Type="uint8" SizeX="{width}" SizeY="{height}" SizeC="3" SizeZ="1" SizeT="1" PhysicalSizeX="0.5" PhysicalSizeY="0.5"><Channel ID="Channel:0:0" SamplesPerPixel="3"/><TiffData/></Pixels></Image>
</OME>"#
    )
}

/// A small brightfield slide for slide-QC tests: white glass with a pink
/// disc of tissue `radius` pixels across the middle (dotted with nuclei
/// when `sharp`), written as a tiled Aperio-style TIFF whose pixels are
/// `mpp` µm.
pub fn tissue_slide(
    path: &Path,
    size: u32,
    radius: f64,
    sharp: bool,
    mpp: f64,
) -> std::io::Result<()> {
    let mut pixels = Vec::with_capacity((size * size * 3) as usize);
    let c = f64::from(size) / 2.0;
    for y in 0..size {
        for x in 0..size {
            let d = ((f64::from(x) - c).powi(2) + (f64::from(y) - c).powi(2)).sqrt();
            let p = if d > radius {
                [244, 244, 246]
            } else if sharp && (x * 7 + y * 13) % 5 == 0 {
                [70, 40, 120]
            } else {
                [222, 150, 190]
            };
            pixels.extend_from_slice(&p);
        }
    }
    let desc = aperio_description(&[("AppMag", "20"), ("MPP", &format!("{mpp}"))]);
    write_tiff(
        path,
        &[Page {
            width: size,
            height: size,
            rgb: pixels,
            tags: vec![Tag::Ascii(270, desc)],
            tile: Some(256),
        }],
    )
}
