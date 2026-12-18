//! Colour helpers: colour-vision deficiency simulation, hue families for
//! the red/green check, and luminance for picking contrasting overlays.

use serde::{Deserialize, Serialize};

/// A colour-vision deficiency to preview a figure with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Deficiency {
    /// Red-blind (about 1% of men).
    Protanopia,
    /// Green-blind (about 1% of men; with deuteranomaly about 6%).
    Deuteranopia,
    /// Blue-blind (rare).
    Tritanopia,
    /// No colour at all: checks the figure still reads in greyscale.
    Greyscale,
}

impl Deficiency {
    pub const ALL: [Deficiency; 4] = [
        Deficiency::Deuteranopia,
        Deficiency::Protanopia,
        Deficiency::Tritanopia,
        Deficiency::Greyscale,
    ];

    pub fn parse(s: &str) -> Result<Self, String> {
        match s {
            "protanopia" => Ok(Deficiency::Protanopia),
            "deuteranopia" => Ok(Deficiency::Deuteranopia),
            "tritanopia" => Ok(Deficiency::Tritanopia),
            "greyscale" | "grayscale" => Ok(Deficiency::Greyscale),
            _ => Err(format!(
                "simulate is deuteranopia, protanopia, tritanopia or greyscale, not {s}"
            )),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Deficiency::Protanopia => "protanopia",
            Deficiency::Deuteranopia => "deuteranopia",
            Deficiency::Tritanopia => "tritanopia",
            Deficiency::Greyscale => "greyscale",
        }
    }

    /// Machado, Oliveira and Fernandes (2009), severity 1, on linear RGB.
    fn matrix(self) -> [[f32; 3]; 3] {
        match self {
            Deficiency::Protanopia => [
                [0.152286, 1.052583, -0.204868],
                [0.114503, 0.786281, 0.099216],
                [-0.003882, -0.048116, 1.051998],
            ],
            Deficiency::Deuteranopia => [
                [0.367322, 0.860646, -0.227968],
                [0.280085, 0.672501, 0.047413],
                [-0.011820, 0.042940, 0.968881],
            ],
            Deficiency::Tritanopia => [
                [1.255528, -0.076749, -0.178779],
                [-0.078411, 0.930809, 0.147602],
                [0.004733, 0.691367, 0.303900],
            ],
            Deficiency::Greyscale => [
                [0.2126, 0.7152, 0.0722],
                [0.2126, 0.7152, 0.0722],
                [0.2126, 0.7152, 0.0722],
            ],
        }
    }
}

fn to_linear(v: u8) -> f32 {
    let c = f32::from(v) / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn to_srgb(c: f32) -> u8 {
    let c = c.clamp(0.0, 1.0);
    let v = if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    };
    (v * 255.0).round() as u8
}

/// Simulate `d` on RGBA8 pixels in place (alpha untouched).
pub fn simulate(rgba: &mut [u8], d: Deficiency) {
    let m = d.matrix();
    let mut lut = [0f32; 256];
    for (i, v) in lut.iter_mut().enumerate() {
        *v = to_linear(i as u8);
    }
    for px in rgba.as_chunks_mut::<4>().0 {
        let l = [
            lut[px[0] as usize],
            lut[px[1] as usize],
            lut[px[2] as usize],
        ];
        for k in 0..3 {
            px[k] = to_srgb(m[k][0] * l[0] + m[k][1] * l[1] + m[k][2] * l[2]);
        }
    }
}

/// Relative luminance, 0 to 1.
pub fn luminance(c: [u8; 3]) -> f32 {
    0.2126 * to_linear(c[0]) + 0.7152 * to_linear(c[1]) + 0.0722 * to_linear(c[2])
}

/// Hue in degrees and saturation (0 to 1) of an RGB colour.
pub fn hue_sat(c: [u8; 3]) -> (f32, f32) {
    let [r, g, b] = c.map(|v| f32::from(v) / 255.0);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    if d <= f32::EPSILON {
        return (0.0, 0.0);
    }
    let h = if max == r {
        60.0 * ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    (h, d / max)
}

/// Broad hue families, for the colour-blindness checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Family {
    Red,
    Green,
    Blue,
    Other,
}

pub fn family(c: [u8; 3]) -> Family {
    let (h, s) = hue_sat(c);
    if s < 0.35 {
        return Family::Other;
    }
    if !(20.0..340.0).contains(&h) {
        Family::Red
    } else if (75.0..165.0).contains(&h) {
        Family::Green
    } else if (200.0..265.0).contains(&h) {
        Family::Blue
    } else {
        Family::Other
    }
}

/// A colour name for legends: `red`, `cyan`, `white`.
pub fn name(c: [u8; 3]) -> &'static str {
    let (h, s) = hue_sat(c);
    let l = c.iter().copied().max().unwrap_or(0);
    if s < 0.2 {
        return if l > 200 {
            "white"
        } else if l < 50 {
            "black"
        } else {
            "grey"
        };
    }
    match h {
        h if !(15.0..345.0).contains(&h) => "red",
        h if h < 45.0 => "orange",
        h if h < 70.0 => "yellow",
        h if h < 160.0 => "green",
        h if h < 200.0 => "cyan",
        h if h < 255.0 => "blue",
        h if h < 290.0 => "purple",
        _ => "magenta",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deuteranopia_makes_red_and_green_alike() {
        let mut px = vec![255, 0, 0, 255, 0, 255, 0, 255];
        let before = (px[0] as i32 - px[4] as i32).abs() + (px[1] as i32 - px[5] as i32).abs();
        simulate(&mut px, Deficiency::Deuteranopia);
        // Both come out as yellowish browns: red and green channels close.
        assert!(px[0] > 100 && px[4] > 100);
        let after = (px[2] as i32 - px[6] as i32).abs();
        assert!(after < 60, "{px:?}");
        assert!(before > 400);
        assert_eq!(px[3], 255);
    }

    #[test]
    fn greyscale_keeps_white_and_black() {
        let mut px = vec![255, 255, 255, 255, 0, 0, 0, 255];
        simulate(&mut px, Deficiency::Greyscale);
        assert_eq!(px, vec![255, 255, 255, 255, 0, 0, 0, 255]);
    }

    #[test]
    fn families_and_names() {
        assert_eq!(family([255, 0, 0]), Family::Red);
        assert_eq!(family([0, 255, 0]), Family::Green);
        assert_eq!(family([0, 0, 255]), Family::Blue);
        assert_eq!(family([255, 0, 255]), Family::Other);
        assert_eq!(family([0, 224, 224]), Family::Other);
        assert_eq!(name([0, 255, 255]), "cyan");
        assert_eq!(name([255, 0, 255]), "magenta");
        assert_eq!(name([255, 255, 255]), "white");
        assert_eq!(name([255, 224, 0]), "yellow");
        assert!(luminance([255, 255, 255]) > 0.99);
    }
}
