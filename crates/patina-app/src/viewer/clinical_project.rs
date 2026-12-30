//! Published patient data for a slide that is open by itself, or chosen in
//! the slide library. Patient data is kept in a project, so the window here
//! says so and makes one with these slides (issue 990).

use std::collections::BTreeMap;

use patina_core::clinical_import::published;

use super::*;

/// The window, while it is open.
pub(super) struct ClinicalProject {
    slides: Vec<Chosen>,
    /// The name being typed for the new project.
    name: String,
}

struct Chosen {
    uri: String,
    name: String,
    /// The dataset of the Data catalog that has it, and its key there.
    listed: Option<(String, String)>,
}

impl ClinicalProject {
    /// Whether a study of these slides published a table that Patina knows.
    fn has_table(&self) -> bool {
        let mut listed = self.slides.iter().filter_map(|s| s.listed.as_ref());
        listed.any(|(id, _)| published().iter().any(|p| p.datasets.contains(id)))
    }

    /// The slides in words, and whether they are several.
    fn said(&self) -> (String, bool) {
        match self.slides.as_slice() {
            [one] => (one.name.clone(), false),
            many => (format!("the {} chosen slides", many.len()), true),
        }
    }
}

impl State {
    /// `clinical.add-published` from the library: its window, unless the
    /// slides there already say which study they are of.
    pub(super) fn ask_clinical_project(&mut self) -> bool {
        let Some(p) = self.project.as_ref().filter(|p| p.library_view) else {
            return false;
        };
        let open = p.open.as_ref().map(|o| o.slide.clone());
        let chosen: Vec<&patina_core::project::Slide> = match &open {
            Some(id) => p.slide(id).into_iter().collect(),
            None => p.selection.iter().filter_map(|id| p.slide(id)).collect(),
        };
        let known = |s: &&patina_core::project::Slide| {
            patina_core::clinical::catalog_of(s).is_some_and(|c| {
                published()
                    .iter()
                    .any(|p| p.datasets.iter().any(|d| d == c))
            })
        };
        if match chosen.is_empty() {
            true => p.slides.iter().any(|s| known(&s)),
            false => chosen.iter().any(known),
        } {
            return false;
        }
        let chosen: Vec<_> = chosen
            .iter()
            .map(|s| (s.uri.clone(), s.name.clone()))
            .collect();
        let slides: Vec<_> = chosen
            .into_iter()
            .map(|(uri, name)| Chosen {
                listed: self.catalog.listing(&uri, self.config_dir.as_deref()),
                uri,
                name,
            })
            .collect();
        // The name of their study, or the slide's.
        let studies: std::collections::BTreeSet<_> = slides
            .iter()
            .map(|s| s.listed.as_ref().map(|l| &l.0))
            .collect();
        let name = match (
            studies.into_iter().collect::<Vec<_>>().as_slice(),
            slides.as_slice(),
        ) {
            ([Some(id)], _) => self.catalog.title_of(id).unwrap_or_default(),
            (_, [one]) => one.name.clone(),
            _ => String::new(),
        };
        self.clinical_project = Some(ClinicalProject { slides, name });
        true
    }

    /// Add a slide the way its catalog dataset does, with its case, stain and
    /// licence. Nothing happens to one that no dataset has.
    pub(super) fn add_as_listed(&mut self, uri: &str) -> Result<(), String> {
        let config = self.config_dir.clone();
        let Some((id, key)) = self.catalog.listing(uri, config.as_deref()) else {
            return Ok(());
        };
        self.add_listed(&id, &[key])
    }

    fn add_listed(&mut self, id: &str, keys: &[String]) -> Result<(), String> {
        let args = serde_json::json!({ "id": id, "slides": keys, "layers": [] });
        crate::catalog::run(self, "add", &args)?;
        if let Some(p) = &mut self.project {
            p.refresh();
        }
        Ok(())
    }
}

impl ViewerApp {
    pub(super) fn clinical_project_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.state.clinical_project.take() else {
            return;
        };
        let behind = self.state.can_add_open_to().map(str::to_owned);
        let mut keep = !crate::dialog::escape(ctx);
        let mut make = None;
        crate::dialog::window("Add published patient data", ctx)
            .resizable(false)
            .default_width(420.0)
            .show(ctx, |ui| {
                let (slides, several) = d.said();
                let (are, them) = if several { ("are", "them") } else { ("is", "it") };
                if d.slides.is_empty() {
                    ui.label("Patient data is kept in a project, and none is open. Choose slides in the slide library first, or make a project and add slides to it.");
                } else {
                    ui.label(format!("Patient data is kept in a project, and {slides} {are} in none that is open. Make a project with {them} to go on."));
                    if behind.is_none() {
                        ui.label(format!("To use a project you have, open it first, and then {slides} again."));
                    }
                    if !d.has_table() {
                        ui.label(format!("Patina knows no published patient data for {slides}. In a project you can import a table of your own."));
                    }
                }
                ui.add_space(6.0);
                let r = ui
                    .add(egui::TextEdit::singleline(&mut d.name).hint_text("Project name"))
                    .accessible_name("Project name");
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    let ok = !d.name.trim().is_empty();
                    let button = crate::theme::primary_button("Make the project");
                    if (ui.add_enabled(ok, button).clicked() || enter) && ok {
                        make = Some(Some(d.name.trim().to_owned()));
                    }
                    if let Some(p) = &behind
                        && ui.button(format!("Use {p}")).clicked()
                    {
                        make = Some(None);
                    }
                    if ui.button("Cancel").clicked() {
                        keep = false;
                    }
                });
            });
        if let Some(name) = make {
            if let Err(e) = self.make_clinical_project(&d, name) {
                self.state.notice = Some(Notice::error(e));
            }
        } else if keep {
            self.state.clinical_project = Some(d);
        }
    }

    /// Put the slides in a project of this name, or in the one that is open
    /// behind the slide, and carry on with the patient data there.
    fn make_clinical_project(
        &mut self,
        d: &ClinicalProject,
        name: Option<String>,
    ) -> Result<(), String> {
        match name {
            Some(name) => {
                let args = serde_json::json!({ "name": name });
                self.invoke("project.new", &args, Source::User)?;
            }
            None => self.state.project_in_front(),
        }
        let mut sets: BTreeMap<&str, Vec<String>> = BTreeMap::new();
        let mut others = Vec::new();
        for s in &d.slides {
            match &s.listed {
                Some((id, key)) => sets.entry(id).or_default().push(key.clone()),
                None => others.push(&s.uri),
            }
        }
        for (id, keys) in sets {
            self.state.add_listed(id, &keys)?;
        }
        if !others.is_empty() {
            let args = serde_json::json!({ "paths": others });
            self.invoke("project.add-slides", &args, Source::User)?;
        }
        if let [one] = d.slides.as_slice() {
            let called = Some(one.name.clone());
            self.state.add_and_open(one.uri.clone(), called)?;
        }
        if d.has_table() {
            let none = serde_json::json!({});
            self.invoke("clinical.add-published", &none, Source::User)?;
        }
        Ok(())
    }
}
