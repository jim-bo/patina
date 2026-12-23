//! Multipanel figures from slide regions.
//!
//! A [`Figure`] is a list of [`Panel`]s, each a region of a slide with the
//! display settings it is shown with, laid out at a journal's page width.
//! Panels are references, not screenshots: the slide, the level-0 region and
//! the display settings are kept, so a figure can be rendered again at any
//! resolution and every panel traced back to its slide.
//!
//! What a figure draws follows the published guidance on image figures
//! (Jambor et al. 2021, PLoS Biol; Schmied et al. 2024, Nat Methods, the
//! QUAREP-LiMi checklists): a scale bar from the slide's pixel size on every
//! panel, inset boxes on the panel an inset comes from, panel letters, a
//! colour key for multichannel panels, and [`check`] for what is missing.
//!
//! - [`layout`] places panels on the page.
//! - [`render`] reads each panel's pixels through a [`PixelReader`], shades
//!   them with the panel's display settings, and lists the overlays
//!   (scale bars, letters, inset boxes, marks) as [`draw::Shape`]s.
//! - [`export`] writes the result as PNG or TIFF (raster, with the print
//!   resolution recorded) or SVG (panels as embedded images, text and lines
//!   as vectors).
//! - [`legend`] writes a draft legend and methods text.

pub mod check;
pub mod color;
pub mod draw;
pub mod edit;
pub mod export;
pub mod layout;
pub mod legend;
pub mod render;
pub mod text;

use patina_core::{ChannelDisplay, DisplayAdjust};
use serde::{Deserialize, Serialize};

pub use check::{Issue, Level, check};
pub use color::Deficiency;
pub use layout::{Layout, layout};
pub use render::{PixelReader, Pixels, Rendered, render};

/// The figure file format version.
pub const SCHEMA: u32 = 1;

/// Page widths journals ask for, in millimetres.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Preset {
    pub id: &'static str,
    pub label: &'static str,
    pub width_mm: f64,
}

/// Nature's column widths (final artwork guide: 89 mm single, 120 or 136 mm
/// one and a half, 183 mm double), and A4 and US Letter text widths.
pub const PRESETS: [Preset; 6] = [
    Preset {
        id: "single",
        label: "Single column (89 mm)",
        width_mm: 89.0,
    },
    Preset {
        id: "one-half",
        label: "1.5 column (120 mm)",
        width_mm: 120.0,
    },
    Preset {
        id: "one-half-wide",
        label: "1.5 column (136 mm)",
        width_mm: 136.0,
    },
    Preset {
        id: "double",
        label: "Double column (183 mm)",
        width_mm: 183.0,
    },
    Preset {
        id: "a4",
        label: "A4 text width (170 mm)",
        width_mm: 170.0,
    },
    Preset {
        id: "letter",
        label: "Letter text width (165 mm)",
        width_mm: 165.0,
    },
];

/// The preset of this id.
pub fn preset(id: &str) -> Option<Preset> {
    PRESETS.iter().copied().find(|p| p.id == id)
}

/// The preset whose width this is, if any.
pub fn preset_of_width(width_mm: f64) -> Option<Preset> {
    PRESETS
        .iter()
        .copied()
        .find(|p| (p.width_mm - width_mm).abs() < 0.05)
}

/// How panel letters are written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Letters {
    /// a, b, c (Nature, Cell).
    #[default]
    Lower,
    /// A, B, C (Science, many pathology journals).
    Upper,
    /// No letters.
    None,
}

impl Letters {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s {
            "lower" => Ok(Letters::Lower),
            "upper" => Ok(Letters::Upper),
            "none" => Ok(Letters::None),
            _ => Err(format!("letters is lower, upper or none, not {s}")),
        }
    }

    /// The letter of the panel at `index`: a..z, then aa, ab.
    pub fn of(self, index: usize) -> String {
        let base = match self {
            Letters::Lower => b'a',
            Letters::Upper => b'A',
            Letters::None => return String::new(),
        };
        let mut s = String::new();
        if index >= 26 {
            s.push((base + (index / 26 - 1) as u8) as char);
        }
        s.push((base + (index % 26) as u8) as char);
        s
    }
}

