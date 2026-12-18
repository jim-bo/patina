//! Writing a rendered figure: PNG and TIFF rasters that record their print
//! resolution, and SVG with the panels embedded as images and every letter,
//! scale bar and box as editable vectors.

use std::io::Cursor;

use base64::Engine;

use crate::Rendered;
use crate::draw;
use crate::layout::MM_PER_INCH;

/// An export format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Png,
    Tiff,
    Svg,
}

impl Format {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s.to_ascii_lowercase().as_str() {
            "png" => Ok(Format::Png),
            "tif" | "tiff" => Ok(Format::Tiff),
            "svg" => Ok(Format::Svg),
            _ => Err(format!("format is png, tiff or svg, not {s}")),
        }
    }

    /// The format a file name asks for, by its extension.
    pub fn of_path(path: &str) -> Option<Self> {
        let ext = path.rsplit_once('.')?.1;
        Format::parse(ext).ok()
    }

    pub fn extension(self) -> &'static str {
        match self {
            Format::Png => "png",
            Format::Tiff => "tif",
            Format::Svg => "svg",
        }
    }
}

/// Encode `r` as `format`.
pub fn encode(r: &Rendered, format: Format) -> Result<Vec<u8>, String> {
    match format {
        Format::Png => png(r),
        Format::Tiff => tiff(r),
        Format::Svg => svg(r),
    }
}

fn png_bytes(width: u32, height: u32, rgb: &[u8], dpi: Option<f64>) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, width, height);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        if let Some(dpi) = dpi {
            let ppm = (dpi / MM_PER_INCH * 1000.0).round() as u32;
            enc.set_pixel_dims(Some(png::PixelDimensions {
                xppu: ppm,
                yppu: ppm,
                unit: png::Unit::Meter,
            }));
        }
        // Tagged as sRGB, which is what the panels are shaded in.
        enc.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
        let mut w = enc.write_header().map_err(|e| e.to_string())?;
        w.write_image_data(rgb).map_err(|e| e.to_string())?;
    }
    Ok(out)
}

/// PNG, RGB, with its dpi in the pHYs chunk.
pub fn png(r: &Rendered) -> Result<Vec<u8>, String> {
    png_bytes(r.width, r.height, &r.rgb(), Some(r.dpi))
}

/// Uncompressed RGB TIFF with XResolution and YResolution in dots per inch.
pub fn tiff(r: &Rendered) -> Result<Vec<u8>, String> {
    use tiff::encoder::{Rational, TiffEncoder, colortype};
    use tiff::tags::ResolutionUnit;
    let mut buf = Cursor::new(Vec::new());
    {
        let mut enc = TiffEncoder::new(&mut buf).map_err(|e| e.to_string())?;
        let mut img = enc
            .new_image::<colortype::RGB8>(r.width, r.height)
            .map_err(|e| e.to_string())?;
        let d = Rational {
            n: (r.dpi * 100.0).round() as u32,
            d: 100,
        };
        img.resolution(ResolutionUnit::Inch, d);
        img.write_data(&r.rgb()).map_err(|e| e.to_string())?;
    }
    Ok(buf.into_inner())
}

/// SVG at the figure's physical size. Each panel is an embedded PNG at the
/// export resolution; overlays are vectors.
pub fn svg(r: &Rendered) -> Result<Vec<u8>, String> {
    if r.simulate.is_some() {
        return Err("colour-blindness previews are PNG or TIFF only".into());
    }
    let (wmm, hmm) = (r.layout.width_mm, r.layout.height_mm);
    let mut s = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="{wmm:.2}mm" height="{hmm:.2}mm" viewBox="0 0 {} {}">
<rect width="100%" height="100%" fill="white"/>
"#,
        r.width, r.height
    );
    for (info, raster) in r.info.iter().zip(&r.rasters) {
        let [x, y, w, h] = info.rect;
        let rgb: Vec<u8> = raster
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[1], p[2]])
            .collect();
        let png = png_bytes(w, h, &rgb, Some(r.dpi))?;
        let b64 = base64::engine::general_purpose::STANDARD.encode(png);
        s.push_str(&format!(
            r#"<image id="panel-{}" x="{x}" y="{y}" width="{w}" height="{h}" preserveAspectRatio="none" xlink:href="data:image/png;base64,{b64}"/>
"#,
            info.letter
        ));
    }
    s.push_str(&draw::svg(&r.shapes));
    s.push_str("</svg>\n");
    Ok(s.into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::tests::{Flat, he};
    use crate::render::{Options, render};
    use crate::{Deficiency, Figure};

    fn figure() -> Rendered {
        let mut f = Figure::new("F");
        f.width_mm = 89.0;
        f.panels = vec![
            he("p1", [0.0, 0.0, 4000.0, 4000.0]),
            he("p2", [0.0, 0.0, 4000.0, 4000.0]),
        ];
        render(&f, &Flat, Options::default())
    }

    #[test]
    fn png_records_size_and_dpi() {
        let r = figure();
        let bytes = png(&r).unwrap();
        let dec = png::Decoder::new(Cursor::new(&bytes));
        let reader = dec.read_info().unwrap();
        let info = reader.info();
        assert_eq!((info.width, info.height), (r.width, r.height));
        assert_eq!(info.width, 1051, "89 mm at 300 dpi");
        let d = info.pixel_dims.unwrap();
        // 300 dpi = 11811 pixels per metre.
        assert_eq!(d.xppu, 11811);
    }

    #[test]
    fn tiff_records_dpi() {
        let r = figure();
        let bytes = tiff(&r).unwrap();
        let mut dec = tiff::decoder::Decoder::new(Cursor::new(bytes)).unwrap();
        assert_eq!(dec.dimensions().unwrap(), (r.width, r.height));
        let xr = dec.get_tag(tiff::tags::Tag::XResolution).unwrap();
        let tiff::decoder::ifd::Value::Rational(n, d) = xr else {
            panic!("{xr:?}")
        };
        assert_eq!(f64::from(n) / f64::from(d), 300.0);
    }

    #[test]
    fn svg_has_physical_size_embedded_panels_and_vector_text() {
        let r = figure();
        let s = String::from_utf8(svg(&r).unwrap()).unwrap();
        assert!(s.contains(r#"width="89.00mm""#), "{}", &s[..300]);
        assert_eq!(s.matches("<image ").count(), 2);
        assert!(s.contains(">a</text>") && s.contains(">b</text>"));
        assert!(s.contains("µm</text>"));
    }

    #[test]
    fn simulated_previews_are_raster_only() {
        let mut r = figure();
        r.simulate = Some(Deficiency::Deuteranopia);
        assert!(svg(&r).is_err());
        assert!(png(&r).is_ok());
    }

    #[test]
    fn formats_from_paths() {
        assert_eq!(Format::of_path("/a/fig.TIF"), Some(Format::Tiff));
        assert_eq!(Format::of_path("fig.svg"), Some(Format::Svg));
        assert_eq!(Format::of_path("fig"), None);
    }
}
