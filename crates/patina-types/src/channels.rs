//! Multichannel images: brightfield RGB is one case, fluorescence and
//! multiplexed imaging (CODEX, CyCIF, 40 to 60+ channels at 8, 16 or 32 bits)
//! the other.
//!
//! Phase 1 makes the data model ready: [`SlideInfo`](crate::SlideInfo)
//! describes channels and the pixel type, tiles can carry per-channel planes,
//! and [`TileSource::tile_channels`](crate::TileSource::tile_channels) reads
//! only the channels on screen. The viewer blends channels on the GPU with
//! the same formula as [`composite`], which stays as the CPU reference and
//! is used for the overview and other one-off images.

use serde::{Deserialize, Serialize};

/// How one channel sample is stored. Multi-byte samples are little-endian
/// in tile planes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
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

/// How a channel was stained, as its file records it (DICOM's specimen
/// preparation steps). Nothing here is checked, and files do get it wrong.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct StainRecord {
    /// The component investigated, by its coded name (`Granzyme B`).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub target: String,
    /// The antibody's clone, maker and catalog number.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub clone: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub maker: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub catalog: String,
    /// The staining round.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub cycle: String,
}

/// What is known about one channel.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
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
    /// How it was stained, as the file records it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stain: Option<Box<StainRecord>>,
    /// What a dataset's mapping says about it: the published name, dye,
    /// antibody and sources (see `mapping`). Files never carry it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card: Option<Box<ChannelCard>>,
}

/// The channel layout of a slide.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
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
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ChannelDisplay {
    pub color: [u8; 3],
    /// Intensities at or below this show black.
    pub min: f32,
    /// Intensities at or above this show the full colour.
    pub max: f32,
    pub gamma: f32,
    pub visible: bool,
}

/// QuPath's first six channel colours, used by index when nothing else is
/// known, so a slide without metadata looks the same as in QuPath.
const PALETTE: [[u8; 3]; 6] = [
    [255, 0, 0],
    [0, 255, 0],
    [0, 0, 255],
    [255, 224, 0],
    [0, 224, 224],
    [255, 0, 224],
];

const BLUE: [u8; 3] = [0, 0, 255];

/// The colour for channel `index` from QuPath's palette: six fixed colours,
/// then hues stepping 128° per channel, a little darker every ten channels.
pub fn palette_color(index: usize) -> [u8; 3] {
    if let Some(c) = PALETTE.get(index) {
        return *c;
    }
    let i = index % 360;
    let hue = ((i * 128) % 360) as f64 / 360.0;
    let sv = 1.0 - (i / 10) as f64 / 20.0;
    hsv_to_rgb(hue, sv, sv)
}

/// How far apart two colours are, squared.
fn apart(a: [u8; 3], b: [u8; 3]) -> i32 {
    a.iter()
        .zip(b)
        .map(|(&x, y)| (i32::from(x) - i32::from(y)).pow(2))
        .sum()
}

/// A palette colour that is not near one in `used`. A panel of 30 markers
/// has them all in use; it then gets the one least like the others. The
/// palette is read only as far as its colours are bright enough to see.
fn free_color(used: &[[u8; 3]]) -> [u8; 3] {
    let nearest = |c: [u8; 3]| used.iter().map(|u| apart(*u, c)).min();
    let mut best = (palette_color(0), -1);
    for c in (0..100).map(palette_color) {
        let d = nearest(c).unwrap_or(i32::MAX);
        if d >= NEAR {
            return c;
        }
        if d > best.1 {
            best = (c, d);
        }
    }
    best.0
}

const NEAR: i32 = 60 * 60;

/// Two colours that read as the same on screen.
fn near(a: [u8; 3], b: [u8; 3]) -> bool {
    apart(a, b) < NEAR
}