/// A multipanel figure.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Figure {
    #[serde(default = "schema")]
    pub schema: u32,
    pub name: String,
    /// Page width, millimetres.
    pub width_mm: f64,
    /// Panels per row. Each row is scaled so its panels share one height
    /// and fill the width.
    pub columns: u32,
    /// Space between panels, millimetres.
    pub gutter_mm: f64,
    /// Export resolution, dots per inch.
    pub dpi: f64,
    /// Scale bar labels, colour keys and captions, points.
    pub font_pt: f64,
    /// Panel letters, points.
    pub letter_pt: f64,
    #[serde(default)]
    pub letters: Letters,
    pub panels: Vec<Panel>,
    /// The project the figure was made in, so it is listed there even
    /// before it has a panel from the project's slides.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
}

fn schema() -> u32 {
    SCHEMA
}

impl Figure {
    /// The figure's name as a file name stem: lower-case ASCII letters and
    /// digits, everything else a hyphen, `figure` when nothing is left.
    pub fn file_stem(&self) -> String {
        let s: String = self
            .name
            .trim()
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() {
                    c.to_ascii_lowercase()
                } else {
                    '-'
                }
            })
            .collect();
        let s = s.trim_matches('-').to_owned();
        if s.is_empty() { "figure".into() } else { s }
    }

    /// An empty figure, double column at 300 dpi, two panels a row, text
    /// at 7 pt and letters at 8 pt (Nature's sizes).
    pub fn new(name: &str) -> Self {
        Figure {
            schema: SCHEMA,
            name: name.to_owned(),
            width_mm: 183.0,
            columns: 2,
            gutter_mm: 2.0,
            dpi: 300.0,
            font_pt: 7.0,
            letter_pt: 8.0,
            letters: Letters::Lower,
            panels: Vec::new(),
            project: None,
        }
    }

    /// The panel with this id or letter.
    pub fn find(&self, key: &str) -> Option<usize> {
        self.panels
            .iter()
            .position(|p| p.id == key)
            .or_else(|| (0..self.panels.len()).find(|&i| self.letter(i).eq_ignore_ascii_case(key)))
    }

    /// The letter of panel `index`.
    pub fn letter(&self, index: usize) -> String {
        match self.letters {
            Letters::None => Letters::Lower.of(index),
            l => l.of(index),
        }
    }

    /// A new panel id, not yet used.
    pub fn next_id(&self) -> String {
        let n = self
            .panels
            .iter()
            .filter_map(|p| p.id.strip_prefix('p')?.parse::<u32>().ok())
            .max()
            .unwrap_or(0);
        format!("p{}", n + 1)
    }

    /// The panels shown as insets of panel `index`.
    pub fn insets_of(&self, index: usize) -> Vec<usize> {
        let id = &self.panels[index].id;
        (0..self.panels.len())
            .filter(|&i| self.panels[i].inset_of.as_deref() == Some(id.as_str()))
            .collect()
    }
}

/// The slide a panel comes from.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct SlideRef {
    /// File path, server URL or demo URI: what the app opens.
    pub uri: String,
    /// The slide's name, for legends.
    pub name: String,
    /// The project slide id, when the slide is in a project.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// Level-0 size, pixels.
    #[serde(default)]
    pub width: u64,
    #[serde(default)]
    pub height: u64,
    /// Microns per level-0 pixel, when the scanner recorded it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub microns_per_pixel: Option<f64>,
}

/// How a panel's pixels are shown.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Display {
    /// Brightfield RGB with brightness, contrast and gamma.
    Rgb { adjust: DisplayAdjust },
    /// Intensity channels blended additively, each with its colour and
    /// window, as in the viewer.
    Channels {
        names: Vec<String>,
        channels: Vec<ChannelDisplay>,
    },
}

impl Display {
    pub fn is_rgb(&self) -> bool {
        matches!(self, Display::Rgb { .. })
    }

