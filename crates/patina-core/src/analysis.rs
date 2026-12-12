//! The [`Detector`] trait: analysis that reads slide pixels and writes
//! detections.
//!
//! A detector gets a [`TileSource`], a region and JSON parameters, and
//! returns detected objects with their measurements. It runs on a worker
//! thread, reports [`Progress`] and stops when asked. The built-in StarDist
//! cell detection (`patina-analysis`) is one; extensions add their own with
//! `Registry::add_detector` in `patina-api`, and every detector becomes an
//! `analysis.detect` choice for menus, scripts and agents.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use serde_json::Value;

use crate::detection::{Detection, Ring};
use crate::source::TileSource;

/// Where to look: a bounding box in level-0 pixels and, optionally, the
/// outline of the annotation it came from. Objects whose centroid falls
/// outside the outline are dropped.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Region {
    /// `[x0, y0, x1, y1]` in level-0 pixels.
    pub bounds: [f64; 4],
    /// Outer rings and holes of the annotation, in level-0 pixels; empty
    /// for the whole box. Even-odd rule, so holes need no marking.
    pub rings: Vec<Ring>,
    /// Id of the annotation, recorded as each detection's parent.
    pub parent: Option<String>,
}

impl Region {
    /// A rectangle with no outline.
    pub fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Self {
        Self {
            bounds: [x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1)],
            ..Default::default()
        }
    }

    pub fn width(&self) -> f64 {
        self.bounds[2] - self.bounds[0]
    }

    pub fn height(&self) -> f64 {
        self.bounds[3] - self.bounds[1]
    }

    /// Whether a level-0 point is inside the region.
    pub fn contains(&self, p: [f64; 2]) -> bool {
        let b = self.bounds;
        if p[0] < b[0] || p[1] < b[1] || p[0] >= b[2] || p[1] >= b[3] {
            return false;
        }
        if self.rings.is_empty() {
            return true;
        }
        let q = [p[0] as f32, p[1] as f32];
        self.rings
            .iter()
            .filter(|r| crate::detection::ring_contains(r, q))
            .count()
            % 2
            == 1
    }
}

/// Progress of a running analysis, shared between the worker and the UI.
#[derive(Debug, Default)]
pub struct Progress {
    done: AtomicUsize,
    total: AtomicUsize,
    cancel: AtomicBool,
    message: Mutex<String>,
}

impl Progress {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_total(&self, total: usize) {
        self.total.store(total, Ordering::Relaxed);
    }

    pub fn step(&self) {
        self.done.fetch_add(1, Ordering::Relaxed);
    }

    /// `(done, total)` work units, such as tiles.
    pub fn counts(&self) -> (usize, usize) {
        (
            self.done.load(Ordering::Relaxed),
            self.total.load(Ordering::Relaxed),
        )
    }

    /// Done as a fraction from 0 to 1.
    pub fn fraction(&self) -> f32 {
        let (d, t) = self.counts();
        if t == 0 {
            0.0
        } else {
            (d as f32 / t as f32).min(1.0)
        }
    }

    /// Ask the work to stop. It returns [`CANCELLED`] soon after.
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    pub fn set_message(&self, m: impl Into<String>) {
        *self.message.lock().expect("progress lock") = m.into();
    }

    pub fn message(&self) -> String {
        self.message.lock().expect("progress lock").clone()
    }
}

/// The error a detector returns when it was cancelled.
pub const CANCELLED: &str = "cancelled";

/// What a detector found.
#[derive(Debug, Clone, Default)]
pub struct DetectorOutput {
    /// Names of the measurements, in the order of each row's values.
    pub columns: Vec<String>,
    /// Each object with its measurements.
    pub rows: Vec<(Detection, Vec<f32>)>,
    /// What was run and how (model, parameters, timings), kept with the
    /// detections so results can be traced.
    pub run: Value,
}

/// Work that reads tiles and writes detections.
///
/// Implementations block (they run on a worker thread) and should check
/// [`Progress::cancelled`] between tiles.
pub trait Detector: Send + Sync {
    /// Namespaced id, such as `stardist-he` or `my-extension.threshold`.
    fn id(&self) -> &str;
    /// Name for menus.
    fn label(&self) -> &str;
    /// One sentence for agents and tooltips.
    fn description(&self) -> &str {
        ""
    }
    /// JSON Schema of the parameters object.
    fn params(&self) -> Value {
        serde_json::json!({ "type": "object" })
    }
    /// `Err` with a reason when it cannot run here, such as a missing model
    /// file.
    fn available(&self) -> Result<(), String> {
        Ok(())
    }
    /// Find objects in `region` of `source`.
    fn detect(
        &self,
        source: &dyn TileSource,
        region: &Region,
        params: &Value,
        progress: &Progress,
    ) -> Result<DetectorOutput, String>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn region_outline_and_holes() {
        let mut r = Region::rect(0.0, 0.0, 100.0, 100.0);
        assert!(r.contains([50.0, 50.0]));
        assert!(!r.contains([150.0, 50.0]));
        r.rings = vec![
            vec![[0.0, 0.0], [100.0, 0.0], [100.0, 100.0], [0.0, 100.0]],
            vec![[40.0, 40.0], [60.0, 40.0], [60.0, 60.0], [40.0, 60.0]],
        ];
        assert!(r.contains([10.0, 10.0]));
        assert!(!r.contains([50.0, 50.0]));
    }

    #[test]
    fn progress_counts_and_cancels() {
        let p = Progress::new();
        p.set_total(4);
        p.step();
        assert_eq!(p.fraction(), 0.25);
        assert!(!p.cancelled());
        p.cancel();
        assert!(p.cancelled());
    }
}