/// Channels that hold a mask, label or segmentation output rather than a
/// stain: `TumorMask`, `CD8_Cells`, `Nucleus`, `ProcessedRegion` and the
/// like, as inForm, HALO and MCMICRO write them. The channel panel lists
/// them apart from the markers.
pub fn is_mask_channel(name: &str) -> bool {
    let n = name.trim().to_lowercase().replace(['-', ' '], "_");
    const EXACT: [&str; 6] = [
        "nucleus",
        "membrane",
        "cytoplasm",
        "cell",
        "cells",
        "segmentation",
    ];
    const SUFFIX: [&str; 6] = ["mask", "_cells", "region", "margin", "_label", "_labels"];
    EXACT.contains(&n.as_str())
        || SUFFIX.iter().any(|s| n.ends_with(s))
        || n.contains("mask")
        || n.contains("segmentation")
}

fn hsv_to_rgb(h: f64, s: f64, v: f64) -> [u8; 3] {
    let h6 = (h * 6.0).rem_euclid(6.0);
    let f = h6 - h6.floor();
    let (p, q, t) = (v * (1.0 - s), v * (1.0 - s * f), v * (1.0 - s * (1.0 - f)));
    let (r, g, b) = match h6 as u32 {
        0 => (v, t, p),
        1 => (q, v, p),
        2 => (p, v, t),
        3 => (p, q, v),
        4 => (t, p, v),
        _ => (v, p, q),
    };
    [r, g, b].map(|c| (c * 255.0).round() as u8)
}

/// A display colour for an emission wavelength. The band edges at 500 and
/// 560 nm are OMERO's; OMERO then shows everything from 560 nm as red,
/// which turns most of a multiplex panel red, so Patina splits that into
/// yellow, red, magenta and cyan.
pub fn wavelength_color(nm: f64) -> [u8; 3] {
    match nm {
        x if x < 500.0 => BLUE,
        x if x < 560.0 => [0, 255, 0],
        x if x < 600.0 => [255, 224, 0],
        x if x < 660.0 => [255, 0, 0],
        x if x < 700.0 => [255, 0, 224],
        _ => [0, 224, 224],
    }
}

/// Nuclear stains, after QuPath's list for finding the nucleus channel.
const NUCLEAR: [&str; 4] = ["dapi", "hoechst", "nucle", "haematoxylin"];

/// Fluorophores in channel names and their emission peaks in nanometres,
/// so `CD8 (Opal 570)` or `AF647` get the colour of their wavelength.
const FLUOROPHORES: [(&str, f64); 22] = [
    ("fitc", 520.0),
    ("gfp", 510.0),
    ("af488", 520.0),
    ("alexa 488", 520.0),
    ("alexa488", 520.0),
    ("opal 480", 500.0),
    ("opal 520", 535.0),
    ("opal 540", 555.0),
    ("tritc", 575.0),
    ("cy3", 570.0),
    ("af555", 565.0),
    ("af568", 600.0),
    ("opal 570", 590.0),
    ("opal 620", 640.0),
    ("texas red", 615.0),
    ("af594", 617.0),
    ("cy5", 670.0),
    ("af647", 668.0),
    ("opal 650", 670.0),
    ("opal 690", 695.0),
    ("cy7", 780.0),
    ("opal 780", 780.0),
];

/// A colour implied by a channel's name: blue for nuclear stains, else the
/// wavelength colour of a fluorophore named in it.
pub fn name_color(name: &str) -> Option<[u8; 3]> {
    let n = name.to_lowercase().replace(['_', '-'], " ");
    let compact = n.replace(' ', "");
    let nuclear = NUCLEAR.iter().any(|k| n.contains(k)) || n.contains("hematoxylin");
    if nuclear || is_nuclear_stain(name) {
        return Some(BLUE);
    }
    FLUOROPHORES
        .iter()
        .find(|(k, _)| n.contains(k) || compact.contains(&k.replace(' ', "")))
        .map(|(_, nm)| wavelength_color(*nm))
}

/// A channel with no marker in it, by its name: blank, empty, background or
/// a control (`Control-488nm`), or
/// tissue autofluorescence (`AF1`, but not the dye `AF488`).
pub fn is_control(name: &str) -> bool {
    name.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .any(|w| {
            matches!(
                w,
                "blank"
                    | "empty"
                    | "control"
                    | "background"
                    | "bg"
                    | "autofluorescence"
                    | "autofluor"
                    | "af"
            ) || w
                .strip_prefix("af")
                .is_some_and(|n| n.len() == 1 && n.as_bytes()[0].is_ascii_digit())
        })
}

