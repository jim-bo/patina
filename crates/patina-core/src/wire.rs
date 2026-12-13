//! Multichannel tiles on the wire, between the server and `patina-remote`.
//!
//! RGB tiles travel as JPEG or PNG. Intensity planes cannot, so they go
//! as `application/x-patina-channels`: the magic `PCH1`, the pixel type
//! (one byte: 0 u8, 1 u16, 2 u32, 3 f32), the tile width and height and
//! the channel count (u32 little-endian each), each channel index (u32),
//! then the planes back to back, little-endian and row-major, as
//! [`TileData::Channels`] holds them. HTTP compression, where the server
//! applies it, shrinks them on the way.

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
    let pixel_type = match bytes[4] {
        0 => PixelType::U8,
        1 => PixelType::U16,
        2 => PixelType::U32,
        3 => PixelType::F32,
        _ => return Err(bad("unknown pixel type")),
    };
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
}