    /// The visible channels' names and colours, in channel order.
    pub fn visible(&self) -> Vec<(String, [u8; 3])> {
        match self {
            Display::Rgb { .. } => Vec::new(),
            Display::Channels { names, channels } => channels
                .iter()
                .enumerate()
                .filter(|(_, c)| c.visible)
                .map(|(i, c)| {
                    (
                        names
                            .get(i)
                            .cloned()
                            .unwrap_or_else(|| format!("Channel {}", i + 1)),
                        c.color,
                    )
                })
                .collect(),
        }
    }
}

/// Where a scale bar sits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum Corner {
    #[default]
    BottomRight,
    BottomLeft,
    TopRight,
    TopLeft,
}

impl Corner {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s {
            "bottom-right" => Ok(Corner::BottomRight),
            "bottom-left" => Ok(Corner::BottomLeft),
            "top-right" => Ok(Corner::TopRight),
            "top-left" => Ok(Corner::TopLeft),
            _ => Err(format!(
                "position is bottom-right, bottom-left, top-right or top-left, not {s}"
            )),
        }
    }
}

/// A panel's scale bar.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ScaleBar {
    pub show: bool,
    /// Length in µm; `None` picks a round length near a fifth of the panel.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub length_um: Option<f64>,
    #[serde(default)]
    pub position: Corner,
}

impl Default for ScaleBar {
    fn default() -> Self {
        ScaleBar {
            show: true,
            length_um: None,
            position: Corner::BottomRight,
        }
    }
}

/// An arrow, box or text drawn on a panel, in level-0 slide pixels.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Mark {
    /// An arrow whose head is at `to`.
    Arrow {
        from: [f64; 2],
        to: [f64; 2],
        color: [u8; 3],
    },
    /// A rectangle outline: x, y, width, height.
    Box { rect: [f64; 4], color: [u8; 3] },
    /// A short label whose top-left corner is at `at`.
    Text {
        at: [f64; 2],
        text: String,
        color: [u8; 3],
    },
}

/// One panel: a slide region and how it is shown.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Panel {
    /// Stable id (`p1`, `p2`), kept when panels are reordered.
    pub id: String,
    pub slide: SlideRef,
    /// Level-0 region: x, y, width, height.
    pub region: [f64; 4],
    pub display: Display,
    /// What the panel shows: the stain or markers and the tissue, for the
    /// legend (and on the panel with `show_caption`).
    #[serde(default)]
    pub caption: String,
    #[serde(default)]
    pub show_caption: bool,
    /// Write the visible channels' names in their colours on the panel.
    #[serde(default = "yes")]
    pub channel_key: bool,
    #[serde(default)]
    pub scale_bar: ScaleBar,
    /// The panel this one magnifies: a box marks this region on it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inset_of: Option<String>,
    /// Colour of the inset box and of this panel's frame when it is an
    /// inset. `None`: black on brightfield, white on fluorescence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<[u8; 3]>,
    /// Panels in the same group are compared with each other, so their
    /// display settings should match ([`check`] says when they do not).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub marks: Vec<Mark>,
}

fn yes() -> bool {
    true
}

impl Panel {
    /// A panel of `region` on `slide`, shown with `display`.
    pub fn new(id: String, slide: SlideRef, region: [f64; 4], display: Display) -> Self {
        Panel {
            id,
            slide,
            region,
            display,
            caption: String::new(),
            show_caption: false,
            channel_key: true,
            scale_bar: ScaleBar::default(),
            inset_of: None,
            color: None,
            group: None,
            marks: Vec::new(),
        }
    }

    /// Width over height of the region.
    pub fn aspect(&self) -> f64 {
        (self.region[2] / self.region[3].max(1e-9)).clamp(0.05, 20.0)
    }

    /// The inset box and frame colour.
    pub fn frame_color(&self) -> [u8; 3] {
        self.color.unwrap_or(if self.display.is_rgb() {
            [0, 0, 0]
        } else {
            [255, 255, 255]
        })
    }
}