/// Whether a channel's name says that it is a nuclear stain and nothing else:
/// `DNA (2)`, `DAPI_3` or `Hoechst 33342`, but not `DNA-PK` or `Nucleolin`.
fn is_nuclear_stain(name: &str) -> bool {
    let name = name.to_lowercase();
    let words = name
        .split(|c: char| !c.is_alphanumeric())
        .map(|w| w.trim_matches(|c: char| c.is_ascii_digit()));
    let mut stain = false;
    for w in words {
        match w {
            "dapi" | "hoechst" | "dna" | "draq" | "sytox" | "nuclei" | "nuclear" | "nucleus" => {
                stain = true;
            }
            // Numbers, cycles, and iridium, which stains DNA in mass
            // cytometry.
            "" | "cycle" | "cyc" | "round" | "c" | "r" | "ch" | "channel" | "reg" | "stain"
            | "ir" => {}
            _ => return false,
        }
    }
    stain
}

/// The nuclear stains after the earliest cycle's.
fn repeated_stains(names: &[&str]) -> Vec<usize> {
    let cycle = |i: usize| crate::markers::parse_name(names[i]).cycle.unwrap_or(0);
    let mut all: Vec<usize> = (0..names.len())
        .filter(|&i| is_nuclear_stain(names[i]) && !is_control(names[i]))
        .collect();
    all.sort_by_key(|&i| (cycle(i), i));
    all.into_iter().skip(1).collect()
}

/// The channels `displays` leaves switched off, by name. Empty for RGB.
/// Writing on a fluorescence slide can be in one channel only, so whoever
/// looks for it is told which ones the picture does not show.
pub fn hidden_channels(channels: &Channels, displays: &[ChannelDisplay]) -> Vec<String> {
    let Channels::Multi { channels, .. } = channels else {
        return Vec::new();
    };
    channels
        .iter()
        .zip(displays)
        .enumerate()
        .filter(|(_, (_, d))| !d.visible)
        .map(|(i, (c, _))| c.label(i))
        .collect()
}

/// [`hidden_channels`] in one short line, or `None` when all are shown.
pub fn hidden_note(hidden: &[String]) -> Option<String> {
    /// Names listed before the rest are counted.
    const NAMED: usize = 4;
    let n = hidden.len();
    if n == 0 {
        return None;
    }
    let mut names = hidden[..n.min(NAMED)].join(", ");
    if n > NAMED {
        names += &format!(" and {} more", n - NAMED);
    }
    Some(format!(
        "{n} channel{} not shown: {names}",
        if n == 1 { "" } else { "s" }
    ))
}

impl ChannelInfo {
    /// The name to show: the stored name, or `Channel N` (from 1), as in
    /// QuPath.
    pub fn label(&self, index: usize) -> String {
        if self.name.trim().is_empty() {
            format!("Channel {}", index + 1)
        } else {
            self.name.clone()
        }
    }
}

