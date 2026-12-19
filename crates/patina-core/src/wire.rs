//! Multichannel tiles on the wire, between the server and `patina-remote`.
//!
//! RGB tiles travel as JPEG or PNG. Intensity planes cannot, so they go
//! as `application/x-patina-channels`: the magic `PCH1`, the pixel type
//! (one byte: 0 u8, 1 u16, 2 u32, 3 f32), the tile width and height and
//! the channel count (u32 little-endian each), each channel index (u32),
//! then the planes back to back, little-endian and row-major, as
//! [`TileData::Channels`] holds them. HTTP compression, where the server
//! applies it, shrinks them on the way.
//!
//! Raw planes are big (a 512 x 512 tile of four 16-bit channels is 2 MB)
//! and noisy, so they hardly compress. For looking at a slide, a client
//! may ask for *view tiles* instead ([`ViewTile`],
//! `application/x-patina-view`): each channel scaled to 8 bits on a fixed
//! square-root curve and sent as a greyscale JPEG, 10 to 20 times smaller.
//! The curve's top is the same for every tile of an image (see
//! [`view_scale`]), so tiles meet without seams, and the client maps the
//! codes back to raw units, so channel ranges and colours work as before.
//! Values are then approximate; analysis reads raw planes.

use crate::{PatinaError, PixelType, Result, Tile, TileData};

pub const CHANNELS_MIME: &str = "application/x-patina-channels";
const MAGIC: &[u8; 4] = b"PCH1";

fn code(p: PixelType) -> u8 {
    match p {
        PixelType::U8 => 0,
        PixelType::U16 => 1,
        PixelType::U32 => 2,
        PixelType::F32 => 3,
    }
}

/// The wire form of a multichannel tile; `None` for other tiles.
pub fn encode_channels(tile: &Tile) -> Option<Vec<u8>> {
    let TileData::Channels {
        pixel_type,
        channels,
        planes,
    } = &tile.data
    else {
        return None;
    };
    let mut out =
        Vec::with_capacity(17 + channels.len() * 4 + planes.iter().map(Vec::len).sum::<usize>());
    out.extend_from_slice(MAGIC);
    out.push(code(*pixel_type));
    for v in [tile.width, tile.height, channels.len() as u32] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    for c in channels {
        out.extend_from_slice(&c.to_le_bytes());
    }
    for p in planes {
        out.extend_from_slice(p);
    }
    Some(out)
}

/// A multichannel tile back from its wire form.
pub fn decode_channels(bytes: &[u8]) -> Result<Tile> {
    let bad = |m: &str| PatinaError::Backend(format!("multichannel tile: {m}"));
    if bytes.len() < 17 || &bytes[..4] != MAGIC {
        return Err(bad("not a Patina channel tile"));
    }
    let pixel_type = pixel_type(bytes[4]).ok_or_else(|| bad("unknown pixel type"))?;
    let u32_at = |i: usize| -> Result<u32> {
        let b = bytes.get(i..i + 4).ok_or_else(|| bad("truncated"))?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    };
    let (w, h, n) = (u32_at(5)?, u32_at(9)?, u32_at(13)? as usize);
    let mut at = 17;
    let mut channels = Vec::with_capacity(n);
    for _ in 0..n {
        channels.push(u32_at(at)?);
        at += 4;
    }
    let size = w as usize * h as usize * pixel_type.bytes();
    if bytes.len() != at + size * n {
        return Err(bad("wrong length"));
    }
    let planes = (0..n)
        .map(|i| bytes[at + i * size..at + (i + 1) * size].to_vec())
        .collect();
    Ok(Tile {
        width: w,
        height: h,
        data: TileData::Channels {
            pixel_type,
            channels,
            planes,
        },
    })
}

pub const VIEW_MIME: &str = "application/x-patina-view";
const VIEW_MAGIC: &[u8; 4] = b"PCV1";

/// How a view tile's 8-bit codes map to raw values.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ViewCurve {
    /// `code = 255 v / top`. For 8-bit images (top 255).
    Linear,
    /// `code = 255 sqrt(v / top)`: finer steps for dim values, where
    /// fluorescence channels spend most of their range.
    Sqrt,
}

/// A channel's curve: kind and top (raw values above it saturate).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ViewScale {
    pub curve: ViewCurve,
    pub top: f32,
}

impl ViewScale {
    /// The 8-bit code of a raw value.
    pub fn code(self, v: f32) -> u8 {
        let f = (v / self.top).clamp(0.0, 1.0);
        let f = match self.curve {
            ViewCurve::Linear => f,
            ViewCurve::Sqrt => f.sqrt(),
        };
        (f * 255.0).round() as u8
    }

    /// The raw value of each code.
    pub fn values(self) -> [f32; 256] {
        std::array::from_fn(|c| {
            let f = c as f32 / 255.0;
            self.top
                * match self.curve {
                    ViewCurve::Linear => f,
                    ViewCurve::Sqrt => f * f,
                }
        })
    }
}

