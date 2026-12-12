//! Turns tiles into RGBA pixels with a mipmap chain, on worker threads.

use patina_core::{ChannelDisplay, Tile, TileData, TileFormat, composite};

/// A decoded tile ready for upload: level 0 first, each mip half the size.
#[derive(Debug, Clone, PartialEq)]
pub struct Decoded {
    pub width: u32,
    pub height: u32,
    /// RGBA8 rows for each mip level, `mips[0]` is full size.
    pub mips: Vec<Vec<u8>>,
}

impl Decoded {
    pub fn pixels(&self) -> &[u8] {
        &self.mips[0]
    }

    pub fn mip_size(&self, level: usize) -> (u32, u32) {
        ((self.width >> level).max(1), (self.height >> level).max(1))
    }
}

/// Decode a tile to RGBA8. `mips` builds the chain down to 1x1.
/// Multichannel tiles are blended with `displays` (indexed by channel).
pub fn decode(tile: Tile, mips: bool, displays: &[ChannelDisplay]) -> Result<Decoded, String> {
    let (width, height, px) = match tile.data {
        TileData::Rgba8(px) => (tile.width, tile.height, px),
        TileData::Channels {
            pixel_type,
            channels,
            planes,
        } => {
            let n = tile.width as usize * tile.height as usize;
            (
                tile.width,
                tile.height,
                composite(pixel_type, &channels, &planes, n, displays),
            )
        }
        TileData::Encoded { format, bytes } => {
            let fmt = match format {
                TileFormat::Jpeg => image::ImageFormat::Jpeg,
                TileFormat::Png => image::ImageFormat::Png,
            };
            let img = image::load_from_memory_with_format(&bytes, fmt)
                .map_err(|e| format!("decode {format:?}: {e}"))?
                .into_rgba8();
            (img.width(), img.height(), img.into_raw())
        }
    };
    if px.len() != width as usize * height as usize * 4 || width == 0 || height == 0 {
        return Err(format!("tile buffer does not match {width}x{height}"));
    }
    let mut out = Decoded {
        width,
        height,
        mips: vec![px],
    };
    if mips {
        let (mut w, mut h) = (width, height);
        while w > 1 || h > 1 {
            let next = half(out.mips.last().expect("mip 0"), w, h);
            w = (w / 2).max(1);
            h = (h / 2).max(1);
            out.mips.push(next);
        }
    }
    Ok(out)
}

/// Box-filter an RGBA8 image to half size (rounding down, at least 1).
pub fn half(src: &[u8], w: u32, h: u32) -> Vec<u8> {
    let (nw, nh) = ((w / 2).max(1), (h / 2).max(1));
    let (w, h) = (w as usize, h as usize);
    let mut out = Vec::with_capacity(nw as usize * nh as usize * 4);
    for y in 0..nh as usize {
        let y0 = (2 * y).min(h - 1);
        let y1 = (2 * y + 1).min(h - 1);
        for x in 0..nw as usize {
            let x0 = (2 * x).min(w - 1);
            let x1 = (2 * x + 1).min(w - 1);
            for c in 0..4 {
                let s = u32::from(src[(y0 * w + x0) * 4 + c])
                    + u32::from(src[(y0 * w + x1) * 4 + c])
                    + u32::from(src[(y1 * w + x0) * 4 + c])
                    + u32::from(src[(y1 * w + x1) * 4 + c]);
                out.push(((s + 2) / 4) as u8);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mip_chain_ends_at_one_pixel() {
        let t = Tile::rgba(5, 3, vec![200; 5 * 3 * 4]);
        let d = decode(t, true, &[]).unwrap();
        let sizes: Vec<_> = (0..d.mips.len()).map(|i| d.mip_size(i)).collect();
        assert_eq!(sizes, vec![(5, 3), (2, 1), (1, 1)]);
        for (i, m) in d.mips.iter().enumerate() {
            let (w, h) = d.mip_size(i);
            assert_eq!(m.len(), (w * h * 4) as usize);
            assert!(m.iter().all(|v| *v == 200));
        }
    }

    #[test]
    fn decodes_png() {
        let img = image::RgbaImage::from_pixel(4, 2, image::Rgba([1, 2, 3, 255]));
        let mut bytes = std::io::Cursor::new(Vec::new());
        img.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
        let t = Tile {
            width: 0,
            height: 0,
            data: TileData::Encoded {
                format: TileFormat::Png,
                bytes: bytes.into_inner(),
            },
        };
        let d = decode(t, false, &[]).unwrap();
        assert_eq!((d.width, d.height, d.mips.len()), (4, 2, 1));
        assert_eq!(&d.pixels()[..4], &[1, 2, 3, 255]);
    }
}
