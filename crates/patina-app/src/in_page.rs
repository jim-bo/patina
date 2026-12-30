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

/// Why a menu item or button can't be used in the classic web viewer, which
/// draws the app itself in a browser: it asks for a file on this computer, or
/// belongs to a part the browser build leaves out. An agent that gives the
/// path or the data as arguments isn't asked here. The browser check
/// `e2e/web.mjs` runs every command the menus offer there.
pub fn not_in_classic(id: &str) -> Option<&'static str> {
    let left_out = matches!(
        id,
        "analysis.download-models-dialog"
            | "clinical.add-published"
            | "clinical.count-cells"
            | "clinical.export"
            | "clinical.import"
            | "detections.export-csv"
            | "detections.export-geojson"
            | "detections.import-geojson"
            | "file.export-annotations"
            | "file.export-notes"
            | "file.import-annotations"
            | "file.import-notes"
            | "file.open"
            | "file.open-folder"
            | "guide.open"
            | "library.open"
            | "multiplex.export-counts"
            | "multiplex.export-positivity"
            | "multiplex.load-gating"
            | "multiplex.load-markers"
            | "multiplex.save-gating"
            | "project.add-folder"
            | "project.add-slides"
            | "project.export"
            | "project.import-csv"
            | "project.import-qupath"
            | "project.new"
            | "project.open"
            | "project.relink"
            | "registration.check-mode"
            | "registration.landmark-mode"
            | "registration.review"
            | "registration.run"
            | "registration.run-non-rigid"
            | "registration.run-similarity"
            | "spatial.export"
            | "spatial.export-groups"
    );
    left_out.then_some(NEEDS_APP)
}

/// Why this build can't do what a button asks for: nothing on the desktop,
/// [`not_in_classic`] in a browser.
pub fn why_not_here(id: &str) -> Option<String> {
    let web = cfg!(target_arch = "wasm32");
    web.then(|| not_in_classic(id)).flatten().map(Into::into)
}