impl ChannelDisplay {
    /// A starting display for channel `index` of `count`. The colour is, in
    /// order: the one stored in the file (vendor colours are deliberate), a
    /// nuclear stain or fluorophore in the name, the emission wavelength,
    /// white for a single-channel image, then QuPath's palette by index.
    pub fn default_for(
        info: &ChannelInfo,
        index: usize,
        count: usize,
        pixel_type: PixelType,
    ) -> Self {
        let color = info
            .color
            .or_else(|| name_color(&info.name))
            .or_else(|| info.emission_nm.map(wavelength_color))
            .unwrap_or_else(|| {
                if count == 1 {
                    [255, 255, 255]
                } else {
                    palette_color(index)
                }
            });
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
    ///
    /// No two channels get the same colour unless the file stores it: a
    /// colour taken from the name, the wavelength or the palette that an
    /// earlier channel already has moves to the next palette colour that is
    /// not near one in use (so Hoechst and a 450 nm marker are not both blue),
    /// or, in a panel too large for that, to the one least like the others.
    pub fn defaults(channels: &Channels) -> Vec<Self> {
        let Channels::Multi {
            pixel_type,
            channels,
        } = channels
        else {
            return Vec::new();
        };
        let mut out: Vec<Self> = channels
            .iter()
            .enumerate()
            .map(|(i, c)| Self::default_for(c, i, channels.len(), *pixel_type))
            .collect();
        // Stored colours are deliberate and keep their place.
        let mut used: Vec<[u8; 3]> = channels
            .iter()
            .zip(&out)
            .filter(|(c, _)| c.color.is_some())
            .map(|(_, d)| d.color)
            .collect();
        for (c, d) in channels.iter().zip(out.iter_mut()) {
            if c.color.is_some() {
                continue;
            }
            if used.iter().any(|u| near(*u, d.color)) {
                d.color = free_color(&used);
            }
            used.push(d.color);
        }
        // Blank and autofluorescence channels are controls: all background,
        // which washes the picture out. They start hidden when there are
        // others to show.
        // So does the nuclear stain of every cycle but the first: it is the
        // same nuclei again.
        let names: Vec<&str> = channels.iter().map(|c| c.name.as_str()).collect();
        if names.iter().any(|n| !is_control(n)) {
            let again = repeated_stains(&names);
            let mut shown = 0;
            for (i, (n, d)) in names.iter().zip(out.iter_mut()).enumerate() {
                d.visible = !is_control(n) && !again.contains(&i) && shown < Self::DEFAULT_VISIBLE;
                shown += usize::from(d.visible);
            }
        }
        out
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
/// viewer does the same per pixel on the GPU (patina-app's `render.rs`) so
/// channel changes do not re-read tiles.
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

/// Where a fact comes from.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Evidence {
    pub text: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub url: String,
}

/// What is known about one channel beyond its name.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct ChannelCard {
    /// The channel's name in the file.
    pub published: String,
    /// The clean name.
    pub label: String,
    /// The marker's id in the shared list.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub marker: String,
    /// The marker's full name.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub genes: Vec<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub role: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub number: Option<u32>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub dye: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub excitation_nm: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub emission_nm: Option<f64>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub target: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub clone: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub antibody: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub purpose: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub shows: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub note: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub evidence: Vec<Evidence>,
}

impl ChannelCard {
    /// The card as short lines of text, for a hover card: what the channel
    /// shows, then how it was stained, its published name and the sources.
    pub fn lines(&self) -> Vec<String> {
        let mut out = Vec::new();
        if !self.shows.is_empty() {
            out.push(format!("Shows: {}", self.shows));
        }
        if !self.name.is_empty() {
            out.push(if self.genes.is_empty() {
                self.name.clone()
            } else {
                format!("{} ({})", self.name, self.genes.join(", "))
            });
        }
        if !self.target.is_empty() {
            out.push(format!("Exact target: {}", self.target));
        }
        if !self.purpose.is_empty() {
            out.push(format!("Purpose on the panel: {}", self.purpose));
        }
        let mut stain = Vec::new();
        if !self.dye.is_empty() {
            stain.push(format!("Dye {}", self.dye));
        }
        if let Some(nm) = self.excitation_nm {
            stain.push(format!("excitation {nm:.0} nm"));
        }
        if let Some(nm) = self.emission_nm {
            stain.push(format!("emission {nm:.0} nm"));
        }
        if !stain.is_empty() {
            let line = stain.join(", ");
            out.push(line[..1].to_uppercase() + &line[1..]);
        }
        if !self.clone.is_empty() {
            out.push(match self.antibody.as_str() {
                "" => format!("Antibody clone {}", self.clone),
                a => format!("Antibody clone {} ({a})", self.clone),
            });
        }
        if !self.note.is_empty() {
            out.push(format!("Note: {}", self.note));
        }
        out.push(format!("Published as {}", self.published));
        for e in &self.evidence {
            out.push(format!("Source: {}", e.text));
        }
        out
    }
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
    fn control_channels_start_hidden() {
        let layout = |names: &[&str]| Channels::Multi {
            pixel_type: PixelType::U16,
            channels: names
                .iter()
                .map(|n| ChannelInfo {
                    name: (*n).to_owned(),
                    ..Default::default()
                })
                .collect(),
        };
        let shown = |names: &[&str]| -> Vec<usize> {
            ChannelDisplay::defaults(&layout(names))
                .iter()
                .enumerate()
                .filter_map(|(i, c)| c.visible.then_some(i))
                .collect()
        };
        // Issue 987: a slide of cyclic immunofluorescence.
        assert_eq!(
            shown(&["DNA", "Control-488nm", "Control-647nm", "CD3"]),
            [0, 3]
        );
        // The channels of an ORION slide.
        let orion = [
            "01_Hoechst",
            "AF1",
            "04_CD31_Argo515",
            "05_CD45_Argo555L",
            "06_CD68_Argo535",
            "07_Blank_Argo550",
            "08_CD4_Argo572",
            "09_FOXP3_Argo602",
            "10_CD8a_Argo624",
        ];
        assert_eq!(shown(&orion), [0, 2, 3, 4, 6, 7]);
        // Issue 1030: one nuclear stain is enough, and it is the earliest.
        let cycles = [
            "DNA",
            "Control-488nm",
            "Control-555nm",
            "Control-647nm",
            "DNA (2)",
            "CD3",
            "Background",
            "DNA (3)",
            "CD8a",
        ];
        assert_eq!(shown(&cycles), [0, 5, 8]);
        assert_eq!(shown(&["DAPI_2", "CD3", "DAPI_1", "CD8"]), [1, 2, 3]);
        assert_eq!(shown(&["191Ir_DNA1", "193Ir_DNA2", "CD3"]), [0, 2]);
        // It is blue, whatever it is called.
        for name in ["DNA", "DNA (1)", "DAPI_2", "DRAQ5"] {
            assert_eq!(name_color(name), Some(BLUE), "{name}");
        }
        assert_eq!(name_color("DNA-PKcs"), None);
        // Proteins of the nucleus are markers.
        assert_eq!(shown(&["DAPI", "Nucleolin", "DNA-PKcs"]), [0, 1, 2]);
        // AF488 is a dye, not autofluorescence.
        assert_eq!(shown(&["DAPI", "CD3 AF488"]), [0, 1]);
        // An image with nothing else still shows something.
        assert_eq!(shown(&["Blank", "AF1"]), [0, 1]);
    }

