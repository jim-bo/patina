//! The project browser, laid out like OMERO.web: a tree of datasets,
//! Unsorted and tags on the left; a thumbnail grid or list with stackable
//! filters in the centre; the selection's details on the right.
//!
//! Filters, sorting and selection are view state and change directly.
//! Everything that changes the project is queued as a registry command, so
//! it is logged and an agent could do the same.

use egui::{Color32, RichText, Sense, Ui};
use patina_api::{Value, json};
use patina_core::clinical::case_of;
use patina_core::phi_standing::PhiStanding;
use patina_core::project::{KvCondition, Op, Scope, Slide};
use patina_core::review::tag_words;

use crate::annotate::Edit;
use crate::project::{ConfirmDelete, Session};
use patina_core::Action;

const ERROR: Color32 = crate::theme::tokens::ERROR;

/// Payload when slides are dragged onto a dataset or tag.
#[derive(Clone)]
struct DraggedSlides(Vec<String>);

fn list(items: &[String]) -> Value {
    Value::Array(items.iter().cloned().map(Value::String).collect())
}

fn split_commas(s: &str) -> Vec<String> {
    s.split(',')
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_owned)
        .collect()
}

fn colour_of(hex: Option<&str>) -> Color32 {
    let rgb = hex.and_then(|h| {
        let v = u32::from_str_radix(h.trim_start_matches('#'), 16).ok()?;
        Some(Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8))
    });
    rgb.unwrap_or(Color32::from_gray(150))
}

/// The browser: tree, grid and details.
pub fn browser(
    ui: &mut Ui,
    p: &mut Session,
    data: &crate::project_tabs::TabData,
    progress: Option<(&str, &crate::work_ui::Progress)>,
    pending: &mut Vec<Edit>,
) {
    use crate::project_tabs::Tab;
    egui::Panel::top("project-tabs").show(ui, |ui| {
        crate::project_tabs::strip(ui, p, pending);
    });
    if !Tab::of(p).contains(&p.ui.tab) {
        p.ui.tab = Tab::Slides;
    }
    let patients = matches!(p.ui.tab, Tab::Summary | Tab::Patients);
    crate::patients_ui::ready(p, patients);
    if p.ui.tab != Tab::Slides {
        egui::CentralPanel::default().show(ui, |ui| {
            crate::project_tabs::page(ui, p, data, progress, pending);
        });
        return;
    }
    // Long names and paths (a TCGA barcode, an s3:// URL) must not widen
    // the side panels over the grid (N43): each keeps to a share of the
    // window and cuts what doesn't fit.
    let max = (ui.available_width() * 0.3).max(240.0);
    egui::Panel::left("project-tree")
        .resizable(true)
        .default_size(210.0)
        .max_size(max)
        .show(ui, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| tree(ui, p, pending));
        });
    egui::Panel::right("project-details")
        .resizable(true)
        .default_size(300.0)
        .max_size(max)
        .show(ui, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| details(ui, p, pending));
        });
    egui::CentralPanel::default().show(ui, |ui| {
        if !p.ui.patients.who.everyone() {
            crate::patients_ui::filter_line(ui, &mut p.ui.patients);
        }
        filter_bar(ui, p);
        #[cfg(not(target_arch = "wasm32"))]
        phi_line(ui, p, pending);
        ui.separator();
        if p.slides.is_empty() {
            ui.add_space(40.0);
            ui.vertical_centered(|ui| {
                ui.label(format!("This {} has no slides yet.", p.words().container));
                ui.label(if cfg!(target_arch = "wasm32") {
                    "Slides are added in the desktop app."
                } else {
                    "Drop slide files or folders here, or use File > Add slides…."
                });
                if Tab::of(p).contains(&Tab::Scans) {
                    ui.add_space(8.0);
                    ui.label("Its CT, MRI and other scans are on the Scans tab.");
                    if ui.button("Show its scans").clicked() {
                        pending.push(("go.projects", json!({ "tab": "scans" })));
                    }
                    ui.add_space(8.0);
                }
                let why = crate::in_page::why_not_here("project.add-slides")
                    .or_else(|| p.check(Action::Organise).err());
                if ui
                    .add_enabled(why.is_none(), egui::Button::new("Add slides…"))
                    .on_disabled_hover_text(why.unwrap_or_default())
                    .clicked()
                {
                    pending.push(("project.add-slides", json!({})));
                }
            });
        } else if p.visible.is_empty() {
            ui.add_space(20.0);
            ui.vertical_centered(|ui| ui.weak("No slides match these filters."));
        } else if p.ui.list {
            slide_list(ui, p, pending);
        } else {
            slide_grid(ui, p, pending);
        }
    });
}

/// "Server · group (level) · signed in as login", for a server project.
fn source_line(p: &Session) -> String {
    let mut line = p.source.clone();
    if let Some(g) = &p.access.group {
        let level = p.access.level.map_or("", |l| l.as_str());
        line.push_str(&format!(" · {g} ({level})"));
    }
    if !p.access.user.is_empty() {
        line.push_str(&format!(" · {}", p.access.user));
    }
    line
}

/// A row of a list at the side: as wide as the panel, its text cut where
/// the panel ends (whole on hover), so a long name neither widens the
/// panel nor runs out of it.
pub(crate) fn tree_row(ui: &mut Ui, selected: bool, text: String) -> egui::Response {
    let width = ui.available_width();
    ui.add(
        egui::Button::selectable(selected, (text, egui::Atom::grow()))
            .truncate()
            .min_size(egui::vec2(width, 0.0)),
    )
}

/// Set for one frame when the field for a new group's name opens.
fn new_group_id() -> egui::Id {
    egui::Id::unique("new-group-opened")
}

