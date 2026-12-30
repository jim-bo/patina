//! Which commands work inside the web page around the canvas (shell mode).
//! The page draws its own panels, menus and places, so a command that opens
//! one of the app's does nothing there you can see, or changes the canvas
//! behind the page's back. Its Find anything asks here.
//!
//! A new command works in the page unless it is named below. The browser
//! behaviour "Find anything lists what works here" runs them all, and fails
//! on one that takes the page and the canvas apart.

/// What a command does in the web page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InPage {
    Works,
    /// Only the Mac app can: listed, greyed out.
    MacApp,
    /// The page has its own way to do it, or shows it all the time.
    Own,
}

pub const NEEDS_APP: &str = "Needs the Mac app";

pub fn of(id: &str) -> InPage {
    match id {
        "analysis.download-models-dialog"
        | "file.demo"
        | "file.demo-multiplex"
        | "library.open"
        | "mapping.reuse"
        | "multiplex.export-counts"
        | "multiplex.export-positivity"
        | "multiplex.load-gating"
        | "multiplex.load-markers"
        | "multiplex.save-gating"
        | "project.add-folder"
        | "project.add-slides"
        | "project.export"
        | "project.open-trash"
        | "registration.check-mode"
        | "registration.landmark-mode"
        | "registration.review"
        | "spatial.export"
        | "view.action-log"
        | "spatial.export-groups"
        | "registration.run-non-rigid"
        | "registration.run-similarity"
        | "work.approve-case"
        | "work.case-view"
        | "work.leave"
        | "work.next-case"
        | "work.next-slide"
        | "work.previous-case"
        | "work.previous-slide"
        | "work.summary"
        | "workflow.my-work"
        | "workflow.templates" => InPage::MacApp,
        "analysis.detect-dialog"
        | "explore.panel"
        | "go.back"
        | "go.find-command"
        | "go.forward"
        | "go.home"
        | "go.projects"
        | "go.viewer"
        | "go.work"
        | "help.panel"
        | "image.adjust-panel"
        | "multiplex.measure-dialog"
        | "multiplex.panel"
        | "notes.panel"
        | "project.browser"
        | "project.close"
        | "project.finish-reading"
        | "project.share"
        | "server.sign-out-here"
        | "view.annotation-panel"
        | "view.measurements"
        | "view.overview"
        | "view.slide-panel" => InPage::Own,
        _ => InPage::Works,
    }
}