    #[test]
    fn hidden_channels_are_named() {
        let c = |names: &[&str]| Channels::Multi {
            pixel_type: PixelType::U16,
            channels: names
                .iter()
                .map(|n| ChannelInfo {
                    name: (*n).to_owned(),
                    ..Default::default()
                })
                .collect(),
        };
        let note = |names: &[&str]| {
            let c = c(names);
            hidden_note(&hidden_channels(&c, &ChannelDisplay::defaults(&c)))
        };
        assert_eq!(note(&["DAPI", "CD8"]), None);
        assert_eq!(
            note(&["DAPI", "AF1", "CD8"]).as_deref(),
            Some("1 channel not shown: AF1")
        );
        // Past the first six, and nameless ones by number.
        assert_eq!(
            note(&["a", "b", "AF1", "c", "d", "e", "f", "g", "", "h", "i"]).as_deref(),
            Some("5 channels not shown: AF1, g, Channel 9, h and 1 more")
        );
        assert!(hidden_channels(&Channels::Rgb, &[]).is_empty());
    }

    #[test]
    fn colours_come_from_file_then_name_then_wavelength_then_palette() {
        let d = |c: &ChannelInfo, i, n| ChannelDisplay::default_for(c, i, n, PixelType::U16).color;
        let mut c = ChannelInfo {
            name: "CD8".into(),
            emission_nm: Some(520.0),
            ..Default::default()
        };
        assert_eq!(d(&c, 3, 4), [0, 255, 0]);
        // A fluorophore in the name wins over a missing or odd wavelength.
        c.name = "CD8 (Opal 650)".into();
        assert_eq!(d(&c, 3, 4), [255, 0, 224]);
        c.name = "DAPI".into();
        assert_eq!(d(&c, 3, 4), [0, 0, 255]);
        c.color = Some([1, 2, 3]);
        assert_eq!(d(&c, 3, 4), [1, 2, 3]);
        // Nothing known: QuPath's palette, or white for a single channel.
        let none = ChannelInfo::default();
        assert_eq!(d(&none, 0, 4), [255, 0, 0]);
        assert_eq!(d(&none, 4, 5), [0, 224, 224]);
        assert_eq!(d(&none, 0, 1), [255, 255, 255]);
        assert_eq!(none.label(2), "Channel 3");
    }