fn tree(ui: &mut Ui, p: &mut Session, pending: &mut Vec<Edit>) {
    let w = p.words();
    if p.in_library && !p.library_view {
        if ui
            .button("Library")
            .on_hover_text("Every slide on this computer, and all projects")
            .clicked()
        {
            pending.push(("library.open", json!({})));
        }
        ui.add_space(2.0);
    }
    ui.heading(&p.info.name);
    if p.is_remote() {
        ui.weak(RichText::new(source_line(p)).small())
            .on_hover_text(p.server_url.clone().unwrap_or_default());
    }
    if let Some(e) = &p.last_error {
        ui.colored_label(ERROR, e);
    }
    ui.add_space(4.0);
    let scope = p.query.filter.scope.clone();
    let mut new_scope = None;
    if tree_row(
        ui,
        scope == Scope::All,
        format!("All slides ({})", p.slides.len()),
    )
    .clicked()
    {
        new_scope = Some(Scope::All);
    }
    // Come to from the Patients tab, which says how many there are.
    if scope == Scope::NoPatient {
        let alone = p.slides.iter().filter(|s| case_of(s).is_none()).count();
        tree_row(ui, true, format!("Without a patient ({alone})"))
            .on_hover_text("Slides with no Case among their values");
    }
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.strong(w.groups);
        // The + sits at the right edge. A fixed gap sized for the button
        // made the panel creep wider whenever the button came out wider
        // than the guess (a new font or padding).
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let why = p.check(Action::Organise).err();
            if ui
                .add_enabled(why.is_none(), egui::Button::new("+").small())
                .on_hover_text(format!("New {}", w.group_lc))
                .accessible_name(format!("New {}", w.group_lc))
                .on_disabled_hover_text(why.unwrap_or_default())
                .clicked()
            {
                p.ui.new_dataset = Some(String::new());
                ui.data_mut(|d| d.insert_temp(new_group_id(), true));
            }
        });
    });
    if let Some(name) = &mut p.ui.new_dataset {
        let r = ui
            .add(egui::TextEdit::singleline(name).hint_text(format!("{} name", w.group)))
            .accessible_name(format!("{} name", w.group));
        // Typing goes there at once, as in File > New project… (#1033).
        if ui
            .data_mut(|d| d.remove_temp::<bool>(new_group_id()))
            .is_some()
        {
            r.request_focus();
        }
        if r.lost_focus() {
            if ui.input(|i| i.key_pressed(egui::Key::Enter)) && !name.trim().is_empty() {
                let mut args = json!({ "name": name.trim() });
                if !p.selection.is_empty() {
                    args["slides"] = list(&p.selection);
                }
                pending.push(("project.create-dataset", args));
            }
            p.ui.new_dataset = None;
        }
    }
    let datasets = p.datasets.clone();
    let organise = p.check(Action::Organise).err();
    for d in &datasets {
        if let Some((id, draft)) = &mut p.ui.renaming
            && *id == d.id
        {
            let r = ui
                .text_edit_singleline(draft)
                .accessible_name(format!("New name for {}", d.name));
            r.request_focus();
            if r.lost_focus() {
                if ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    pending.push((
                        "project.update-dataset",
                        json!({ "dataset": d.id, "name": draft.trim() }),
                    ));
                }
                p.ui.renaming = None;
            }
            continue;
        }
        let selected = scope == Scope::Dataset(d.id.clone());
        let r = tree_row(ui, selected, format!("{} ({})", d.name, d.slide_count));
        let r = if d.description.is_empty() {
            r
        } else {
            r.on_hover_text(&d.description)
        };
        if r.clicked() {
            new_scope = Some(Scope::Dataset(d.id.clone()));
        }
        if p.library_view && r.double_clicked() {
            pending.push(("project.open", json!({ "path": d.id })));
        }
        if let Some(dragged) = r.dnd_release_payload::<DraggedSlides>() {
            // Drop adds; hold Shift to move out of the dataset shown.
            if ui.input(|i| i.modifiers.shift)
                && let Scope::Dataset(from) = &scope
            {
                pending.push((
                    "project.move",
                    json!({ "dataset": d.id, "from": from, "slides": list(&dragged.0) }),
                ));
            } else {
                pending.push((
                    "project.link",
                    json!({ "dataset": d.id, "slides": list(&dragged.0) }),
                ));
            }
        }
        r.context_menu(|ui| {
            if let Some(why) = &organise {
                ui.weak(why);
                ui.disable();
            }
            if p.library_view && ui.button("Open project").clicked() {
                pending.push(("project.open", json!({ "path": d.id })));
                ui.close();
            }
            if ui.button("Rename").clicked() {
                p.ui.renaming = Some((d.id.clone(), d.name.clone()));
                ui.close();
            }
            if ui
                .button(format!("Delete {} (slides stay)…", w.group_lc))
                .on_hover_text(format!(
                    "Slides in no other {} move to {}",
                    w.group_lc, w.ungrouped
                ))
                .clicked()
            {
                p.ui.confirm_delete = Some(ConfirmDelete::Dataset {
                    id: d.id.clone(),
                    name: d.name.clone(),
                    slides: d.slide_count,
                });
                ui.close();
            }
        });
    }
    let unsorted = p.unsorted_count();
    if tree_row(
        ui,
        scope == Scope::Unsorted,
        format!("{} ({unsorted})", w.ungrouped),
    )
    .clicked()
    {
        new_scope = Some(Scope::Unsorted);
    }
    ui.add_space(6.0);
    ui.strong("Tags");
    if p.tags.is_empty() {
        ui.weak("No tags yet");
    }
    let tags = p.tags.clone();
    for t in &tags {
        let selected = matches!(&scope, Scope::Tag(n) if n.eq_ignore_ascii_case(&t.name));
        let r = ui
            .horizontal(|ui| {
                let (dot, _) = ui.allocate_exact_size(egui::vec2(10.0, 10.0), Sense::hover());
                ui.painter()
                    .circle_filled(dot.center(), 4.0, colour_of(t.colour.as_deref()));
                tree_row(
                    ui,
                    selected,
                    format!("{} ({})", tag_words(&t.name), t.slide_count),
                )
            })
            .inner;
        if r.clicked() {
            new_scope = Some(Scope::Tag(t.name.clone()));
        }
        if let Some(dragged) = r.dnd_release_payload::<DraggedSlides>() {
            pending.push((
                "project.tag",
                json!({ "slides": list(&dragged.0), "add": [t.name] }),
            ));
        }
        r.context_menu(|ui| {
            if ui.button("Delete tag…").clicked() {
                p.ui.confirm_delete = Some(ConfirmDelete::Tag {
                    name: t.name.clone(),
                    slides: t.slide_count,
                });
                ui.close();
            }
        });
    }
    ui.add_space(6.0);
    if organise.is_none()
        && ui
            .button("Trash…")
            .on_hover_text("What was removed from here, to put it back")
            .clicked()
    {
        pending.push(("project.open-trash", json!({})));
    }
    if let Some(s) = new_scope {
        p.query.filter.scope = s;
        p.apply_query();
    }
}

/// What was removed, each with a button that puts it back.
fn trash_window(ctx: &egui::Context, p: &mut Session, pending: &mut Vec<Edit>) {
    let container = p.words().container;
    let Some(trash) = &p.ui.trash else { return };
    let mut close = crate::dialog::escape(ctx);
    crate::dialog::window(format!("Trash of the {container}"), ctx)
        .default_width(460.0)
        .show(ctx, |ui| {
            match trash {
                Err(e) => {
                    ui.colored_label(ERROR, e);
                }
                Ok(rows) if rows.is_empty() => {
                    ui.label("The trash is empty.");
                }
                Ok(rows) => {
                    egui::ScrollArea::vertical().max_height(320.0).show_rows(
                        ui,
                        24.0,
                        rows.len(),
                        |ui, shown| {
                            for row in &rows[shown] {
                                ui.horizontal(|ui| {
                                    ui.set_height(24.0);
                                    let back = egui::Layout::right_to_left(egui::Align::Center);
                                    ui.with_layout(back, |ui| {
                                        let what = format!(
                                            "Put back {} {}",
                                            row.kind.to_lowercase(),
                                            row.name
                                        );
                                        if ui.button("Put back").accessible_name(what).clicked() {
                                            pending.push((
                                                "project.restore",
                                                json!({ "entry": row.id }),
                                            ));
                                        }
                                        ui.weak(&row.when);
                                        let name = egui::Layout::left_to_right(egui::Align::Center);
                                        ui.with_layout(name, |ui| {
                                            ui.weak(row.kind);
                                            ui.add(egui::Label::new(&row.name).truncate());
                                        });
                                    });
                                });
                            }
                        },
                    );
                }
            }
            ui.add_space(8.0);
            if ui.button("Close").clicked() {
                close = true;
            }
        });
    if close {
        p.ui.trash = None;
    }
}

/// How many slides the PHI check has not seen, and the check.
#[cfg(not(target_arch = "wasm32"))]
fn phi_line(ui: &mut Ui, p: &Session, pending: &mut Vec<Edit>) {
    if !p.check_phi || p.unchecked.is_empty() {
        return;
    }
    let (running, rest) = p.checks_to_come();
    ui.horizontal_wrapped(|ui| {
        if running > 0 {
            ui.spinner();
            let s = if running == 1 { "" } else { "s" };
            ui.weak(format!("Checking {running} slide{s} for PHI"));
        }
        let streamed = p.unchecked.streamed.len();
        if rest.is_empty() && streamed == 0 {
            return;
        }
        ui.label(crate::icons::icon(crate::icons::WARNING).color(crate::theme::tokens::WARNING));
        ui.label(crate::work_ui::not_checked(rest.len(), streamed));
        let why = p.check(Action::Organise).err();
        if !rest.is_empty()
            && ui
                .add_enabled(why.is_none(), egui::Button::new("Check for PHI"))
                .on_disabled_hover_text(why.unwrap_or_default())
                .on_hover_text("Checks them in the background, one after another")
                .clicked()
        {
            pending.push(("phi.check", json!({ "slides": rest, "background": true })));
        }
    });
}

