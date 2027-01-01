//! Progress tracking and cancellation shared by long-running analysis and registration jobs.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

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

    /// Set the units done, for work that reports its count from elsewhere
    /// (a worker on another computer).
    pub fn set_done(&self, done: usize) {
        self.done.store(done, Ordering::Relaxed);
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