/// The curve for a channel, from the largest value in the image's coarsest
/// level. Full-resolution pixels peak higher than the averaged-down
/// coarsest level, hence the headroom. Every server picks the same scale
/// for the same image, so tiles cached from different servers agree.
pub fn view_scale(pixel_type: PixelType, coarse_max: f32) -> ViewScale {
    match pixel_type {
        PixelType::U8 => ViewScale {
            curve: ViewCurve::Linear,
            top: 255.0,
        },
        _ => {
            let cap = pixel_type.max_value() as f32;
            let top = (coarse_max * 2.0).ceil().clamp(255.0, cap.max(255.0));
            ViewScale {
                curve: ViewCurve::Sqrt,
                top: if top.is_finite() { top } else { 65_535.0 },
            }
        }
    }
}

/// One channel of a view tile: its 8-bit codes as a greyscale JPEG.
#[derive(Debug, Clone, PartialEq)]
pub struct ViewChannel {
    pub index: u32,
    pub scale: ViewScale,
    pub jpeg: Vec<u8>,
}

/// A multichannel tile for looking at: per channel, 8-bit codes on a
/// [`ViewScale`], JPEG-compressed. On the wire: `PCV1`, the image's pixel
/// type (as in `PCH1`), width, height and channel count (u32 LE); then per
/// channel its index (u32), curve (u8: 0 linear, 1 sqrt), top (f32), JPEG
/// length (u32) and the JPEG.
#[derive(Debug, Clone, PartialEq)]
pub struct ViewTile {
    pub width: u32,
    pub height: u32,
    pub pixel_type: PixelType,
    pub channels: Vec<ViewChannel>,
}

impl ViewTile {
    /// Scale a multichannel tile's planes to codes and compress each with
    /// `jpeg(codes, width, height)`. `scale` gives each channel's curve.
    pub fn from_tile(
        tile: &Tile,
        scale: impl Fn(u32) -> ViewScale,
        jpeg: impl Fn(&[u8], u32, u32) -> Result<Vec<u8>>,
    ) -> Result<Self> {
        let TileData::Channels {
            pixel_type,
            channels,
            planes,
        } = &tile.data
        else {
            return Err(PatinaError::Backend(
                "view tile: not a multichannel tile".into(),
            ));
        };
        let n = tile.width as usize * tile.height as usize;
        let mut out = Vec::with_capacity(channels.len());
        for (&index, plane) in channels.iter().zip(planes) {
            let s = scale(index);
            let have = n.min(plane.len() / pixel_type.bytes());
            let mut codes = vec![0u8; n];
            match pixel_type {
                PixelType::U8 => codes[..have].copy_from_slice(&plane[..have]),
                PixelType::U16 => {
                    // A lookup per value beats a sqrt per pixel.
                    let lut: Vec<u8> = (0..=u16::MAX).map(|v| s.code(f32::from(v))).collect();
                    for (c, b) in codes.iter_mut().zip(plane.as_chunks::<2>().0) {
                        *c = lut[usize::from(u16::from_le_bytes(*b))];
                    }
                }
                _ => {
                    for (i, c) in codes.iter_mut().enumerate().take(have) {
                        *c = s.code(pixel_type.sample(plane, i));
                    }
                }
            }
            out.push(ViewChannel {
                index,
                scale: s,
                jpeg: jpeg(&codes, tile.width, tile.height)?,
            });
        }
        Ok(Self {
            width: tile.width,
            height: tile.height,
            pixel_type: *pixel_type,
            channels: out,
        })
    }

    /// Back to channel planes in the image's own pixel type, decoding each
    /// JPEG with `unjpeg` (to `width * height` greyscale bytes).
    pub fn to_tile(&self, unjpeg: impl Fn(&[u8]) -> Result<Vec<u8>>) -> Result<Tile> {
        let n = self.width as usize * self.height as usize;
        let mut planes = Vec::with_capacity(self.channels.len());
        for ch in &self.channels {
            let mut codes = unjpeg(&ch.jpeg)?;
            codes.resize(n, 0);
            let values = ch.scale.values();
            let plane = match self.pixel_type {
                PixelType::U8 => codes,
                PixelType::U16 => {
                    let lut: [u16; 256] = std::array::from_fn(|c| values[c].round() as u16);
                    codes
                        .iter()
                        .flat_map(|&c| lut[usize::from(c)].to_le_bytes())
                        .collect()
                }
                PixelType::U32 => codes
                    .iter()
                    .flat_map(|&c| (values[usize::from(c)].round() as u32).to_le_bytes())
                    .collect(),
                PixelType::F32 => codes
                    .iter()
                    .flat_map(|&c| values[usize::from(c)].to_le_bytes())
                    .collect(),
            };
            planes.push(plane);
        }
        Ok(Tile {
            width: self.width,
            height: self.height,
            data: TileData::Channels {
                pixel_type: self.pixel_type,
                channels: self.channels.iter().map(|c| c.index).collect(),
                planes,
            },
        })
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(
            17 + self
                .channels
                .iter()
                .map(|c| 13 + c.jpeg.len())
                .sum::<usize>(),
        );
        out.extend_from_slice(VIEW_MAGIC);
        out.push(code(self.pixel_type));
        for v in [self.width, self.height, self.channels.len() as u32] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        for c in &self.channels {
            out.extend_from_slice(&c.index.to_le_bytes());
            out.push(match c.scale.curve {
                ViewCurve::Linear => 0,
                ViewCurve::Sqrt => 1,
            });
            out.extend_from_slice(&c.scale.top.to_le_bytes());
            out.extend_from_slice(&(c.jpeg.len() as u32).to_le_bytes());
            out.extend_from_slice(&c.jpeg);
        }
        out
    }