fn filter_bar(ui: &mut Ui, p: &mut Session) {
    let mut changed = false;
    let keys = p.keys();
    ui.horizontal_wrapped(|ui| {
        let mut name = p.query.filter.name.clone().unwrap_or_default();
        if ui
            .add(
                egui::TextEdit::singleline(&mut name)
                    .hint_text("Filter by name")
                    .desired_width(160.0),
            )
            .accessible_name("Filter by name")
            .changed()
        {
            p.query.filter.name = (!name.is_empty()).then_some(name);
            changed = true;
        }
        let tag_names: Vec<String> = p.tags.iter().map(|t| t.name.clone()).collect();
        let free_tags: Vec<&String> = tag_names
            .iter()
            .filter(|t| {
                !p.query
                    .filter
                    .tags
                    .iter()
                    .any(|x| x.eq_ignore_ascii_case(t))
            })
            .collect();
        if !free_tags.is_empty() {
            ui.menu_button("+ Tag", |ui| {
                for t in free_tags {
                    if ui.button(tag_words(t)).clicked() {
                        p.query.filter.tags.push(t.clone());
                        changed = true;
                        ui.close();
                    }
                }
            });
        }
        if !keys.is_empty()
            && ui
                .button("+ Key")
                .on_hover_text("Filter on a metadata key")
                .clicked()
        {
            p.query.filter.metadata.push(KvCondition {
                key: keys[0].clone(),
                op: Op::Eq,
                value: String::new(),
            });
            changed = true;
        }
        // Agent notes waiting for a person (Phase 15): offered once any
        // slide has notes.
        let waiting = p.slides.iter().filter(|s| s.notes.to_review()).count();
        if (waiting > 0 || p.query.filter.notes_to_review)
            && ui
                .selectable_label(
                    p.query.filter.notes_to_review,
                    format!("Agent notes to review ({waiting})"),
                )
                .on_hover_text("Only slides with agent findings to review or questions to answer")
                .clicked()
        {
            p.query.filter.notes_to_review = !p.query.filter.notes_to_review;
            changed = true;
        }
        ui.separator();
        let sort_label = ui.label("Sort");
        let current = p.query.sort_by.clone().unwrap_or_else(|| "name".into());
        let label = match current.as_str() {
            "name" => "Name".to_owned(),
            "added" => "Date added".to_owned(),
            k => k.to_owned(),
        };
        egui::ComboBox::from_id_salt("sort")
            .selected_text(label)
            .show_ui(ui, |ui| {
                for (k, l) in [("name", "Name"), ("added", "Date added")] {
                    if ui.selectable_label(current == k, l).clicked() {
                        p.query.sort_by = Some(k.into());
                        changed = true;
                    }
                }
                for k in &keys {
                    if ui.selectable_label(&current == k, k).clicked() {
                        p.query.sort_by = Some(k.clone());
                        changed = true;
                    }
                }
            })
            .response
            .labelled_by(sort_label.id);
        let arrow = if p.query.descending { "Desc" } else { "Asc" };
        if ui
            .button(arrow)
            .on_hover_text("Reverse the order")
            .clicked()
        {
            p.query.descending = !p.query.descending;
            changed = true;
        }
        ui.separator();
        ui.selectable_value(&mut p.ui.list, false, "Grid");
        ui.selectable_value(&mut p.ui.list, true, "List");
        if !p.ui.list {
            // Narrow windows get a shorter slider rather than one cut off
            // by the side panel.
            let room = ui.available_width() - 8.0;
            ui.spacing_mut().slider_width = room.clamp(40.0, ui.spacing().slider_width);
            ui.add(egui::Slider::new(&mut p.ui.thumb_size, 80.0..=256.0).show_value(false))
                .on_hover_text("Thumbnail size")
                .accessible_name("Thumbnail size");
        }
        // In one piece: on a line of its own where it doesn't fit.
        let count = format!("{} of {}", p.visible.len(), p.slides.len());
        ui.add(egui::Label::new(egui::RichText::new(count).weak()).extend());
    });
    // The stacked conditions, one chip each.
    let mut remove_tag = None;
    let mut remove_cond = None;
    if !p.query.filter.tags.is_empty() || !p.query.filter.metadata.is_empty() {
        ui.horizontal_wrapped(|ui| {
            for (i, t) in p.query.filter.tags.iter().enumerate() {
                if ui.button(format!("tag: {}  ×", tag_words(t))).clicked() {
                    remove_tag = Some(i);
                }
            }
            for (i, c) in p.query.filter.metadata.iter_mut().enumerate() {
                ui.group(|ui| {
                    egui::ComboBox::from_id_salt(("kv-key", i))
                        .selected_text(&c.key)
                        .show_ui(ui, |ui| {
                            for k in &keys {
                                if ui.selectable_label(&c.key == k, k).clicked() {
                                    c.key = k.clone();
                                    changed = true;
                                }
                            }
                        })
                        .response
                        .accessible_name(format!("Filter {}: key", i + 1));
                    egui::ComboBox::from_id_salt(("kv-op", i))
                        .width(40.0)
                        .selected_text(c.op.symbol())
                        .show_ui(ui, |ui| {
                            for op in Op::ALL {
                                if ui.selectable_label(c.op == op, op.symbol()).clicked() {
                                    c.op = op;
                                    changed = true;
                                }
                            }
                        })
                        .response
                        .accessible_name(format!("Filter {}: comparison", i + 1));
                    if c.op != Op::Exists
                        && ui
                            .add(egui::TextEdit::singleline(&mut c.value).desired_width(70.0))
                            .accessible_name(format!("Filter {}: value", c.key))
                            .changed()
                    {
                        changed = true;
                    }
                    if ui
                        .small_button("×")
                        .accessible_name(format!("Remove filter {}", c.key))
                        .clicked()
                    {
                        remove_cond = Some(i);
                    }
                });
            }
        });
    }
    if let Some(i) = remove_tag {
        p.query.filter.tags.remove(i);
        changed = true;
    }
    if let Some(i) = remove_cond {
        p.query.filter.metadata.remove(i);
        changed = true;
    }
    if changed {
        p.apply_query();
    }
}

/// Click, Ctrl/Cmd-click and Shift-click selection.
fn click_select(ui: &Ui, p: &mut Session, id: &str) {
    let m = ui.input(|i| i.modifiers);
    if m.shift
        && let Some(anchor) = &p.ui.anchor
    {
        let order: Vec<&str> = p.visible.iter().map(|&i| p.slides[i].id.as_str()).collect();
        if let (Some(a), Some(b)) = (
            order.iter().position(|x| x == anchor),
            order.iter().position(|x| *x == id),
        ) {
            let (lo, hi) = (a.min(b), a.max(b));
            p.selection = order[lo..=hi].iter().map(|s| (*s).to_owned()).collect();
            return;
        }
    }
    if m.command {
        if let Some(pos) = p.selection.iter().position(|s| s == id) {
            p.selection.remove(pos);
        } else {
            p.selection.push(id.to_owned());
        }
    } else {
        p.selection = vec![id.to_owned()];
    }
    p.ui.anchor = Some(id.to_owned());
}

/// The menu on a slide: open, datasets, display settings, remove.
fn slide_menu(ui: &mut Ui, p: &mut Session, id: &str, pending: &mut Vec<Edit>) {
    if !p.selection.iter().any(|s| s == id) {
        p.selection = vec![id.to_owned()];
    }
    let sel = list(&p.selection);
    if p.selection.len() == 1 && ui.button("Open").clicked() {
        pending.push(("project.open-slide", json!({ "slide": id })));
        ui.close();
    }
    if p.selection.len() == 1 && ui.button("Copy display settings").clicked() {
        pending.push(("project.copy-display", json!({ "slide": id })));
        ui.close();
    }
    if let Err(why) = p.check(Action::Organise) {
        ui.separator();
        ui.weak(why);
        ui.disable();
    }
    if !p.datasets.is_empty() {
        ui.menu_button(format!("Add to {}", p.words().group_lc), |ui| {
            for d in &p.datasets {
                if ui.button(&d.name).clicked() {
                    pending.push(("project.link", json!({ "dataset": d.id, "slides": sel })));
                    ui.close();
                }
            }
        });
        ui.menu_button(format!("Move to {}", p.words().group_lc), |ui| {
            for d in &p.datasets {
                if ui.button(&d.name).clicked() {
                    pending.push(("project.move", json!({ "dataset": d.id, "slides": sel })));
                    ui.close();
                }
            }
        });
    }
    if let Scope::Dataset(d) = &p.query.filter.scope
        && ui
            .button(format!("Remove from this {}", p.words().group_lc))
            .clicked()
    {
        pending.push(("project.unlink", json!({ "dataset": d, "slides": sel })));
        ui.close();
    }
    ui.separator();
    if p.display_clipboard.is_some() && ui.button("Paste display settings").clicked() {
        pending.push(("project.paste-display", json!({ "slides": sel })));
        ui.close();
    }
    if ui.button("Reset display settings").clicked() {
        pending.push(("project.reset-display", json!({ "slides": sel })));
        ui.close();
    }
    ui.separator();
    if ui
        .button(format!("Remove from {}…", p.words().container))
        .clicked()
    {
        p.ask_to_remove_selected();
        ui.close();
    }
}

fn slide_grid(ui: &mut Ui, p: &mut Session, pending: &mut Vec<Edit>) {
    let size = p.ui.thumb_size;
    let gap = 10.0;
    // As many columns as fit at the chosen size, then stretched to fill the
    // row, so no strip is left empty beside them.
    let width = ui.available_width() - 2.0;
    let cols = (((width + gap) / (size + gap)).floor() as usize).max(1);
    let size = if p.visible.len() < cols {
        size
    } else {
        ((width - gap * (cols - 1) as f32) / cols as f32).max(size.min(width))
    };
    let card = egui::vec2(size, size + 22.0);
    let rows = p.visible.len().div_ceil(cols);
    let ctx = ui.ctx().clone();
    let mut budget = 12;
    let mut open = None;
    egui::ScrollArea::vertical().auto_shrink(false).show_rows(
        ui,
        card.y + gap,
        rows,
        |ui, range| {
            for row in range {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    for col in 0..cols {
                        let Some(&i) = p.visible.get(row * cols + col) else {
                            break;
                        };
                        let slide = p.slides[i].clone();
                        let selected = p.selection.contains(&slide.id);
                        let (rect, r) = ui.allocate_exact_size(card, Sense::click_and_drag());
                        r.widget_info(|| {
                            egui::WidgetInfo::selected(
                                egui::Role::Button,
                                true,
                                selected,
                                &slide.name,
                            )
                        });
                        if ui.is_rect_visible(rect) {
                            paint_card(ui, p, &ctx, &slide, rect, selected, &mut budget);
                        }
                        card_interact(ui, p, &slide, &r, pending, &mut open);
                    }
                });
                ui.add_space(gap);
            }
        },
    );
    if let Some(id) = open {
        pending.push(("project.open-slide", json!({ "slide": id })));
    }
}

