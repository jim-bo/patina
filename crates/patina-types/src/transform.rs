//! Transforms between slides: how a point on one slide maps onto another.
//!
//! A registration maps level-0 pixels of a **moving** slide onto level-0
//! pixels of a **fixed** (reference) slide. Synced panes use it to follow
//! each other, registered layers use it to draw one slide's tiles over
//! another, and annotations can be carried across with it.
//!
//! Three kinds are supported:
//!
//! * [`Transform::Affine`]: rotation, scale, shear and translation (a 2x3
//!   matrix). Rigid and similarity transforms are affines too.
//! * [`Transform::Warp`]: an affine followed by a smooth non-rigid
//!   displacement field sampled on a coarse grid in fixed space.
//! * [`Transform::Chain`]: transforms applied in order, for example a
//!   registration followed by a hand nudge.

use serde::{Deserialize, Serialize};

use crate::Vec2;

/// A 2x3 affine matrix `[a, b, c, d, e, f]`: `x' = a x + b y + c`,
/// `y' = d x + e y + f`.
pub type Affine = [f64; 6];

/// The identity affine.
pub const IDENTITY: Affine = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0];

/// Apply an affine to a point.
#[inline]
pub fn apply(m: &Affine, p: Vec2) -> Vec2 {
    Vec2::new(
        m[0] * p.x + m[1] * p.y + m[2],
        m[3] * p.x + m[4] * p.y + m[5],
    )
}

/// The inverse of an affine, or `None` when it is singular.
pub fn invert(m: &Affine) -> Option<Affine> {
    let det = m[0] * m[4] - m[1] * m[3];
    if !det.is_finite() || det.abs() < 1e-12 {
        return None;
    }
    let (a, b, d, e) = (m[4] / det, -m[1] / det, -m[3] / det, m[0] / det);
    Some([a, b, -(a * m[2] + b * m[5]), d, e, -(d * m[2] + e * m[5])])
}

/// `second ∘ first`: apply `first`, then `second`.
pub fn compose(second: &Affine, first: &Affine) -> Affine {
    let (s, f) = (second, first);
    [
        s[0] * f[0] + s[1] * f[3],
        s[0] * f[1] + s[1] * f[4],
        s[0] * f[2] + s[1] * f[5] + s[2],
        s[3] * f[0] + s[4] * f[3],
        s[3] * f[1] + s[4] * f[4],
        s[3] * f[2] + s[4] * f[5] + s[5],
    ]
}

/// A similarity transform (rotation by `angle_rad` and uniform `scale`
/// about the origin, then a translation).
pub fn similarity(scale: f64, angle_rad: f64, tx: f64, ty: f64) -> Affine {
    let (s, c) = angle_rad.sin_cos();
    [scale * c, -scale * s, tx, scale * s, scale * c, ty]
}

/// Uniform scale and rotation (radians) of an affine's linear part, from
/// its polar decomposition (good for display, exact for similarities).
pub fn scale_and_angle(m: &Affine) -> (f64, f64) {
    let det = (m[0] * m[4] - m[1] * m[3]).abs();
    let angle = (m[3] - m[1]).atan2(m[0] + m[4]);
    (det.sqrt(), angle)
}

/// A smooth displacement field on a regular grid in **fixed** space.
///
/// At fixed point `q` the field gives `u(q)`, interpolated bilinearly
/// between grid nodes and held constant outside the grid, such that `q`
/// corresponds to the affine-mapped moving point `q + u(q)`. This is the
/// "backward" field that image warping and optical flow produce.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DisplacementField {
    /// Grid columns and rows (nodes, not cells).
    pub cols: usize,
    pub rows: usize,
    /// Fixed-space position of node (0, 0), in level-0 pixels.
    pub origin: [f64; 2],
    /// Distance between nodes, in fixed level-0 pixels.
    pub spacing: [f64; 2],
    /// Displacements in fixed level-0 pixels, row-major.
    pub dx: Vec<f32>,
    pub dy: Vec<f32>,
}

impl DisplacementField {
    /// A zero field.
    pub fn zeros(cols: usize, rows: usize, origin: [f64; 2], spacing: [f64; 2]) -> Self {
        Self {
            cols,
            rows,
            origin,
            spacing,
            dx: vec![0.0; cols * rows],
            dy: vec![0.0; cols * rows],
        }
    }