/// A round scale bar length, µm, close to `target_um`: 1, 2 or 5 times a
/// power of ten, never longer than the target.
pub fn nice_length(target_um: f64) -> f64 {
    if target_um.is_nan() || target_um <= 0.0 || !target_um.is_finite() {
        return 0.0;
    }
    let p = 10f64.powf(target_um.log10().floor());
    for m in [5.0, 2.0, 1.0] {
        if m * p <= target_um * (1.0 + 1e-9) {
            return m * p;
        }
    }
    p
}

/// A length for a label: `100 µm`, `1 mm`, `2.5 µm`.
pub fn format_length(um: f64) -> String {
    let (v, unit) = if um >= 1000.0 {
        (um / 1000.0, "mm")
    } else {
        (um, "µm")
    };
    let s = if (v - v.round()).abs() < 1e-9 {
        format!("{}", v.round() as i64)
    } else {
        let s = format!("{v:.2}");
        s.trim_end_matches('0').trim_end_matches('.').to_owned()
    };
    format!("{s} {unit}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_stem_is_safe_in_a_file_name() {
        assert_eq!(
            Figure::new(" Fig 1: CD8/CD3 ").file_stem(),
            "fig-1--cd8-cd3"
        );
        assert_eq!(Figure::new("../").file_stem(), "figure");
        assert_eq!(Figure::new("").file_stem(), "figure");
    }

    #[test]
    fn nice_lengths_are_round_and_not_longer() {
        assert_eq!(nice_length(130.0), 100.0);
        assert_eq!(nice_length(260.0), 200.0);
        assert_eq!(nice_length(999.0), 500.0);
        assert_eq!(nice_length(1000.0), 1000.0);
        assert_eq!(nice_length(7.3), 5.0);
        assert_eq!(nice_length(0.3), 0.2);
        assert_eq!(nice_length(0.0), 0.0);
    }

    #[test]
    fn lengths_format_with_units() {
        assert_eq!(format_length(100.0), "100 µm");
        assert_eq!(format_length(2000.0), "2 mm");
        assert_eq!(format_length(2.5), "2.5 µm");
        assert_eq!(format_length(0.2), "0.2 µm");
    }

    #[test]
    fn letters_run_past_z() {
        assert_eq!(Letters::Lower.of(0), "a");
        assert_eq!(Letters::Upper.of(2), "C");
        assert_eq!(Letters::Lower.of(26), "aa");
        assert_eq!(Letters::None.of(3), "");
    }

    #[test]
    fn panels_are_found_by_id_or_letter() {
        let mut f = Figure::new("F");
        for _ in 0..3 {
            let id = f.next_id();
            f.panels.push(Panel::new(
                id,
                SlideRef::default(),
                [0.0, 0.0, 10.0, 10.0],
                Display::Rgb {
                    adjust: DisplayAdjust::IDENTITY,
                },
            ));
        }
        assert_eq!(f.panels[2].id, "p3");
        assert_eq!(f.find("p2"), Some(1));
        assert_eq!(f.find("c"), Some(2));
        assert_eq!(f.find("C"), Some(2));
        assert_eq!(f.find("z"), None);
    }

    #[test]
    fn figures_round_trip_as_json() {
        let mut f = Figure::new("F");
        let mut p = Panel::new(
            "p1".into(),
            SlideRef {
                uri: "demo://x".into(),
                name: "x".into(),
                microns_per_pixel: Some(0.5),
                ..Default::default()
            },
            [1.0, 2.0, 3.0, 4.0],
            Display::Channels {
                names: vec!["DAPI".into()],
                channels: vec![ChannelDisplay {
                    color: [0, 0, 255],
                    min: 0.0,
                    max: 1.0,
                    gamma: 1.0,
                    visible: true,
                }],
            },
        );
        p.marks.push(Mark::Arrow {
            from: [0.0, 0.0],
            to: [1.0, 1.0],
            color: [255, 255, 0],
        });
        f.panels.push(p);
        let s = serde_json::to_string(&f).unwrap();
        let back: Figure = serde_json::from_str(&s).unwrap();
        assert_eq!(back, f);
    }
}