pub(crate) fn paint_card(
    ui: &Ui,
    p: &mut Session,
    ctx: &egui::Context,
    slide: &Slide,
    rect: egui::Rect,
    selected: bool,
    budget: &mut usize,
) {
    let painter = ui.painter();
    let img_rect = egui::Rect::from_min_size(rect.min, egui::vec2(rect.width(), rect.width()));
    let visuals = ui.visuals();
    painter.rect_filled(img_rect, 4.0, visuals.extreme_bg_color);
    if let Some(t) = p.thumbnail(ctx, slide, budget) {
        let [w, h] = t.size().map(|v| v as f32);
        let s = (img_rect.width() - 8.0) / w.max(h);
        let r = egui::Rect::from_center_size(img_rect.center(), egui::vec2(w * s, h * s));
        painter.image(
            t.id(),
            r,
            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
            Color32::WHITE,
        );
    } else if let Some(err) = p.unreadable.get(&slide.id) {
        let _ = err;
        painter.text(
            img_rect.center(),
            egui::Align2::CENTER_CENTER,
            "missing",
            egui::FontId::proportional(13.0),
            ERROR,
        );
    } else {
        painter.text(
            img_rect.center(),
            egui::Align2::CENTER_CENTER,
            "…",
            egui::FontId::proportional(18.0),
            visuals.weak_text_color(),
        );
    }
    if selected {
        painter.rect_stroke(
            img_rect,
            4.0,
            egui::Stroke::new(2.5, visuals.selection.stroke.color),
            egui::StrokeKind::Inside,
        );
    }
    // Tag dots in the corner.
    for (k, t) in slide.tags.iter().take(5).enumerate() {
        let colour = p
            .tags
            .iter()
            .find(|x| &x.name == t)
            .map_or(Color32::from_gray(150), |x| colour_of(x.colour.as_deref()));
        painter.circle_filled(
            img_rect.right_top() + egui::vec2(-9.0 - 11.0 * k as f32, 9.0),
            4.0,
            colour,
        );
    }
    // The PHI check's result in the other corner: a warning chip when it
    // found something, a quiet one when it found nothing.
    let missed = p.check_phi && p.is_unchecked(&slide.id);
    if let Some((text, fill, ink)) = phi_badge(slide).or(missed.then_some(NOT_CHECKED)) {
        let font = egui::FontId::proportional(10.0);
        // Words too long for a small picture go on a second line.
        let room = (img_rect.width() - 18.0).max(40.0);
        let galley = ui.fonts_mut(|f| f.layout(text.to_owned(), font, ink, room));
        let chip = egui::Rect::from_min_size(
            img_rect.left_top() + egui::vec2(5.0, 4.0),
            galley.size() + egui::vec2(8.0, 2.0),
        );
        let painter = ui.painter();
        painter.rect_filled(chip, 3.0, fill);
        painter.galley(chip.min + egui::vec2(4.0, 1.0), galley, ink);
    }
    // Agent notes waiting for a person, in the bottom corner.
    if slide.notes.to_review() {
        let font = egui::FontId::proportional(10.0);
        let n = slide.notes.proposed + slide.notes.questions;
        let galley = ui.fonts_mut(|f| f.layout_no_wrap(format!("AI {n}"), font, Color32::WHITE));
        let chip = egui::Rect::from_min_size(
            img_rect.left_bottom() + egui::vec2(5.0, -galley.size().y - 6.0),
            galley.size() + egui::vec2(8.0, 2.0),
        );
        let painter = ui.painter();
        painter.rect_filled(chip, 3.0, NOTES_CHIP);
        painter.galley(chip.min + egui::vec2(4.0, 1.0), galley, Color32::WHITE);
    }
    let painter = ui.painter();
    let text_rect =
        egui::Rect::from_min_max(egui::pos2(rect.min.x, img_rect.max.y + 3.0), rect.max);
    // One line, cut so that it still tells the slide from the others; the
    // full name is on hover.
    let font = egui::FontId::proportional(12.0);
    let colour = if selected {
        visuals.strong_text_color()
    } else {
        visuals.text_color()
    };
    let name = p.short_name(&slide.name, text_rect.width(), |t| {
        ui.fonts_mut(|f| {
            f.layout_no_wrap(t.to_owned(), font.clone(), colour)
                .size()
                .x
        })
    });
    let galley = painter.layout_no_wrap(name, font, colour);
    let pos = egui::pos2(
        text_rect.center().x - galley.size().x.min(text_rect.width()) / 2.0,
        text_rect.min.y,
    );
    painter
        .with_clip_rect(text_rect)
        .galley(pos, galley, Color32::WHITE);
}

fn card_interact(
    ui: &Ui,
    p: &mut Session,
    slide: &Slide,
    r: &egui::Response,
    pending: &mut Vec<Edit>,
    open: &mut Option<String>,
) {
    if r.double_clicked() {
        *open = Some(slide.id.clone());
    } else if r.clicked() {
        click_select(ui, p, &slide.id);
    }
    if r.drag_started() {
        if !p.selection.contains(&slide.id) {
            p.selection = vec![slide.id.clone()];
        }
        r.dnd_set_drag_payload(DraggedSlides(p.selection.clone()));
    }
    let name = slide.name.clone();
    let r = r.clone().on_hover_text(name);
    r.context_menu(|ui| slide_menu(ui, p, &slide.id, pending));
}

/// The reader's keys in the order people read them, before any others.
const READER_KEYS: [&str; 6] = [
    "Width",
    "Height",
    "Channels",
    "Levels",
    "Microns per pixel",
    "Vendor",
];

/// The chip of a slide that nobody has checked and that needs it.
const NOT_CHECKED: (&str, Color32, Color32) =
    ("not checked", crate::theme::tokens::WARNING, Color32::BLACK);

/// The chip that says where a slide stands with PHI: text, fill and text
/// colour. None while it has not been checked.
fn phi_badge(slide: &Slide) -> Option<(&'static str, Color32, Color32)> {
    let text = PhiStanding::of(slide, None).chip()?;
    let quiet = matches!(text, "de-identified" | "checked");
    Some(if text == "PHI" {
        // Not the colour of the copy beside it, which waits for a check.
        (text, crate::theme::tokens::ERROR, Color32::BLACK)
    } else if quiet {
        let ink = crate::theme::tokens::TEXT_SECONDARY;
        (text, Color32::from_black_alpha(140), ink)
    } else {
        (text, crate::theme::tokens::WARNING, Color32::BLACK)
    })
}

/// The metadata columns of the list view: the reader's keys first, in a
/// sensible order, then the rest alphabetically, at most eight.
fn list_keys(p: &Session) -> Vec<String> {
    let all = p.keys();
    let mut keys: Vec<String> = READER_KEYS
        .iter()
        .filter_map(|r| all.iter().find(|k| k.eq_ignore_ascii_case(r)).cloned())
        .collect();
    // The PHI check has its own column.
    for k in all.into_iter().filter(|k| !k.starts_with("PHI ")) {
        if !keys.iter().any(|x| x.eq_ignore_ascii_case(&k)) {
            keys.push(k);
        }
    }
    keys.truncate(8);
    keys
}

/// Agent notes' colour in slide lists, as in the Notes panel.
const NOTES_CHIP: Color32 = Color32::from_rgb(0x7a, 0x55, 0xd6);

