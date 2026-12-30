//! How each scan was left: its slice, window, zoom and place. The slice
//! viewer holds one scan at a time, so going from a patient's CT to the PET
//! and back opens the CT afresh; with this it comes back as it was. Kept
//! until the viewer is closed, by Series Instance UID.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use egui::Vec2;
use patina_radiology::Window;

/// One series as it was left.
#[derive(Debug, Clone)]
pub struct Left {
    pub index: usize,
    pub window: Window,
    /// The smallest step its window is set in.
    pub step: f64,
    pub preset: Option<String>,
    pub invert: bool,
    pub zoom: f32,
    pub pan: Vec2,
}

#[derive(Debug, Default)]
struct All {
    series: BTreeMap<String, Left>,
    /// Of a study or folder with several, the one shown last.
    last: BTreeMap<String, String>,
}

/// All that were open since the viewer was last closed.
#[derive(Debug, Clone, Default)]
pub struct AsLeft(Arc<Mutex<All>>);

impl AsLeft {
    /// `from` is where the series was opened from.
    pub fn keep(&self, from: &str, series: &str, left: Left) {
        // Files that name no series can't be told apart.
        if !series.is_empty()
            && let Ok(mut all) = self.0.lock()
        {
            all.last.insert(from.to_owned(), series.to_owned());
            all.series.insert(series.to_owned(), left);
        }
    }

    pub fn get(&self, series: &str) -> Option<Left> {
        self.0.lock().ok()?.series.get(series).cloned()
    }

    /// The series last shown of those opened from `from`.
    pub fn last(&self, from: &str) -> Option<String> {
        self.0.lock().ok()?.last.get(from).cloned()
    }
}
