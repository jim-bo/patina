//! Multichannel images: brightfield RGB is one case, fluorescence and
//! multiplexed imaging (CODEX, CyCIF, 40 to 60+ channels at 8, 16 or 32 bits)
//! the other.
//!
//! Phase 1 makes the data model ready: [`SlideInfo`](crate::SlideInfo)
//! describes channels and the pixel type, tiles can carry per-channel planes,
//! and [`TileSource::tile_channels`](crate::TileSource::tile_channels) reads
//! only the channels on screen. The viewer composites channels with
//! [`composite`] for now; the multiplex phase moves that to the GPU with a
//! channel panel for colours, ranges and toggles.

use serde::{Deserialize, Serialize};

/// How one channel sample is stored. Multi-byte samples are little-endian
/// in tile planes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PixelType {
    U8,
    U16,
    U32,
    F32,
}

impl PixelType {
    pub fn bytes(self) -> usize {
        match self {
            PixelType::U8 => 1,
            PixelType::U16 => 2,
            PixelType::U32 | PixelType::F32 => 4,
        }
    }

    /// The largest value of the type; 1.0 for float, which is assumed to be
    /// normalised until real ranges are known.
    pub fn max_value(self) -> f64 {
        match self {
            PixelType::U8 => 255.0,
            PixelType::U16 => 65_535.0,
            PixelType::U32 => 4_294_967_295.0,
            PixelType::F32 => 1.0,
        }
    }

    /// Read sample `i` of a plane as a float.
    pub fn sample(self, plane: &[u8], i: usize) -> f32 {
        let b = self.bytes();
        let s = &plane[i * b..(i + 1) * b];
        match self {
            PixelType::U8 => f32::from(s[0]),
            PixelType::U16 => f32::from(u16::from_le_bytes([s[0], s[1]])),
            PixelType::U32 => u32::from_le_bytes([s[0], s[1], s[2], s[3]]) as f32,
            PixelType::F32 => f32::from_le_bytes([s[0], s[1], s[2], s[3]]),
        }
    }
}

/// What is known about one channel.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct ChannelInfo {
    /// Marker or stain name, such as `DAPI` or `CD8`.
    pub name: String,
    /// Emission wavelength in nanometres, when recorded.
    #[serde(default)]
    pub emission_nm: Option<f64>,
    /// Excitation wavelength in nanometres, when recorded.
    #[serde(default)]
    pub excitation_nm: Option<f64>,
    /// A display colour stored in the file, when there is one.
    #[serde(default)]
    pub color: Option<[u8; 3]>,
}

/// The channel layout of a slide.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub enum Channels {
    /// 8-bit RGB brightfield (H&E, IHC). Tiles are RGBA or JPEG/PNG.
    #[default]
    Rgb,
    /// Separate intensity channels, such as fluorescence or multiplexed
    /// imaging. Tiles carry one plane per requested channel.
    Multi {
        pixel_type: PixelType,
        channels: Vec<ChannelInfo>,
    },
}

impl Channels {
    pub fn is_rgb(&self) -> bool {
        matches!(self, Channels::Rgb)
    }

    /// Number of intensity channels (3 for RGB).
    pub fn count(&self) -> usize {
        match self {
            Channels::Rgb => 3,
            Channels::Multi { channels, .. } => channels.len(),
        }
    }

    pub fn pixel_type(&self) -> PixelType {
        match self {
            Channels::Rgb => PixelType::U8,
            Channels::Multi { pixel_type, .. } => *pixel_type,
        }
    }
}

/// How one channel is shown: colour, intensity window, gamma, on or off.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ChannelDisplay {
    pub color: [u8; 3],
    /// Intensities at or below this show black.
    pub min: f32,
    /// Intensities at or above this show the full colour.
    pub max: f32,
    pub gamma: f32,
    pub visible: bool,
}

/// Colours for channels without a stored colour or wavelength.
const PALETTE: [[u8; 3]; 8] = [
    [0, 110, 255],
    [0, 255, 0],
    [255, 0, 0],
    [255, 0, 255],
    [0, 255, 255],
    [255, 255, 0],
    [255, 128, 0],
    [255, 255, 255],
];

/// An approximate display colour for an emission wavelength.
pub fn wavelength_color(nm: f64) -> [u8; 3] {
    match nm {
        x if x < 470.0 => [0, 110, 255],
        x if x < 540.0 => [0, 255, 0],
        x if x < 590.0 => [255, 255, 0],
        x if x < 640.0 => [255, 128, 0],
        x if x < 700.0 => [255, 0, 0],
        _ => [255, 0, 255],
    }
}