fn slide_list(ui: &mut Ui, p: &mut Session, pending: &mut Vec<Edit>) {
    let keys = list_keys(p);
    // The agent notes column, once any slide has notes.
    let notes_col = p.slides.iter().any(|s| !s.notes.is_empty());
    let mut open = None;
    // Grid row 0 is the header; a selected slide shades its whole row,
    // not only the name.
    let selected_rows: Vec<usize> = p
        .visible
        .iter()
        .enumerate()
        .filter(|(_, idx)| p.selection.contains(&p.slides[**idx].id))
        .map(|(row, _)| row + 1)
        .collect();
    egui::ScrollArea::both().auto_shrink(false).show(ui, |ui| {
        egui::Grid::new("slide-list")
            .num_columns(4 + keys.len() + usize::from(notes_col))
            .with_row_color(move |row, style| {
                if selected_rows.contains(&row) {
                    Some(style.visuals.selection.bg_fill)
                } else if row % 2 == 0 && row > 0 {
                    Some(style.visuals.faint_bg_color)
                } else {
                    None
                }
            })
            .show(ui, |ui| {
                ui.strong("Name");
                ui.strong(p.words().groups);
                ui.strong("Tags");
                ui.strong("PHI check");
                if notes_col {
                    ui.strong("Agent notes");
                }
                for k in &keys {
                    ui.strong(k);
                }
                ui.end_row();
                for idx in p.visible.clone() {
                    let slide = p.slides[idx].clone();
                    let selected = p.selection.contains(&slide.id);
                    let r = ui.add(
                        egui::Button::selectable(selected, &slide.name)
                            .sense(Sense::click_and_drag()),
                    );
                    card_interact(ui, p, &slide, &r, pending, &mut open);
                    let ds: Vec<&str> = slide
                        .datasets
                        .iter()
                        .filter_map(|d| {
                            p.datasets
                                .iter()
                                .find(|x| &x.id == d)
                                .map(|x| x.name.as_str())
                        })
                        .collect();
                    ui.label(ds.join(", "));
                    ui.label(
                        slide
                            .tags
                            .iter()
                            .map(|t| tag_words(t))
                            .collect::<Vec<_>>()
                            .join(", "),
                    );
                    let standing = PhiStanding::of(&slide, None);
                    match standing {
                        PhiStanding::ContainsPhi => {
                            ui.colored_label(crate::theme::tokens::ERROR, standing.label());
                        }
                        PhiStanding::Original
                        | PhiStanding::OutOfDateCopy
                        | PhiStanding::Flagged
                        | PhiStanding::BlackoutsUnchecked => {
                            ui.colored_label(crate::theme::tokens::WARNING, standing.label());
                        }
                        PhiStanding::NotChecked => {
                            ui.weak(standing.label());
                        }
                        _ => {
                            ui.label(standing.label());
                        }
                    }
                    if notes_col {
                        let t = &slide.notes;
                        if t.to_review() {
                            ui.colored_label(NOTES_CHIP, t.describe());
                        } else if t.findings > 0 {
                            ui.weak(format!("{} findings reviewed", t.findings));
                        } else if t.notes > 0 {
                            ui.weak(format!("{} notes", t.notes));
                        } else {
                            ui.label("");
                        }
                    }
                    for k in &keys {
                        let v = slide.value(k).unwrap_or("");
                        // Numbers right-aligned so their digits line up.
                        if v.parse::<f64>().is_ok() {
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    ui.label(v);
                                },
                            );
                        } else {
                            ui.label(v);
                        }
                    }
                    ui.end_row();
                }
            });
    });
    if let Some(id) = open {
        pending.push(("project.open-slide", json!({ "slide": id })));
    }
}

fn details(ui: &mut Ui, p: &mut Session, pending: &mut Vec<Edit>) {
    match p.selection.len() {
        0 => project_details(ui, p, pending),
        1 => {
            let id = p.selection[0].clone();
            if let Some(s) = p.slide(&id).cloned() {
                slide_details(ui, p, &s, pending);
            }
        }
        n => many_details(ui, p, n, pending),
    }
}

/// A value in a details grid: one line, cut to the panel with the whole
/// of it on hover, so a long name can't push the panel's contents out of
/// view. (egui shows the whole of a cut label on hover.)
fn value(ui: &mut Ui, text: &str) -> egui::Response {
    ui.add(egui::Label::new(text).truncate())
}

pub(crate) fn project_details(ui: &mut Ui, p: &mut Session, pending: &mut Vec<Edit>) {
    ui.heading(if p.library_view { "Library" } else { "Project" });
    if p.library_view {
        ui.weak("Every slide opened or added on this computer, wherever the file is. Projects are collections of these slides; a slide in several projects keeps one set of tags, metadata and annotations.");
        ui.add_space(4.0);
    }
    egui::Grid::new("project-fields")
        .num_columns(2)
        .show(ui, |ui| {
            ui.label("Name");
            value(ui, &p.info.name);
            ui.end_row();
            if p.is_remote() {
                ui.label("Server");
                value(ui, &p.source).on_hover_text(p.server_url.clone().unwrap_or_default());
                ui.end_row();
                if let Some(g) = &p.access.group {
                    ui.label("Group");
                    let level = p.access.level.map_or("", |l| l.as_str());
                    value(ui, &format!("{g} ({level})"));
                    ui.end_row();
                }
                ui.label("Owner");
                value(ui, &p.access.owner);
                ui.end_row();
            }
            if p.in_library && !p.library_view {
                ui.label("Kept in");
                ui.label("The slide library");
                ui.end_row();
            }
            if let Some(path) = &p.path {
                ui.label("File");
                let name = std::path::Path::new(path)
                    .file_name()
                    .map_or_else(|| path.clone(), |n| n.to_string_lossy().into_owned());
                value(ui, &name).on_hover_text(path);
                ui.end_row();
            }
            ui.label("Slides");
            ui.label(p.slides.len().to_string());
            ui.end_row();
            ui.label(p.words().groups);
            ui.label(p.datasets.len().to_string());
            ui.end_row();
            ui.label("Created");
            value(
                ui,
                &format!(
                    "{} by {}",
                    p.info.details.created_at.get(..10).unwrap_or(""),
                    p.info.details.created_by
                ),
            );
            ui.end_row();
        });
    if !p.info.description.is_empty() {
        ui.label(&p.info.description);
    }
    ui.add_space(8.0);
    if p.server.as_ref().is_some_and(|s| !s.is_anonymous())
        && ui
            .button("Share…")
            .on_hover_text("Who can open this project, and sharing it with people and groups")
            .clicked()
    {
        pending.push(("project.share", json!({})));
    }
    for (label, id, action) in [
        ("Add slides…", "project.add-slides", Action::Organise),
        (
            "Add folder of slides…",
            "project.add-folder",
            Action::Organise,
        ),
        (
            "Import metadata from CSV…",
            "project.import-csv",
            Action::Organise,
        ),
        ("Import patient data…", "clinical.import", Action::Organise),
        (
            "Add published patient data…",
            "clinical.add-published",
            Action::Organise,
        ),
        (
            "Import QuPath project…",
            "project.import-qupath",
            Action::Organise,
        ),
        ("Relink moved slides…", "project.relink", Action::Manage),
    ] {
        if (p.is_remote() || p.library_view) && id == "project.import-qupath" {
            continue;
        }
        if p.library_view && id.starts_with("clinical.") {
            continue;
        }
        let why = crate::in_page::why_not_here(id).or_else(|| p.check(action).err());
        if ui
            .add_enabled(why.is_none(), egui::Button::new(label))
            .on_disabled_hover_text(why.unwrap_or_default())
            .clicked()
        {
            pending.push((id, json!({})));
        }
    }
    if p.in_library && !p.library_view && !p.is_remote() {
        // Workflow runs on this computer: slide QC and the like, with the
        // person at the desk as the reviewer.
        let setup_id = ui.scope_id().with(("workflow-setup", "local"));
        ui.horizontal(|ui| {
            if crate::work_ui::can_set_up()
                && ui
                    .button("Set up workflow…")
                    .on_hover_text("Run a workflow, such as slide QC, on this project's slides")
                    .clicked()
            {
                let s = crate::work_ui::Setup::local(&p.id.to_string(), &p.info.name);
                ui.data_mut(|d| d.insert_temp(setup_id, Some(s)));
            }
            if ui
                .button("Workflow progress…")
                .on_hover_text("How far this project's workflows have got, slide by slide")
                .clicked()
            {
                pending.push((
                    "workflow.progress",
                    json!({ "server": "local", "project": p.id.to_string() }),
                ));
            }
        });
        crate::work_ui::setup_dialog(ui.ctx(), setup_id, "local", pending);
    }
    if p.export.is_some()
        && ui
            .button("Save project as file…")
            .on_hover_text("Write this project to a .patina file to share or back up. Slide files are not copied.")
            .clicked()
    {
        pending.push(("project.export", json!({})));
    }
    if p.busy() {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.weak("Reading new slides");
        });
    }
    ui.add_space(8.0);
    ui.weak("Select a slide to see its details. Double-click to open it.");
}

fn section(ui: &mut Ui, title: &str) {
    ui.add_space(8.0);
    ui.strong(title);
}

