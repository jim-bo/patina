//! Turns tiles into RGBA pixels with a mipmap chain, on worker threads.
//!
//! Multichannel tiles for the viewer stay as channel planes ([`RawTile`]):
//! the GPU blends them (see `render.rs`), so a change of colour, range or
//! gamma never re-reads a tile. [`decode`] still blends on the CPU for the
//! overview, thumbnails and other one-off images.

use patina_core::{ChannelDisplay, PixelType, Tile, TileData, TileFormat, composite};

/// Channels the GPU blends in one tile at most: wgpu's guaranteed number of
/// texture array layers. Tiles with more visible channels blend on the CPU.
pub const MAX_GPU_CHANNELS: usize = 256;

/// How a [`RawTile`] stores samples on the GPU.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RawFormat {
    /// 8 and 16-bit samples, as `R16Uint`.
    U16,
    /// 32-bit integer and float samples, as `R32Float`.
    F32,
}

impl RawFormat {
    pub fn for_pixel_type(t: PixelType) -> Self {
        match t {
            PixelType::U8 | PixelType::U16 => RawFormat::U16,
            PixelType::U32 | PixelType::F32 => RawFormat::F32,
        }
    }

    pub fn bytes(self) -> usize {
        match self {
            RawFormat::U16 => 2,
            RawFormat::F32 => 4,
        }
    }
}

/// Channel planes of one tile in raw units, ready to upload as a texture
/// array with one layer per channel.
#[derive(Debug, Clone, PartialEq)]
pub struct RawTile {
    pub width: u32,
    pub height: u32,
    /// The channel number of each layer.
    pub channels: Vec<u32>,
    pub format: RawFormat,
    /// Layers one after another, little-endian samples in `format`.
    pub data: Vec<u8>,
}

impl RawTile {
    /// Convert channel planes. Planes shorter than the tile are padded with
    /// zeros.
    pub fn new(
        width: u32,
        height: u32,
        pixel_type: PixelType,
        channels: Vec<u32>,
        planes: &[Vec<u8>],
    ) -> Self {
        let n = width as usize * height as usize;
        let format = RawFormat::for_pixel_type(pixel_type);
        let mut data = Vec::with_capacity(n * format.bytes() * planes.len());
        for plane in planes {
            let have = n.min(plane.len() / pixel_type.bytes());
            match pixel_type {
                PixelType::U8 => {
                    data.extend(
                        plane[..have]
                            .iter()
                            .flat_map(|v| u16::from(*v).to_le_bytes()),
                    );
                }
                PixelType::U16 => data.extend_from_slice(&plane[..have * 2]),
                PixelType::F32 => data.extend_from_slice(&plane[..have * 4]),
                _ => data.extend((0..have).flat_map(|i| pixel_type.sample(plane, i).to_le_bytes())),
            }
            data.resize(data.len() + (n - have) * format.bytes(), 0);
        }
        Self {
            width,
            height,
            channels,
            format,
            data,
        }
    }

    /// One layer's bytes.
    #[cfg(test)]
    pub fn layer(&self, i: usize) -> &[u8] {
        let len = self.width as usize * self.height as usize * self.format.bytes();
        &self.data[i * len..(i + 1) * len]
    }
}

/// A tile ready for the GPU: RGBA with mips, or channel planes the GPU
/// blends.
#[derive(Debug, Clone, PartialEq)]
pub enum TileImage {
    Rgba(Decoded),
    Channels(RawTile),
}

/// Decode a tile for the viewer's GPU renderer: multichannel tiles stay as
/// planes (unless they have more channels than the GPU path takes), the
/// rest decode to RGBA with mips as in [`decode`].
pub fn decode_for_gpu(tile: Tile, displays: &[ChannelDisplay]) -> Result<TileImage, String> {
    match tile.data {
        TileData::Channels {
            pixel_type,
            channels,
            planes,
        } if channels.len() <= MAX_GPU_CHANNELS && tile.width > 0 && tile.height > 0 => {
            Ok(TileImage::Channels(RawTile::new(
                tile.width,
                tile.height,
                pixel_type,
                channels,
                &planes,
            )))
        }
        _ => decode(tile, true, displays).map(TileImage::Rgba),
    }
}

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
    fn raw_tiles_keep_raw_units() {
        let t = Tile {
            width: 2,
            height: 1,
            data: TileData::Channels {
                pixel_type: PixelType::U8,
                channels: vec![3, 5],
                planes: vec![vec![7, 255], vec![1]],
            },
        };
        let TileImage::Channels(r) = decode_for_gpu(t, &[]).unwrap() else {
            panic!("expected planes")
        };
        assert_eq!((r.format, r.channels.clone()), (RawFormat::U16, vec![3, 5]));
        assert_eq!(r.layer(0), &[7, 0, 255, 0]);
        // Short planes are padded.
        assert_eq!(r.layer(1), &[1, 0, 0, 0]);

        let plane: Vec<u8> = [70_000u32, 3]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        let r = RawTile::new(2, 1, PixelType::U32, vec![0], &[plane]);
        assert_eq!(r.format, RawFormat::F32);
        assert_eq!(&r.layer(0)[..4], &70_000f32.to_le_bytes());
    }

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
