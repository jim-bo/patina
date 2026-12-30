//! In-app help (navigation slice 5): a Help panel beside whatever is
//! shown, with the manual's page for that place or Viewer mode bundled
//! into the app, so it works offline and always matches this version.

use egui::Ui;
use patina_api::json;

use crate::annotate::Edit;
use crate::nav::{Mode, Place};

/// The manual online; the panel links each page there too.
pub const DOCS_URL: &str = "https://jim-bo.github.io/patina/";

/// One help page: its title, the bundled Markdown and the manual's page.
pub struct Page {
    pub title: &'static str,
    pub text: &'static str,
    pub path: &'static str,
}

const GETTING_AROUND: &str = include_str!("../../../docs/getting-around.md");
const CATALOG: &str = "# The Data catalog

Public cancer imaging datasets that Patina can stream or download: slides,
and CT, MRI and PET scans. Search by words or facets such as `organ:breast`
or `stain:H&E`, open a dataset to see its slides and annotation layers,
then add slides (with their layers) to a project.

Public data is not checked for PHI unless you tick **Scan for PHI as they
load**. Agents can search and load from the catalog over MCP.";

/// The pages are about the whole app, so in a browser this comes before them.
const ONLY_IN_APP: &str = "Only the desktop app has the Data catalog, the slide \
library, guided demos, registration and figures, and opens or saves files on \
your computer. The menus show what works here; the rest is grey.";

/// The page for what is shown: the Viewer's mode, or the place.
pub fn page(place: Place, mode: Mode) -> Page {
    match (place, mode) {
        (Place::Viewer, Mode::Compare) => Page {
            title: "Comparing slides",
            text: include_str!("../../../docs/compare.md"),
            path: "compare.html",
        },
        (Place::Viewer, Mode::Explore) => Page {
            title: "Explore",
            text: include_str!("../../../docs/explore.md"),
            path: "explore.html",
        },
        (Place::Viewer, Mode::Figure) => Page {
            title: "Figure mode",
            text: include_str!("../../../docs/figures.md"),
            path: "figures.html",
        },
        (Place::Viewer, Mode::Review) => Page {
            title: "Review mode",
            text: include_str!("../../../docs/review-mode.md"),
            path: "review-mode.html",
        },
        (Place::Viewer, Mode::Slide | Mode::Annotate) => Page {
            title: "Cell detection and measurements",
            text: include_str!("../../../docs/analysis.md"),
            path: "analysis.html",
        },
        (Place::Projects, _) => Page {
            title: "The slide library and projects",
            text: include_str!("../../../docs/projects.md"),
            path: "projects.html",
        },
        (Place::Work, _) => Page {
            title: "My work and review workflows",
            text: include_str!("../../../docs/workflows.md"),
            path: "workflows.html",
        },
        (Place::Catalog, _) => Page {
            title: "The Data catalog",
            text: CATALOG,
            path: "reference/catalog.html",
        },
        (Place::Home, _) => Page {
            title: "Getting around",
            text: GETTING_AROUND,
            path: "getting-around.html",
        },
    }
}

/// The Help panel on the right. Returns true when closed.
pub fn panel(ui: &mut Ui, page: &Page, pending: &mut Vec<Edit>) -> bool {
    let mut close = false;
    egui::Panel::right("help")
        .resizable(true)
        .default_size(340.0)
        .min_size(260.0)
        .max_size(560.0)
        .show(ui, |ui| {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.strong("Help");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .button("Close")
                        .on_hover_text("Close help (F1)")
                        .clicked()
                    {
                        close = true;
                    }
                });
            });
            ui.horizontal_wrapped(|ui| {
                ui.weak(page.title);
                ui.hyperlink_to("Open in the manual", format!("{DOCS_URL}{}", page.path));
            });
            ui.horizontal_wrapped(|ui| {
                if ui.small_button("Getting around").clicked() {
                    pending.push(("help.panel", json!({ "page": "getting-around" })));
                }
                if ui
                    .small_button("Find anything (⌘K)")
                    .on_hover_text("Search every command by what it does")
                    .clicked()
                {
                    pending.push(("go.find-command", json!({})));
                }
                #[cfg(not(target_arch = "wasm32"))]
                if ui
                    .small_button("Guided demos")
                    .on_hover_text("Walk through a workflow step by step, on public slides")
                    .clicked()
                {
                    pending.push(("guide.open", json!({})));
                }
            });
            if cfg!(target_arch = "wasm32") {
                ui.label(ONLY_IN_APP);
            }
            ui.separator();
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| crate::terms_ui::markdown(ui, page.text));
        });
    close
}

/// The Getting around page, whatever is shown.
pub fn getting_around() -> Page {
    Page {
        title: "Getting around",
        text: GETTING_AROUND,
        path: "getting-around.html",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_place_and_mode_has_a_page() {
        for p in Place::ALL {
            for m in Mode::ALL {
                let page = page(p, m);
                assert!(page.text.len() > 200, "{p:?} {m:?}");
                assert!(page.path.ends_with(".html"));
            }
        }
    }
}