    #[test]
    fn names_and_palette() {
        assert_eq!(name_color("Hoechst 33342"), Some([0, 0, 255]));
        assert_eq!(name_color("Nuclei"), Some([0, 0, 255]));
        assert_eq!(name_color("AF-488"), Some([0, 255, 0]));
        assert_eq!(name_color("Cy5"), Some([255, 0, 224]));
        assert_eq!(name_color("PanCK"), None);
        // From the seventh channel, hues step by 128°: 6 × 128 = 768, so 48°.
        assert_eq!(palette_color(6), [255, 204, 0]);
        assert_eq!(palette_color(7), [0, 255, 238]);
        let many: std::collections::HashSet<_> = (0..12).map(palette_color).collect();
        assert_eq!(many.len(), 12);
    }

    #[test]
    fn default_colours_do_not_repeat() {
        let ch = |name: &str, nm: Option<f64>| ChannelInfo {
            name: name.into(),
            emission_nm: nm,
            ..Default::default()
        };
        let layout = Channels::Multi {
            pixel_type: PixelType::U16,
            channels: vec![
                ch("Hoechst", None),
                ch("CD8a", Some(450.0)),
                ch("CD8 (Opal 480)", None),
                ch("PD-L1 (Opal 520)", None),
                ch("Nucleus", None),
                ch("Channel 6", None),
            ],
        };
        let d = ChannelDisplay::defaults(&layout);
        // The first channel to claim a colour keeps it.
        assert_eq!(d[0].color, [0, 0, 255]);
        for i in 0..d.len() {
            for j in 0..i {
                assert!(
                    !near(d[i].color, d[j].color),
                    "{i} and {j}: {:?}",
                    d[i].color
                );
            }
        }
        // Stored colours are kept even when they repeat.
        let mut a = ch("A", None);
        a.color = Some([0, 255, 0]);
        let layout = Channels::Multi {
            pixel_type: PixelType::U8,
            channels: vec![a.clone(), a],
        };
        let d = ChannelDisplay::defaults(&layout);
        assert_eq!(d[0].color, d[1].color);
    }

    /// Issue 986: the 28th was nearly black and the ones after it all red.
    #[test]
    fn a_large_panel_has_colours_to_see_and_tell_apart() {
        let layout = Channels::Multi {
            pixel_type: PixelType::U16,
            channels: vec![ChannelInfo::default(); 60],
        };
        let colors: Vec<_> = (ChannelDisplay::defaults(&layout).iter())
            .map(|d| d.color)
            .collect();
        for (i, c) in colors.iter().enumerate() {
            assert!(*c.iter().max().unwrap() >= 128, "{i} is dark: {c:?}");
            assert!(!colors[..i].contains(c), "{i} repeats {c:?}");
        }
    }

    #[test]
    fn mask_channels_are_recognised() {
        for m in [
            "TumorMask",
            "CD8_Cells",
            "NOT PHENOTYPED_Cells",
            "Nucleus",
            "Membrane",
            "ProcessedRegion",
            "InvasiveMargin",
            "nuclei_segmentation",
        ] {
            assert!(is_mask_channel(m), "{m}");
        }
        for s in [
            "DAPI",
            "CD8 (Opal 480)",
            "Nuclei",
            "Hoechst",
            "PanCK",
            "Autofluorescence",
        ] {
            assert!(!is_mask_channel(s), "{s}");
        }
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