impl ChannelDisplay {
    /// A starting display for channel `index`: its stored colour, else one
    /// from its wavelength, else a palette colour; full intensity range.
    pub fn default_for(info: &ChannelInfo, index: usize, pixel_type: PixelType) -> Self {
        let color = info
            .color
            .or_else(|| info.emission_nm.map(wavelength_color))
            .unwrap_or(PALETTE[index % PALETTE.len()]);
        Self {
            color,
            min: 0.0,
            max: pixel_type.max_value() as f32,
            gamma: 1.0,
            visible: index < Self::DEFAULT_VISIBLE,
        }
    }

    /// Channels shown when a slide opens; the rest start hidden so a
    /// 60-channel image reads only a few planes per tile.
    pub const DEFAULT_VISIBLE: usize = 6;

    /// Defaults for every channel of a layout. Empty for RGB.
    pub fn defaults(channels: &Channels) -> Vec<Self> {
        match channels {
            Channels::Rgb => Vec::new(),
            Channels::Multi {
                pixel_type,
                channels,
            } => channels
                .iter()
                .enumerate()
                .map(|(i, c)| Self::default_for(c, i, *pixel_type))
                .collect(),
        }
    }

    /// 0..=1 brightness of a raw intensity.
    pub fn level(&self, v: f32) -> f32 {
        let t = ((v - self.min) / (self.max - self.min).max(f32::EPSILON)).clamp(0.0, 1.0);
        t.powf(1.0 / self.gamma.max(1e-3))
    }
}

/// Blend channel planes additively into opaque RGBA8.
///
/// `planes[i]` holds channel `channels[i]`, `pixels` samples each, and
/// `displays` is indexed by channel number. This is the CPU reference; the
/// multiplex phase does the same per pixel on the GPU so channel changes do
/// not re-read tiles.
pub fn composite(
    pixel_type: PixelType,
    channels: &[u32],
    planes: &[Vec<u8>],
    pixels: usize,
    displays: &[ChannelDisplay],
) -> Vec<u8> {
    let mut acc = vec![0f32; pixels * 3];
    for (&ch, plane) in channels.iter().zip(planes) {
        let Some(d) = displays.get(ch as usize).filter(|d| d.visible) else {
            continue;
        };
        let col = d.color.map(|c| f32::from(c) / 255.0);
        for i in 0..pixels.min(plane.len() / pixel_type.bytes()) {
            let l = d.level(pixel_type.sample(plane, i));
            for k in 0..3 {
                acc[i * 3 + k] += l * col[k];
            }
        }
    }
    let mut out = Vec::with_capacity(pixels * 4);
    for px in acc.chunks(3) {
        out.extend(px.iter().map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8));
        out.push(255);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn samples_little_endian() {
        let plane = 1000u16.to_le_bytes().repeat(2);
        assert_eq!(PixelType::U16.sample(&plane, 1), 1000.0);
        let f = 0.5f32.to_le_bytes();
        assert_eq!(PixelType::F32.sample(&f, 0), 0.5);
    }

    #[test]
    fn composite_adds_coloured_channels() {
        let blue = ChannelDisplay {
            color: [0, 0, 255],
            min: 0.0,
            max: 1000.0,
            gamma: 1.0,
            visible: true,
        };
        let red = ChannelDisplay {
            color: [255, 0, 0],
            ..blue
        };
        let p0 = 1000u16.to_le_bytes().to_vec();
        let p1 = 500u16.to_le_bytes().to_vec();
        let out = composite(PixelType::U16, &[0, 1], &[p0, p1], 1, &[blue, red]);
        assert_eq!(out, vec![128, 0, 255, 255]);

        // Hidden channels drop out.
        let hidden = ChannelDisplay {
            visible: false,
            ..red
        };
        let p0 = 1000u16.to_le_bytes().to_vec();
        let p1 = 500u16.to_le_bytes().to_vec();
        let out = composite(PixelType::U16, &[0, 1], &[p0, p1], 1, &[blue, hidden]);
        assert_eq!(out, vec![0, 0, 255, 255]);
    }

    #[test]
    fn colours_come_from_file_then_wavelength_then_palette() {
        let mut c = ChannelInfo {
            name: "DAPI".into(),
            emission_nm: Some(461.0),
            ..Default::default()
        };
        assert_eq!(
            ChannelDisplay::default_for(&c, 3, PixelType::U16).color,
            [0, 110, 255]
        );
        c.color = Some([1, 2, 3]);
        assert_eq!(
            ChannelDisplay::default_for(&c, 3, PixelType::U16).color,
            [1, 2, 3]
        );
        let none = ChannelInfo::default();
        assert_eq!(
            ChannelDisplay::default_for(&none, 1, PixelType::U8).color,
            PALETTE[1]
        );
    }

    #[test]
    fn rgb_is_the_default_layout() {
        let info: crate::SlideInfo = serde_json::from_str(
            r#"{"name":"a","levels":[{"width":1,"height":1,"downsample":1.0}],"tile_size":256,
                "microns_per_pixel":null,"vendor":null,"associated":[]}"#,
        )
        .unwrap();
        assert!(info.channels.is_rgb());
    }
}
