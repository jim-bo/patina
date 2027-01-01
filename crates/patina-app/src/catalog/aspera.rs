//! On the page of a dataset that comes only by IBM Aspera: whether this
//! computer has what fetches it, and the button that installs it.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use patina_catalog::Entry;
use patina_catalog::aspera_setup::{self, Has};

enum Said {
    Step(String),
    /// What Homebrew would do that the person has to agree to first.
    Ask(String),
    /// What is there now, and why setting up failed if it did.
    Done(Has, Option<String>),
}

struct Working {
    /// The step being done. Empty while only looking.
    step: String,
    stop: Arc<AtomicBool>,
    said: Receiver<Said>,
}

#[derive(Default)]
pub struct AsperaPanel {
    working: Option<Working>,
    has: Option<Has>,
    failed: Option<String>,
    ask: Option<String>,
    /// Something was installed from here.
    finished: bool,
}

/// Said until the first bytes come: `ascli` tries for minutes where a network
/// blocks it.
pub const CONNECTING: &str = "Connecting to the archive. Where a network blocks Aspera, it takes up to three minutes to find out.";

pub fn needed(e: &Entry) -> bool {
    e.source.adapter == "aspera"
}

impl AsperaPanel {
    /// Whether a copy of `e` can be fetched, as far as is known.
    pub fn ready(&self, e: &Entry) -> bool {
        !needed(e) || matches!(self.has, Some(Has::Everything | Has::Ascli(_)))
    }

    /// Look what is there and, to `install`, get the rest. `agreed`: to what
    /// Homebrew would do.
    fn start(&mut self, install: bool, agreed: bool) {
        let (tx, rx) = channel();
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        crate::awake::spawn(move || {
            let say = |s: &str| {
                let _ = tx.send(Said::Step(s.to_owned()));
            };
            let stop = || stopped.load(Ordering::Relaxed);
            let set_up = || {
                if !agreed && let Some(what) = aspera_setup::homebrew_would(&stop)? {
                    let _ = tx.send(Said::Ask(what));
                    return Ok(());
                }
                aspera_setup::set_up(&say, &stop)
            };
            let why = install.then(set_up).and_then(Result::err);
            let _ = tx.send(Said::Done(aspera_setup::has(), why));
        });
        self.failed = None;
        self.ask = None;
        self.finished = install;
        self.working = Some(Working {
            step: if install { "Starting…" } else { "" }.into(),
            stop,
            said: rx,
        });
    }

    fn poll(&mut self) {
        while let Some(w) = &mut self.working {
            match w.said.try_recv() {
                Ok(Said::Step(s)) => w.step = s,
                Ok(Said::Ask(s)) => self.ask = Some(s),
                Ok(Said::Done(has, why)) => {
                    self.has = Some(has);
                    self.failed = why;
                    self.working = None;
                }
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => {
                    self.has = Some(Has::Nothing);
                    self.working = None;
                }
            }
        }
    }
}

/// What is missing, and the way to it. Nothing once everything is there.
pub fn card(ui: &mut egui::Ui, panel: &mut AsperaPanel) {
    panel.poll();
    if panel.has.is_none() && panel.working.is_none() {
        panel.start(false, false);
    }
    if let Some(w) = &panel.working {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(200));
        ui.horizontal(|ui| {
            ui.spinner();
            if w.step.is_empty() {
                ui.label("Looking for the program that fetches this dataset…");
            } else if w.stop.load(Ordering::Relaxed) {
                ui.label("Stopping…");
            } else {
                ui.label(&w.step);
                if ui.button("Cancel").clicked() {
                    w.stop.store(true, Ordering::Relaxed);
                }
            }
        });
        return;
    }
    let has = panel.has.clone().unwrap_or(Has::Nothing);
    if has == Has::Everything {
        if panel.finished {
            ui.label("Aspera is set up. Choose slides, then keep a copy.");
        }
        return;
    }
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.label(egui::RichText::new("This dataset needs IBM Aspera").strong());
        ui.label(match &has {
            Has::Ascli(_) => "IBM's ascli program is here, but not the transfer program it usually works with. If a download fails, set Aspera up.",
            Has::Ruby(_) => "The archive sends it only that way, which takes two free programs from IBM. Patina can install them for your account: no password, about 100 MB and a minute or two.",
            Has::Homebrew(_) => "The archive sends it only that way, which takes two free programs from IBM and Ruby to run them. Patina can install Ruby with Homebrew, then IBM's programs for your account. It takes several minutes. Where Homebrew would take much longer or change other programs, Patina asks first.",
            Has::Everything | Has::Nothing => "The archive sends it only that way, which takes two free programs from IBM and Ruby 3.3 or newer to run them. Install Homebrew (on a Mac) or Ruby first, then come back and Patina does the rest.",
        });
        ui.label(
            egui::RichText::new("IBM's own terms apply to its programs. Hospital networks often block Aspera, which needs outgoing port 33001.")
                .small()
                .weak(),
        );
        if let Some(what) = panel.ask.clone() {
            ui.label(format!("{what} Or install Ruby 3.3 or newer another way, then look again."));
            ui.horizontal_wrapped(|ui| {
                if ui.button("Let Homebrew do this").clicked() {
                    panel.start(true, true);
                }
                if ui.button("Look again").clicked() {
                    panel.start(false, false);
                }
                if ui.button("Not now").clicked() {
                    panel.ask = None;
                }
            });
            return;
        }
        if let Some(why) = &panel.failed {
            ui.colored_label(egui::Color32::from_rgb(220, 120, 60), if why == "Stopped" {
                    "Stopped before it was finished.".to_owned()
                } else {
                    format!("Setting up failed. {why}")
                });
        }
        ui.horizontal_wrapped(|ui| {
            if has == Has::Nothing {
                if cfg!(target_os = "macos") {
                    ui.hyperlink_to("Get Homebrew", "https://brew.sh");
                } else {
                    ui.hyperlink_to("Get Ruby", "https://www.ruby-lang.org/en/documentation/installation/");
                }
                if ui.button("Look again").clicked() {
                    panel.start(false, false);
                }
            } else if ui.button("Set up Aspera").clicked() {
                panel.start(true, false);
            }
            ui.hyperlink_to(
                "What this installs",
                "https://patina.bio/docs/reference/catalog.html#datasets-sent-by-aspera",
            );
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::{Harness, kittest::Queryable};

    /// Before Homebrew builds or upgrades programs, the person is asked
    /// (issue 1196).
    #[test]
    fn asks_before_homebrew_does_much() {
        let what = "To install Ruby, Homebrew would build 19 programs on this computer, which can take hours.";
        let (tx, said) = channel();
        let panel = AsperaPanel {
            working: Some(Working {
                step: "Starting…".into(),
                stop: Arc::default(),
                said,
            }),
            ..Default::default()
        };
        let mut h = Harness::new_ui_state(|ui, p: &mut AsperaPanel| card(ui, p), panel);
        tx.send(Said::Ask(what.into())).unwrap();
        tx.send(Said::Done(Has::Homebrew("/brew".into()), None))
            .unwrap();
        h.run_steps(3);
        h.get_by_label_contains("build 19 programs");
        h.get_by_label("Let Homebrew do this");
        h.get_by_label("Look again");
        assert!(h.query_by_label("Set up Aspera").is_none());

        h.get_by_label("Not now").click();
        h.run_steps(3);
        assert!(h.query_by_label_contains("build 19 programs").is_none());
        h.get_by_label("Set up Aspera");
    }
}