fn slide_details(ui: &mut Ui, p: &mut Session, s: &Slide, pending: &mut Vec<Edit>) {
    let other = p.ui.draft_for.as_deref() != Some(&s.id);
    if other {
        p.ui.draft_for = Some(s.id.clone());
        p.ui.name.clone_from(&s.name);
        p.ui.description.clone_from(&s.description);
    }
    // These two come from the file, which may be read only after the slide
    // was selected.
    let read = s.pixel_size.is_some() || !s.channel_names.is_empty();
    if other || (read && !p.ui.draft_read) {
        p.ui.draft_read = read;
        p.ui.pixel_size = s.pixel_size.map_or(String::new(), |[x, y]| {
            if (x - y).abs() < 1e-12 {
                short_number(x)
            } else {
                format!("{}, {}", short_number(x), short_number(y))
            }
        });
        p.ui.channel_names = s.shown_channel_names().join(", ");
    }
    ui.horizontal(|ui| {
        ui.heading("Slide");
        if ui.button("Open").clicked() {
            pending.push(("project.open-slide", json!({ "slide": s.id })));
        }
    });
    let organise = p.check(Action::Organise).err();
    ui.scope(|ui| {
        if let Some(why) = &organise {
            ui.weak(why);
            ui.disable();
        }
        let id = s.id.clone();
        // The fields fit beside their labels, or a narrow panel would push
        // the labels off its other edge.
        let field = (ui.available_width() - 84.0).clamp(80.0, 280.0);
        egui::Grid::new("slide-fields")
            .num_columns(2)
            .max_col_width(field)
            .show(ui, |ui| {
                let l = ui.label("Name");
                let r = ui
                    .add(egui::TextEdit::singleline(&mut p.ui.name).desired_width(field))
                    .labelled_by(l.id);
                if r.lost_focus() && p.ui.name.trim() != s.name && !p.ui.name.trim().is_empty() {
                    pending.push((
                        "project.update-slide",
                        json!({ "slide": id, "name": p.ui.name.trim() }),
                    ));
                }
                ui.end_row();
                ui.label("Path");
                ui.vertical(|ui| {
                    // A server keeps file paths to itself (names can hold
                    // patient details) and sends its own URL instead.
                    if let Some(host) = server_host(&s.uri) {
                        ui.label(RichText::new(format!("On the server ({host})")).small())
                            .on_hover_text("The server keeps the file's path private.");
                    } else {
                        ui.add(egui::Label::new(RichText::new(&s.uri).small()).truncate())
                            .on_hover_text(&s.uri);
                    }
                    if let Some(e) = p.unreadable.get(&s.id) {
                        ui.colored_label(ERROR, RichText::new(format!("Cannot read: {e}")).small());
                    }
                });
                ui.end_row();
                if let Some(r) = &s.reader {
                    ui.label("Reader");
                    ui.label(r);
                    ui.end_row();
                }
                if let Some(sr) = s.series {
                    ui.label("Series");
                    ui.label(sr.to_string());
                    ui.end_row();
                }
                let l = ui.label("Pixel size");
                ui.horizontal(|ui| {
                    let r = ui
                        .add(egui::TextEdit::singleline(&mut p.ui.pixel_size).desired_width(80.0))
                        .labelled_by(l.id);
                    ui.label("µm");
                    if r.lost_focus() {
                        let v: Vec<f64> =
                            p.ui.pixel_size
                                .split([',', ' '])
                                .filter_map(|t| t.trim().parse().ok())
                                .collect();
                        let new = match v.as_slice() {
                            [x] => Some([*x, *x]),
                            [x, y] => Some([*x, *y]),
                            _ => None,
                        };
                        // The field shows rounded values, so leaving it
                        // unchanged must not count as an edit.
                        let same = |a: [f64; 2], b: [f64; 2]| {
                            a.iter()
                                .zip(&b)
                                .all(|(a, b)| (a - b).abs() <= 1e-6 * b.abs().max(1e-9))
                        };
                        if let Some(n) = new
                            && !s.pixel_size.is_some_and(|old| same(n, old))
                        {
                            pending.push((
                                "project.update-slide",
                                json!({ "slide": id, "pixel_size": n }),
                            ));
                        }
                    }
                    if s.pixel_size_overridden
                        && ui
                            .small_button("Reset")
                            .on_hover_text("Use the file's pixel size")
                            .clicked()
                    {
                        pending.push((
                            "project.update-slide",
                            json!({ "slide": id, "pixel_size": null }),
                        ));
                        p.ui.draft_for = None;
                    }
                });
                ui.end_row();
                if !s.channel_names.is_empty() {
                    let l = ui.label("Channels");
                    let r = ui
                        .add(
                            // Every name shows: the field grows with them.
                            egui::TextEdit::multiline(&mut p.ui.channel_names)
                                .desired_rows(1)
                                .return_key(None)
                                .desired_width(field),
                        )
                        .labelled_by(l.id);
                    if r.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        r.surrender_focus();
                    }
                    if r.lost_focus() {
                        let names = split_commas(&p.ui.channel_names);
                        if names != s.shown_channel_names() && names.len() == s.channel_names.len()
                        {
                            pending.push((
                                "project.update-slide",
                                json!({ "slide": id, "channel_names": names }),
                            ));
                        }
                    }
                    ui.end_row();
                }
                ui.label("Added");
                ui.label(format!(
                    "{} by {}",
                    s.details.created_at.get(..10).unwrap_or(""),
                    s.details.created_by
                ));
                ui.end_row();
            });
        let l = ui.label("Description");
        let r = ui
            .add(
                egui::TextEdit::multiline(&mut p.ui.description)
                    .desired_rows(2)
                    .desired_width(f32::INFINITY),
            )
            .labelled_by(l.id);
        if r.lost_focus() && p.ui.description != s.description {
            pending.push((
                "project.update-slide",
                json!({ "slide": id, "description": p.ui.description }),
            ));
        }

        let w = p.words();
        section(ui, w.groups);
        ui.horizontal_wrapped(|ui| {
            if s.datasets.is_empty() {
                ui.weak(w.ungrouped);
            }
            for d in &s.datasets {
                if let Some(ds) = p.datasets.iter().find(|x| &x.id == d)
                    && ui
                        .button(format!("{}  ×", ds.name))
                        .on_hover_text(format!("Remove from this {}", w.group_lc))
                        .clicked()
                {
                    pending.push(("project.unlink", json!({ "dataset": d, "slides": [id] })));
                }
            }
            let others: Vec<_> = p
                .datasets
                .iter()
                .filter(|d| !s.datasets.contains(&d.id))
                .collect();
            if !others.is_empty() {
                ui.menu_button("+", |ui| {
                    for d in others {
                        if ui.button(&d.name).clicked() {
                            pending
                                .push(("project.link", json!({ "dataset": d.id, "slides": [id] })));
                            ui.close();
                        }
                    }
                })
                .response
                .on_hover_text(format!("Add to a {}", w.group_lc))
                .accessible_name(format!("Add to a {}", w.group_lc));
            }
        });
    });

    let annotate = p.check(Action::Annotate).err();
    ui.scope(|ui| {
        if let Some(why) = &annotate {
            ui.add_space(8.0);
            ui.weak(why);
            ui.disable();
        }
        tags_section(ui, p, std::slice::from_ref(&s.id), &s.tags, pending);
        kv_section(ui, p, Some(s), std::slice::from_ref(&s.id), pending);
    });

    if !s.notes.is_empty() {
        section(ui, "Agent notes");
        let t = &s.notes;
        let mut line = format!("{} notes, {} findings", t.notes, t.findings);
        if t.to_review() {
            line = format!("{line}: {}", t.describe());
        }
        if t.live > 0 {
            line.push_str(". An agent is working on it now");
        }
        ui.label(line);
    }

    if !s.annotation_counts.is_empty() {
        section(ui, "Annotations");
        egui::Grid::new("ann-counts").num_columns(2).show(ui, |ui| {
            for (class, n) in &s.annotation_counts {
                ui.label(if class.is_empty() {
                    "Unclassified"
                } else {
                    class
                });
                ui.label(n.to_string());
                ui.end_row();
            }
        });
    }
}

fn tags_section(
    ui: &mut Ui,
    p: &mut Session,
    ids: &[String],
    tags: &[String],
    pending: &mut Vec<Edit>,
) {
    section(ui, "Tags");
    ui.horizontal_wrapped(|ui| {
        for t in tags {
            if ui
                .button(format!("{}  ×", patina_core::review::tag_words(t)))
                .on_hover_text("Remove tag")
                .clicked()
            {
                pending.push(("project.tag", json!({ "slides": list(ids), "remove": [t] })));
            }
        }
        let r = ui
            .add(
                egui::TextEdit::singleline(&mut p.ui.new_tag)
                    .hint_text("Add tag")
                    .desired_width(90.0),
            )
            .accessible_name("Add tag");
        if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            let add = split_commas(&p.ui.new_tag);
            if !add.is_empty() {
                pending.push(("project.tag", json!({ "slides": list(ids), "add": add })));
            }
            p.ui.new_tag.clear();
        }
        let free: Vec<&String> = p
            .tags
            .iter()
            .map(|t| &t.name)
            .filter(|n| !tags.iter().any(|x| x.eq_ignore_ascii_case(n)))
            .collect();
        if !free.is_empty() {
            ui.menu_button("Pick", |ui| {
                for n in free {
                    if ui.button(tag_words(n)).clicked() {
                        pending.push(("project.tag", json!({ "slides": list(ids), "add": [n] })));
                        ui.close();
                    }
                }
            });
        }
    });
}

