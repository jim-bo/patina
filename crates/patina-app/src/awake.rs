//! Work that somebody started goes on at full speed while the window is
//! hidden or the screen is locked. macOS slows down an app that can't be
//! seen (App Nap) unless it says that it is at work, so every thread that
//! does such work holds a [`Working`] for as long as it runs. Elsewhere this
//! only counts.

use std::sync::Mutex;

/// How much work is under way, and what tells the system so.
static WORK: Mutex<(usize, Option<patina_macos::Activity>)> = Mutex::new((0, None));

/// Work under way, until it is dropped.
pub struct Working(());

/// Say that work starts.
pub fn working() -> Working {
    let mut w = WORK.lock().unwrap_or_else(|e| e.into_inner());
    w.0 += 1;
    if w.1.is_none() {
        w.1 = Some(patina_macos::Activity::begin(
            "Working in the background on what was asked for",
        ));
    }
    Working(())
}

impl Drop for Working {
    fn drop(&mut self) {
        let mut w = WORK.lock().unwrap_or_else(|e| e.into_inner());
        w.0 -= 1;
        if w.0 == 0 {
            w.1 = None;
        }
    }
}

/// `std::thread::spawn` for work that somebody started.
pub fn spawn(f: impl FnOnce() + Send + 'static) {
    std::thread::spawn(move || {
        let _work = working();
        f();
    });
}

/// How much work is under way.
#[cfg(test)]
pub fn under_way() -> usize {
    WORK.lock().unwrap_or_else(|e| e.into_inner()).0
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #1178: nothing told macOS of work in the background, which then took
    /// ten times as long with the window hidden. Other tests may have jobs
    /// of their own, so this looks from inside the work.
    #[test]
    fn background_work_says_that_it_is_under_way() {
        let mut job = crate::loader::Job::spawn(&egui::Context::default(), under_way);
        let (tx, rx) = std::sync::mpsc::channel();
        spawn(move || tx.send(under_way()).unwrap());
        assert!(rx.recv().unwrap() > 0);
        let seen = loop {
            match job.take() {
                Some(n) => break n,
                None => std::thread::yield_now(),
            }
        };
        assert!(seen > 0);
    }
}
