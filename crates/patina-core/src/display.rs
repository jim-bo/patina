//! Brightness, contrast and gamma.
//!
//! The viewer applies these on the GPU, per pixel, so changing them never
//! re-reads a tile. [`DisplayAdjust::apply`] is the reference formula; the
//! WGSL shader in `patina-app` mirrors it and a test there checks they match.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct DisplayAdjust {
    /// Added after contrast, in display units: -1 to 1, 0 = unchanged.
    pub brightness: f32,
    /// Slope around mid-grey: 0 to 4, 1 = unchanged.
    pub contrast: f32,
    /// Output = input^(1/gamma): 0.1 to 5, 1 = unchanged. Above 1 lifts
    /// shadows.
    pub gamma: f32,
}

impl Default for DisplayAdjust {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl DisplayAdjust {
    pub const IDENTITY: Self = Self {
        brightness: 0.0,
        contrast: 1.0,
        gamma: 1.0,
    };

    pub const BRIGHTNESS_RANGE: std::ops::RangeInclusive<f32> = -1.0..=1.0;
    pub const CONTRAST_RANGE: std::ops::RangeInclusive<f32> = 0.0..=4.0;
    pub const GAMMA_RANGE: std::ops::RangeInclusive<f32> = 0.1..=5.0;

    pub fn is_identity(&self) -> bool {
        *self == Self::IDENTITY
    }

    /// Clamp every field into its range.
    pub fn clamped(self) -> Self {
        let c = |v: f32, r: std::ops::RangeInclusive<f32>| v.clamp(*r.start(), *r.end());
        Self {
            brightness: c(self.brightness, Self::BRIGHTNESS_RANGE),
            contrast: c(self.contrast, Self::CONTRAST_RANGE),
            gamma: c(self.gamma, Self::GAMMA_RANGE),
        }
    }

    /// Adjust one channel value in 0..=1 (display, not linear, units).
    pub fn apply(&self, v: f32) -> f32 {
        let v = ((v - 0.5) * self.contrast + 0.5 + self.brightness).clamp(0.0, 1.0);
        v.powf(1.0 / self.gamma.max(1e-3))
    }

    /// A 256-entry lookup table for 8-bit channels.
    pub fn lut(&self) -> [u8; 256] {
        let mut t = [0u8; 256];
        for (i, out) in t.iter_mut().enumerate() {
            *out = (self.apply(i as f32 / 255.0) * 255.0).round() as u8;
        }
        t
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_changes_nothing() {
        let lut = DisplayAdjust::IDENTITY.lut();
        assert!(lut.iter().enumerate().all(|(i, v)| usize::from(*v) == i));
    }

    #[test]
    fn each_control_moves_the_right_way() {
        let mid = 0.4;
        let base = DisplayAdjust::IDENTITY.apply(mid);
        let brighter = DisplayAdjust {
            brightness: 0.2,
            ..Default::default()
        };
        assert!(brighter.apply(mid) > base);
        let contrasty = DisplayAdjust {
            contrast: 2.0,
            ..Default::default()
        };
        assert!(contrasty.apply(0.4) < 0.4 && contrasty.apply(0.6) > 0.6);
        let lifted = DisplayAdjust {
            gamma: 2.0,
            ..Default::default()
        };
        assert!(lifted.apply(0.25) > 0.45);
        // Black and white stay put under gamma.
        assert_eq!(lifted.apply(0.0), 0.0);
        assert_eq!(lifted.apply(1.0), 1.0);
    }
}