fn kv_section(
    ui: &mut Ui,
    p: &mut Session,
    slide: Option<&Slide>,
    ids: &[String],
    pending: &mut Vec<Edit>,
) {
    section(ui, "Key-value pairs");
    if let Some(s) = slide {
        if s.metadata.is_empty() {
            ui.weak("None yet");
        }
        let column = ((ui.available_width() - 100.0) / 2.0).max(60.0);
        egui::Grid::new("kv")
            .num_columns(3)
            .max_col_width(column)
            .striped(true)
            .show(ui, |ui| {
                for kv in &s.metadata {
                    // The PHI report is shown in the review panel, a
                    // channel mapping on the channels.
                    if patina_core::project::is_internal_key(&kv.key) {
                        continue;
                    }
                    ui.add(egui::Label::new(&kv.key).truncate());
                    // What the check found is not where the slide stands
                    // once someone signed it off: say it as the list does.
                    let value = if kv.source == patina_core::project::SOURCE_PHI
                        && kv.key == patina_core::project::KEY_PHI_CHECK
                    {
                        PhiStanding::of(s, None).label()
                    } else {
                        &kv.value
                    };
                    ui.add(egui::Label::new(value).truncate());
                    ui.horizontal(|ui| {
                        // A method's name can be long, and the whole panel
                        // would grow with it.
                        ui.set_max_width(68.0);
                        let from = RichText::new(&kv.source).small().weak();
                        let button = egui::vec2(44.0, ui.spacing().interact_size.y);
                        ui.add_sized(button, egui::Label::new(from).truncate());
                        // What the slide reader found (width, levels...)
                        // is a fact about the file: it comes back on the
                        // next read, so it has no remove button.
                        if kv.source != patina_core::SOURCE_READER
                            && ui
                                .small_button("×")
                                .on_hover_text("Remove")
                                .accessible_name(format!("Remove {}", kv.key))
                                .clicked()
                        {
                            pending.push((
                            "project.remove-metadata",
                            json!({ "slides": list(ids), "keys": [kv.key], "source": kv.source }),
                        ));
                        }
                    });
                    ui.end_row();
                }
            });
    }
    ui.horizontal(|ui| {
        ui.add(
            egui::TextEdit::singleline(&mut p.ui.new_key)
                .hint_text("Key")
                .desired_width(80.0),
        )
        .accessible_name("Key");
        ui.add(
            egui::TextEdit::singleline(&mut p.ui.new_value)
                .hint_text("Value")
                .desired_width(90.0),
        )
        .accessible_name("Value");
        if ui.button("Add").clicked() && !p.ui.new_key.trim().is_empty() {
            let mut pairs = serde_json::Map::new();
            pairs.insert(
                p.ui.new_key.trim().to_owned(),
                Value::String(p.ui.new_value.clone()),
            );
            pending.push((
                "project.set-metadata",
                json!({ "slides": list(ids), "pairs": pairs }),
            ));
            p.ui.new_key.clear();
            p.ui.new_value.clear();
        }
    });
}

fn many_details(ui: &mut Ui, p: &mut Session, n: usize, pending: &mut Vec<Edit>) {
    ui.heading(format!("{n} slides selected"));
    let ids = p.selection.clone();
    // Tags any selected slide has.
    let mut tags: Vec<String> = Vec::new();
    for id in &ids {
        if let Some(s) = p.slide(id) {
            for t in &s.tags {
                if !tags.contains(t) {
                    tags.push(t.clone());
                }
            }
        }
    }
    let annotate = p.check(Action::Annotate).err();
    ui.scope(|ui| {
        if let Some(why) = &annotate {
            ui.add_space(8.0);
            ui.weak(why);
            ui.disable();
        }
        tags_section(ui, p, &ids, &tags, pending);
        kv_section(ui, p, None, &ids, pending);
    });
    if let Err(why) = p.check(Action::Organise) {
        ui.add_space(8.0);
        ui.weak(why);
        ui.disable();
    }
    section(ui, p.words().groups);
    ui.horizontal_wrapped(|ui| {
        let ds = p.datasets.clone();
        ui.menu_button(format!("Add to {}", p.words().group_lc), |ui| {
            for d in &ds {
                if ui.button(&d.name).clicked() {
                    pending.push((
                        "project.link",
                        json!({ "dataset": d.id, "slides": list(&ids) }),
                    ));
                    ui.close();
                }
            }
        });
        ui.menu_button(format!("Move to {}", p.words().group_lc), |ui| {
            for d in &ds {
                if ui.button(&d.name).clicked() {
                    pending.push((
                        "project.move",
                        json!({ "dataset": d.id, "slides": list(&ids) }),
                    ));
                    ui.close();
                }
            }
        });
    });
    section(ui, "Display settings");
    ui.horizontal(|ui| {
        if ui
            .add_enabled(
                p.display_clipboard.is_some(),
                egui::Button::new("Paste to all"),
            )
            .clicked()
        {
            pending.push(("project.paste-display", json!({ "slides": list(&ids) })));
        }
        if ui.button("Reset all").clicked() {
            pending.push(("project.reset-display", json!({ "slides": list(&ids) })));
        }
    });
    ui.add_space(8.0);
    if ui
        .button(format!("Remove from {}…", p.words().container))
        .clicked()
    {
        p.ui.confirm_remove = Some(ids);
    }
}

/// Deleting a tag or a dataset touches many slides at once, so ask, and say
/// how many.
fn confirm_delete(ctx: &egui::Context, p: &mut Session, pending: &mut Vec<Edit>) {
    let Some(what) = p.ui.confirm_delete.clone() else {
        return;
    };
    let w = p.words();
    let count = |n: usize| format!("{n} slide{}", if n == 1 { "" } else { "s" });
    let (kind, name, effect, edit) = match what {
        ConfirmDelete::Tag { name, slides } => (
            "tag",
            name.clone(),
            format!("It comes off {}. The slides stay.", count(slides)),
            ("project.delete-tag", json!({ "tag": name })),
        ),
        ConfirmDelete::Dataset { id, name, slides } => (
            w.group_lc,
            name,
            format!(
                "It holds {}. They stay; those in no other {} move to {}.",
                count(slides),
                w.group_lc,
                w.ungrouped
            ),
            ("project.delete-dataset", json!({ "dataset": id })),
        ),
    };
    let mut close = crate::dialog::escape(ctx);
    crate::dialog::window(format!("Delete the {kind} \"{name}\"?"), ctx)
        .resizable(false)
        .show(ctx, |ui| {
            ui.label(effect);
            ui.label("You can put it back from the trash.");
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui
                    .add(crate::theme::primary_button(format!("Delete the {kind}")))
                    .clicked()
                {
                    pending.push(edit);
                    close = true;
                }
                if ui.button("Cancel").clicked() {
                    close = true;
                }
            });
        });
    if close {
        p.ui.confirm_delete = None;
    }
}