    pub fn decode(bytes: &[u8]) -> Result<Self> {
        let bad = |m: &str| PatinaError::Backend(format!("view tile: {m}"));
        if bytes.len() < 17 || &bytes[..4] != VIEW_MAGIC {
            return Err(bad("not a Patina view tile"));
        }
        let pixel_type = pixel_type(bytes[4]).ok_or_else(|| bad("unknown pixel type"))?;
        let take = |at: &mut usize, len: usize| -> Result<&[u8]> {
            let b = bytes.get(*at..*at + len).ok_or_else(|| bad("truncated"))?;
            *at += len;
            Ok(b)
        };
        let u32_at = |at: &mut usize| -> Result<u32> {
            let b = take(at, 4)?;
            Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        };
        let mut at = 5;
        let (width, height, n) = (u32_at(&mut at)?, u32_at(&mut at)?, u32_at(&mut at)?);
        let mut channels = Vec::with_capacity(n.min(1024) as usize);
        for _ in 0..n {
            let index = u32_at(&mut at)?;
            let curve = match take(&mut at, 1)?[0] {
                0 => ViewCurve::Linear,
                1 => ViewCurve::Sqrt,
                _ => return Err(bad("unknown curve")),
            };
            let top = f32::from_bits(u32_at(&mut at)?);
            let len = u32_at(&mut at)? as usize;
            let jpeg = take(&mut at, len)?.to_vec();
            channels.push(ViewChannel {
                index,
                scale: ViewScale { curve, top },
                jpeg,
            });
        }
        if at != bytes.len() {
            return Err(bad("wrong length"));
        }
        Ok(Self {
            width,
            height,
            pixel_type,
            channels,
        })
    }
}

fn pixel_type(b: u8) -> Option<PixelType> {
    Some(match b {
        0 => PixelType::U8,
        1 => PixelType::U16,
        2 => PixelType::U32,
        3 => PixelType::F32,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let t = Tile {
            width: 2,
            height: 1,
            data: TileData::Channels {
                pixel_type: PixelType::U16,
                channels: vec![0, 3],
                planes: vec![vec![1, 0, 2, 0], vec![3, 0, 4, 0]],
            },
        };
        let b = encode_channels(&t).unwrap();
        assert_eq!(decode_channels(&b).unwrap(), t);
        assert!(decode_channels(&b[..b.len() - 1]).is_err());
        assert!(encode_channels(&Tile::rgba(1, 1, vec![0; 4])).is_none());
    }

    #[test]
    fn view_tiles_round_trip_within_a_step() {
        let values: Vec<u16> = vec![0, 10, 100, 1000, 5000, 9000, 20000];
        let plane: Vec<u8> = values.iter().flat_map(|v| v.to_le_bytes()).collect();
        let t = Tile {
            width: values.len() as u32,
            height: 1,
            data: TileData::Channels {
                pixel_type: PixelType::U16,
                channels: vec![4],
                planes: vec![plane],
            },
        };
        let scale = view_scale(PixelType::U16, 5000.0);
        assert_eq!(scale.top, 10_000.0);
        // A stand-in "codec" that keeps the codes exactly.
        let v = ViewTile::from_tile(&t, |_| scale, |c, _, _| Ok(c.to_vec())).unwrap();
        let wire = v.encode();
        let back = ViewTile::decode(&wire).unwrap();
        assert_eq!(back, v);
        assert!(ViewTile::decode(&wire[..wire.len() - 1]).is_err());
        let tile = back.to_tile(|b| Ok(b.to_vec())).unwrap();
        let TileData::Channels {
            planes,
            channels,
            pixel_type,
        } = tile.data
        else {
            panic!()
        };
        assert_eq!((channels, pixel_type), (vec![4], PixelType::U16));
        let got: Vec<u16> = planes[0]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| u16::from_le_bytes(*b))
            .collect();
        for (v, g) in values.iter().zip(&got) {
            let v = f32::from(*v).min(scale.top);
            // One code's width on a sqrt curve: 2 sqrt(v top) / 255, plus one.
            let step = 2.0 * (v * scale.top).sqrt() / 255.0 + 1.0;
            assert!((v - f32::from(*g)).abs() <= step, "{v} came back as {g}");
        }
        // Above the top saturates.
        assert_eq!(*got.last().unwrap() as f32, scale.top);
    }

    #[test]
    fn eight_bit_scale_is_the_identity() {
        let s = view_scale(PixelType::U8, 12.0);
        for v in [0u8, 1, 77, 255] {
            assert_eq!(s.values()[usize::from(s.code(f32::from(v)))], f32::from(v));
        }
    }
}