    /// The displacement at fixed point `q`.
    pub fn at(&self, q: Vec2) -> Vec2 {
        if self.cols == 0 || self.rows == 0 || self.dx.len() < self.cols * self.rows {
            return Vec2::new(0.0, 0.0);
        }
        let gx = ((q.x - self.origin[0]) / self.spacing[0]).clamp(0.0, (self.cols - 1) as f64);
        let gy = ((q.y - self.origin[1]) / self.spacing[1]).clamp(0.0, (self.rows - 1) as f64);
        let (x0, y0) = (gx.floor() as usize, gy.floor() as usize);
        let (x1, y1) = ((x0 + 1).min(self.cols - 1), (y0 + 1).min(self.rows - 1));
        let (tx, ty) = (gx - x0 as f64, gy - y0 as f64);
        let s = |v: &[f32]| {
            let g = |x: usize, y: usize| f64::from(v[y * self.cols + x]);
            let top = g(x0, y0) * (1.0 - tx) + g(x1, y0) * tx;
            let bot = g(x0, y1) * (1.0 - tx) + g(x1, y1) * tx;
            top * (1.0 - ty) + bot * ty
        };
        Vec2::new(s(&self.dx), s(&self.dy))
    }
}

/// A matched point on two slides, in level-0 pixels: a landmark.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PointPair {
    pub moving: [f64; 2],
    pub fixed: [f64; 2],
}

/// How a moving slide's level-0 pixels map into the fixed slide's.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Transform {
    #[default]
    Identity,
    Affine {
        matrix: Affine,
    },
    /// The affine, then the inverse of the displacement field: moving point
    /// `p` lands at the fixed point `q` with `q + field(q) = affine(p)`.
    Warp {
        affine: Affine,
        field: DisplacementField,
    },
    /// Applied in order, first to last.
    Chain {
        steps: Vec<Transform>,
    },
}

impl Transform {
    pub fn affine(matrix: Affine) -> Self {
        Self::Affine { matrix }
    }

    /// Moving slide → fixed slide.
    pub fn forward(&self, p: Vec2) -> Vec2 {
        match self {
            Self::Identity => p,
            Self::Affine { matrix } => apply(matrix, p),
            Self::Warp { affine, field } => {
                let a = apply(affine, p);
                // Solve q + u(q) = a by fixed-point iteration; the field is
                // smooth and small next to its grid, so this converges in a
                // few steps.
                let mut q = a;
                for _ in 0..30 {
                    let u = field.at(q);
                    let next = Vec2::new(a.x - u.x, a.y - u.y);
                    let moved = (next.x - q.x).hypot(next.y - q.y);
                    q = next;
                    if moved < 1e-4 {
                        break;
                    }
                }
                q
            }
            Self::Chain { steps } => steps.iter().fold(p, |q, t| t.forward(q)),
        }
    }

    /// Fixed slide → moving slide, when the transform can be inverted.
    pub fn inverse(&self, q: Vec2) -> Option<Vec2> {
        match self {
            Self::Identity => Some(q),
            Self::Affine { matrix } => Some(apply(&invert(matrix)?, q)),
            Self::Warp { affine, field } => {
                let u = field.at(q);
                Some(apply(&invert(affine)?, Vec2::new(q.x + u.x, q.y + u.y)))
            }
            Self::Chain { steps } => steps.iter().rev().try_fold(q, |p, t| t.inverse(p)),
        }
    }

    /// The local linear part of [`Self::forward`] at `p`, `[dx'/dx, dx'/dy,
    /// dy'/dx, dy'/dy]`: what a follower pane needs for zoom and rotation,
    /// also for non-rigid warps.
    pub fn jacobian(&self, p: Vec2) -> [f64; 4] {
        match self {
            Self::Identity => [1.0, 0.0, 0.0, 1.0],
            Self::Affine { matrix: m } => [m[0], m[1], m[3], m[4]],
            _ => {
                let h = 4.0;
                let fx0 = self.forward(Vec2::new(p.x - h, p.y));
                let fx1 = self.forward(Vec2::new(p.x + h, p.y));
                let fy0 = self.forward(Vec2::new(p.x, p.y - h));
                let fy1 = self.forward(Vec2::new(p.x, p.y + h));
                [
                    (fx1.x - fx0.x) / (2.0 * h),
                    (fy1.x - fy0.x) / (2.0 * h),
                    (fx1.y - fx0.y) / (2.0 * h),
                    (fy1.y - fy0.y) / (2.0 * h),
                ]
            }
        }
    }