/// The add-slides, CSV preview, relink, remove, delete and trash dialogs.
pub fn dialogs(ctx: &egui::Context, p: &mut Session, pending: &mut Vec<Edit>) {
    confirm_delete(ctx, p, pending);
    trash_window(ctx, p, pending);
    let w = p.words();
    if let Some(d) = &mut p.ui.add_dialog {
        let mut close = crate::dialog::escape(ctx);
        crate::dialog::window(match d.paths.len() {
            1 => "Add 1 slide".to_owned(),
            n => format!("Add {n} slides"),
        }, ctx)
            .resizable(false)
            .show(ctx, |ui| {
                for path in d.paths.iter().take(6) {
                    ui.label(RichText::new(path).small());
                }
                if d.paths.len() > 6 {
                    ui.weak(format!("and {} more", d.paths.len() - 6));
                }
                if let Some(left) = crate::project::scans_left_out(d.scan_files) {
                    ui.label(left);
                }
                ui.add_space(6.0);
                egui::Grid::new("add-fields").num_columns(2).show(ui, |ui| {
                    ui.label(w.group);
                    let current = p
                        .datasets
                        .iter()
                        .find(|x| x.id == d.dataset)
                        .map_or(format!("None ({})", w.ungrouped), |x| x.name.clone());
                    egui::ComboBox::from_id_salt("add-dataset")
                        .selected_text(current)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(
                                &mut d.dataset,
                                String::new(),
                                format!("None ({})", w.ungrouped),
                            );
                            for x in &p.datasets {
                                ui.selectable_value(&mut d.dataset, x.id.clone(), &x.name);
                            }
                        }).response.accessible_name(w.group);
                    ui.end_row();
                    let l = ui.label(format!("or new {}", w.group_lc));
                    ui.text_edit_singleline(&mut d.new_dataset).labelled_by(l.id);
                    ui.end_row();
                    let l = ui.label("Tags");
                    ui.add(egui::TextEdit::singleline(&mut d.tags).hint_text("comma separated")).labelled_by(l.id);
                    ui.end_row();
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add(crate::theme::primary_button("Add")).clicked() {
                        let dataset = if d.new_dataset.trim().is_empty() {
                            d.dataset.clone()
                        } else {
                            d.new_dataset.trim().to_owned()
                        };
                        pending.push((
                            "project.add-slides",
                            json!({ "paths": list(&d.paths), "dataset": dataset, "tags": split_commas(&d.tags) }),
                        ));
                        close = true;
                    }
                    if ui.button("Cancel").clicked() {
                        close = true;
                    }
                });
            });
        if close {
            p.ui.add_dialog = None;
        }
    }

    if let Some(d) = &mut p.ui.csv_dialog {
        d.refresh = false;
        let mut close = crate::dialog::escape(ctx);
        crate::dialog::window("Import metadata from CSV", ctx)
            .default_width(420.0)
            .show(ctx, |ui| {
                ui.label(RichText::new(&d.path).small());
                match &d.plan {
                    Err(e) => {
                        ui.colored_label(ERROR, e);
                    }
                    Ok(plan) => {
                        ui.horizontal(|ui| {
                            ui.label("Slides are named in column");
                            let current = plan["match_column"].as_str().unwrap_or("").to_owned();
                            egui::ComboBox::from_id_salt("csv-column")
                                .selected_text(&current)
                                .show_ui(ui, |ui| {
                                    for h in &d.headers {
                                        if ui.selectable_label(*h == current, h).clicked() {
                                            d.column = Some(h.clone());
                                            d.refresh = true;
                                        }
                                    }
                                })
                                .response
                                .accessible_name("Slides are named in column");
                            ui.weak(format!("(by {})", plan["match_by"].as_str().unwrap_or("")));
                        });
                        let matched = plan["matched"].as_array().map_or(0, Vec::len);
                        let rows = plan["unmatched_rows"]
                            .as_array()
                            .cloned()
                            .unwrap_or_default();
                        let slides = plan["unmatched_slides"].as_array().map_or(0, Vec::len);
                        let keys: Vec<&str> = plan["keys"]
                            .as_array()
                            .map(|a| a.iter().filter_map(Value::as_str).collect())
                            .unwrap_or_default();
                        ui.label(format!(
                            "{matched} rows match a slide; {} keys: {}",
                            keys.len(),
                            keys.join(", ")
                        ));
                        if !rows.is_empty() {
                            let names: Vec<&str> =
                                rows.iter().take(8).filter_map(Value::as_str).collect();
                            ui.colored_label(
                                ERROR,
                                format!("{} rows match no slide: {}", rows.len(), names.join(", ")),
                            );
                        }
                        if slides > 0 {
                            ui.weak(format!("{slides} slides have no row"));
                        }
                        ui.weak(format!(
                            "Pairs are saved under {}, replacing an earlier import of this file.",
                            plan["source"].as_str().unwrap_or("")
                        ));
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let ok = d
                        .plan
                        .as_ref()
                        .is_ok_and(|p| p["matched"].as_array().is_some_and(|m| !m.is_empty()));
                    if ui
                        .add_enabled(ok, crate::theme::primary_button("Import"))
                        .clicked()
                    {
                        let mut args = json!({ "path": d.path });
                        if let Some(c) = &d.column {
                            args["column"] = c.clone().into();
                        }
                        pending.push(("project.import-csv", args));
                        close = true;
                    }
                    if ui.button("Cancel").clicked() {
                        close = true;
                    }
                });
            });
        if close {
            p.ui.csv_dialog = None;
        }
    }

    if let Some((from, to)) = &mut p.ui.relink_dialog {
        let mut close = crate::dialog::escape(ctx);
        crate::dialog::window("Relink moved slides", ctx).show(ctx, |ui| {
            let l = ui.label("Slides whose path starts with");
            ui.add(egui::TextEdit::singleline(from).desired_width(360.0))
                .labelled_by(l.id);
            let l = ui.label("now live under");
            ui.add(egui::TextEdit::singleline(to).desired_width(360.0))
                .labelled_by(l.id);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add(crate::theme::primary_button("Relink")).clicked() {
                    pending.push(("project.relink", json!({ "from": from, "to": to })));
                    close = true;
                }
                if ui.button("Cancel").clicked() {
                    close = true;
                }
            });
        });
        if close {
            p.ui.relink_dialog = None;
            // Try reading the relinked slides again.
            p.unreadable.clear();
        }
    }

    if let Some(ids) = &p.ui.confirm_remove {
        let mut close = crate::dialog::escape(ctx);
        let w = p.words();
        crate::dialog::window(format!("Remove from {}", w.container), ctx)
            .resizable(false)
            .show(ctx, |ui| {
                ui.label(format!(
                    "Remove {} slide{} from the {}?",
                    ids.len(),
                    if ids.len() == 1 { "" } else { "s" },
                    w.container
                ));
                ui.weak(if p.library_view {
                    "The slide files are not touched. The slides leave every project. You can put them back, with their annotations, from the library trash."
                } else if p.in_library {
                    "The slide files are not touched, and the slides stay in the library with their annotations. You can put them back from the trash."
                } else {
                    "The slide files are not touched. You can put the slides back, with their annotations, from the project trash."
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add(crate::theme::primary_button("Remove")).clicked() {
                        pending.push(("project.remove-slides", json!({ "slides": list(ids) })));
                        close = true;
                    }
                    if ui.button("Cancel").clicked() {
                        close = true;
                    }
                });
            });
        if close {
            p.ui.confirm_remove = None;
        }
    }
}

/// "Deleted if unused after 30 Dec" for a personal project's `expires_at`.
pub fn expires_note(at: &str) -> String {
    let day = at.get(..10).unwrap_or(at);
    let shown = day
        .split('-')
        .collect::<Vec<_>>()
        .get(1..3)
        .and_then(|md| {
            let month = md[0].parse::<usize>().ok()?;
            const M: [&str; 12] = [
                "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
            ];
            Some(format!(
                "{} {}",
                md[1].trim_start_matches('0'),
                M.get(month.checked_sub(1)?)?
            ))
        })
        .unwrap_or_else(|| day.to_owned());
    format!("Deleted if unused after {shown}")
}

#[cfg(test)]
mod tests {
    #[test]
    fn expiry_reads_as_a_day() {
        assert_eq!(
            super::expires_note("2026-12-30T08:00:00Z"),
            "Deleted if unused after 30 Dec"
        );
        assert_eq!(super::expires_note("soon"), "Deleted if unused after soon");
    }
}

/// A measurement as people write it: at most 6 significant digits, so a
/// pixel size stored as single precision (0.6499999761581421) reads 0.65.
pub fn short_number(v: f64) -> String {
    if v == 0.0 || !v.is_finite() {
        return format!("{v}");
    }
    let digits = (5 - v.abs().log10().floor() as i32).clamp(0, 12) as usize;
    let s = format!("{v:.digits$}");
    if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.').to_owned()
    } else {
        s
    }
}

/// The host of a slide URI that points at a Patina server's API, such as
/// `http://127.0.0.1:7272/api/v1/projects/P/slides/S` or `.../api/v1/images/I`;
/// `None` otherwise.
fn server_host(uri: &str) -> Option<&str> {
    let rest = uri
        .strip_prefix("https://")
        .or_else(|| uri.strip_prefix("http://"))?;
    let (host, path) = rest.split_once('/')?;
    (path.starts_with("api/v1/projects/") || path.starts_with("api/v1/images/")).then_some(host)
}

#[cfg(test)]
mod path_tests {
    #[test]
    fn server_slides_show_the_host_not_the_api_url() {
        assert_eq!(
            super::server_host("http://127.0.0.1:7272/api/v1/projects/p/slides/3"),
            Some("127.0.0.1:7272")
        );
        assert_eq!(
            super::server_host("http://127.0.0.1:7272/api/v1/images/0a1b2c"),
            Some("127.0.0.1:7272")
        );
        assert_eq!(super::server_host("/Users/me/slide.svs"), None);
        assert_eq!(super::server_host("http://host/slides/demo"), None);
    }

    #[test]
    fn a_signed_off_copy_is_not_chipped_as_suspect() {
        let kv = |(source, key, value): (&str, &str, &str)| patina_core::project::KeyValue {
            key: key.into(),
            value: value.into(),
            source: source.into(),
        };
        let chip = |pairs: Vec<(&str, &str, &str)>| {
            let slide = super::Slide {
                metadata: pairs.into_iter().map(kv).collect(),
                ..Default::default()
            };
            super::phi_badge(&slide).map(|b| b.0)
        };
        let flagged = ("phi", "PHI check", "flagged");
        let clean = ("phi", "PHI check", "no_findings");
        let signed = ("review", "review.outcome", "deidentified");
        let copy = ("review", "review.copy_profile", "default");
        let original = ("review", "review.copy_slide", "9");
        assert_eq!(chip(vec![flagged]), Some("PHI?"));
        assert_eq!(chip(vec![flagged, signed, copy]), Some("de-identified"));
        assert_eq!(chip(vec![clean, original]), Some("original"));
        assert_eq!(chip(vec![clean]), Some("checked"));
        assert_eq!(chip(vec![]), None);
    }

    #[test]
    fn numbers_drop_single_precision_noise() {
        assert_eq!(super::short_number(0.6499999761581421), "0.65");
        assert_eq!(super::short_number(0.2527), "0.2527");
        assert_eq!(super::short_number(1250.0), "1250");
        assert_eq!(super::short_number(0.000123456789), "0.000123457");
    }
}

/// Where the start screen keeps a server's "New project name" between
/// frames; cleared once the project is made.
pub fn new_project_name_id(server: &str) -> egui::Id {
    egui::Id::unique(("new-server-project", server))
}