    /// The best single affine: exact for affines, the affine part of a
    /// warp, composed through chains.
    pub fn linear_part(&self) -> Affine {
        match self {
            Self::Identity => IDENTITY,
            Self::Affine { matrix } => *matrix,
            Self::Warp { affine, .. } => *affine,
            Self::Chain { steps } => steps
                .iter()
                .fold(IDENTITY, |acc, t| compose(&t.linear_part(), &acc)),
        }
    }

    /// True for transforms that are not a single affine.
    pub fn is_non_rigid(&self) -> bool {
        match self {
            Self::Warp { .. } => true,
            Self::Chain { steps } => steps.iter().any(Self::is_non_rigid),
            _ => false,
        }
    }

    /// Short name for display: `identity`, `affine`, `warp` or `chain`.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Identity => "identity",
            Self::Affine { .. } => "affine",
            Self::Warp { .. } => "warp",
            Self::Chain { .. } => "chain",
        }
    }

    /// Append a step after this one (flattening chains).
    pub fn then(self, next: Transform) -> Transform {
        match (self, next) {
            (Self::Identity, n) => n,
            (s, Self::Identity) => s,
            (Self::Affine { matrix: a }, Self::Affine { matrix: b }) => {
                Self::affine(compose(&b, &a))
            }
            (Self::Chain { mut steps }, n) => {
                steps.push(n);
                Self::Chain { steps }
            }
            (s, n) => Self::Chain { steps: vec![s, n] },
        }
    }
}

/// Whether a registration was checked, and held up.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RegistrationStatus {
    /// Checked on tissue the fit did not choose: its error is known.
    Verified,
    /// Nothing independent supports a distance.
    #[default]
    NotVerified,
    /// The slides could not be matched: a rough guess at best.
    Failed,
}

impl RegistrationStatus {
    pub fn name(self) -> &'static str {
        match self {
            Self::Verified => "verified",
            Self::NotVerified => "not_verified",
            Self::Failed => "failed",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: Vec2, b: Vec2, tol: f64) -> bool {
        (a.x - b.x).abs() < tol && (a.y - b.y).abs() < tol
    }

    #[test]
    fn affine_round_trip() {
        let m = similarity(1.3, 0.4, 100.0, -50.0);
        let t = Transform::affine(m);
        let p = Vec2::new(123.0, 456.0);
        assert!(close(t.inverse(t.forward(p)).unwrap(), p, 1e-9));
        let (s, a) = scale_and_angle(&m);
        assert!((s - 1.3).abs() < 1e-9 && (a - 0.4).abs() < 1e-9);
    }

    #[test]
    fn compose_matches_sequential_application() {
        let a = similarity(2.0, 0.3, 5.0, 7.0);
        let b = [1.0, 0.2, -3.0, 0.1, 0.9, 4.0];
        let p = Vec2::new(10.0, -20.0);
        assert!(close(
            apply(&compose(&b, &a), p),
            apply(&b, apply(&a, p)),
            1e-9
        ));
        let t = Transform::affine(a).then(Transform::affine(b));
        assert!(close(t.forward(p), apply(&b, apply(&a, p)), 1e-9));
    }

    #[test]
    fn warp_forward_inverts_inverse() {
        let mut field = DisplacementField::zeros(5, 5, [0.0, 0.0], [100.0, 100.0]);
        for (i, (x, y)) in field.dx.iter_mut().zip(field.dy.iter_mut()).enumerate() {
            *x = (i as f32 * 0.7).sin() * 6.0;
            *y = (i as f32 * 0.3).cos() * 4.0;
        }
        let t = Transform::Warp {
            affine: similarity(1.0, 0.1, 20.0, 10.0),
            field,
        };
        for p in [
            Vec2::new(50.0, 60.0),
            Vec2::new(250.0, 310.0),
            Vec2::new(390.0, 20.0),
        ] {
            let q = t.forward(p);
            assert!(close(t.inverse(q).unwrap(), p, 1e-3), "{p:?}");
        }
        let j = t.jacobian(Vec2::new(200.0, 200.0));
        assert!((j[0] * j[3] - j[1] * j[2] - 1.0).abs() < 0.2);
    }

    #[test]
    fn serde_round_trip() {
        let t = Transform::Chain {
            steps: vec![
                Transform::affine(similarity(1.0, 0.0, 1.0, 2.0)),
                Transform::Identity,
            ],
        };
        let s = serde_json::to_string(&t).unwrap();
        assert!(s.contains("\"kind\":\"chain\""));
        assert_eq!(serde_json::from_str::<Transform>(&s).unwrap(), t);
    }
}
