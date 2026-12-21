//! The project browser, laid out like OMERO.web: a tree of datasets,
//! Unsorted and tags on the left; a thumbnail grid or list with stackable
//! filters in the centre; the selection's details on the right.
//!
//! Filters, sorting and selection are view state and change directly.
//! Everything that changes the project is queued as a registry command, so
//! it is logged and an agent could do the same.

use egui::{Color32, RichText, Sense, Ui};
use patina_api::{Value, json};
use patina_core::project::{KvCondition, Op, Scope, Slide};

use crate::annotate::Edit;
use crate::project::Session;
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
        filter_bar(ui, p);
        ui.separator();
        if p.slides.is_empty() {
            ui.add_space(40.0);
            ui.vertical_centered(|ui| {
                ui.label(format!("This {} has no slides yet.", p.words().container));
                ui.label("Drop slide files or folders here, or use File > Add slides….");
                let why = p.check(Action::Organise).err();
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

fn tree_row(ui: &mut Ui, selected: bool, text: String) -> egui::Response {
    ui.selectable_label(selected, text)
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
                .on_disabled_hover_text(why.unwrap_or_default())
                .clicked()
            {
                p.ui.new_dataset = format!("New {}", w.group_lc);
            }
        });
    });
    if !p.ui.new_dataset.is_empty() {
        let r = ui.add(
            egui::TextEdit::singleline(&mut p.ui.new_dataset)
                .hint_text(format!("{} name", w.group)),
        );
        if r.lost_focus() {
            if ui.input(|i| i.key_pressed(egui::Key::Enter)) && !p.ui.new_dataset.trim().is_empty()
            {
                let mut args = json!({ "name": p.ui.new_dataset.trim() });
                if !p.selection.is_empty() {
                    args["slides"] = list(&p.selection);
                }
                pending.push(("project.create-dataset", args));
            }
            p.ui.new_dataset.clear();
        }
    }
    let datasets = p.datasets.clone();
    let organise = p.check(Action::Organise).err();
    for d in &datasets {
        if let Some((id, draft)) = &mut p.ui.renaming
            && *id == d.id
        {
            let r = ui.text_edit_singleline(draft);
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
                .button(format!("Delete {} (slides stay)", w.group_lc))
                .on_hover_text(format!(
                    "Slides in no other {} move to {}",
                    w.group_lc, w.ungrouped
                ))
                .clicked()
            {
                pending.push(("project.delete-dataset", json!({ "dataset": d.id })));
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
                tree_row(ui, selected, format!("{} ({})", t.name, t.slide_count))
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
            if ui.button("Delete tag").clicked() {
                pending.push(("project.delete-tag", json!({ "tag": t.name })));
                ui.close();
            }
        });
    }
    if let Some(s) = new_scope {
        p.query.filter.scope = s;
        p.apply_query();
    }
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
                    if ui.button(t).clicked() {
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
                .on_hover_text("Thumbnail size");
        }
        ui.weak(format!("{} of {}", p.visible.len(), p.slides.len()));
    });
    // The stacked conditions, one chip each.
    let mut remove_tag = None;
    let mut remove_cond = None;
    if !p.query.filter.tags.is_empty() || !p.query.filter.metadata.is_empty() {
        ui.horizontal_wrapped(|ui| {
            for (i, t) in p.query.filter.tags.iter().enumerate() {
                if ui.button(format!("tag: {t}  ×")).clicked() {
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
                        });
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
                        });
                    if c.op != Op::Exists
                        && ui
                            .add(egui::TextEdit::singleline(&mut c.value).desired_width(70.0))
                            .changed()
                    {
                        changed = true;
                    }
                    if ui.small_button("×").clicked() {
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
        p.ui.confirm_remove = Some(p.selection.clone());
        ui.close();
    }
}

fn slide_grid(ui: &mut Ui, p: &mut Session, pending: &mut Vec<Edit>) {
    let size = p.ui.thumb_size;
    let gap = 10.0;
    let card = egui::vec2(size, size + 22.0);
    let cols = (((ui.available_width() + gap) / (card.x + gap)).floor() as usize).max(1);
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

fn paint_card(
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
    if let Some((text, fill, ink)) = phi_badge(slide) {
        let font = egui::FontId::proportional(10.0);
        let galley = ui.fonts_mut(|f| f.layout_no_wrap(text.to_owned(), font, ink));
        let chip = egui::Rect::from_min_size(
            img_rect.left_top() + egui::vec2(5.0, 4.0),
            galley.size() + egui::vec2(8.0, 2.0),
        );
        let painter = ui.painter();
        painter.rect_filled(chip, 3.0, fill);
        painter.galley(chip.min + egui::vec2(4.0, 1.0), galley, ink);
    }
    let painter = ui.painter();
    let text_rect =
        egui::Rect::from_min_max(egui::pos2(rect.min.x, img_rect.max.y + 3.0), rect.max);
    // One line, shortened in the middle so the extension and the end of
    // the name (often a cycle or region number) stay visible; the full
    // name is on hover.
    let font = egui::FontId::proportional(12.0);
    let colour = if selected {
        visuals.strong_text_color()
    } else {
        visuals.text_color()
    };
    let name = elide_middle(&slide.name, text_rect.width(), |t| {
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

/// `text` shortened with an ellipsis in the middle until `width(text)`
/// fits in `max`.
fn elide_middle(text: &str, max: f32, width: impl Fn(&str) -> f32) -> String {
    if width(text) <= max {
        return text.to_owned();
    }
    let chars: Vec<char> = text.chars().collect();
    let mut keep = chars.len();
    while keep > 2 {
        keep -= 1;
        // The end gets the extra character: it holds the extension.
        let head = keep / 2;
        let tail = keep - head;
        let t: String = chars[..head]
            .iter()
            .chain(['…'].iter())
            .chain(chars[chars.len() - tail..].iter())
            .collect();
        if width(&t) <= max {
            return t;
        }
    }
    "…".to_owned()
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

/// The metadata columns of the list view: the reader's keys first, in a
/// sensible order, then the rest alphabetically, at most eight.
/// The PHI check's badge for a slide: text, fill and text colour.
fn phi_badge(slide: &Slide) -> Option<(&'static str, Color32, Color32)> {
    match phi_status(slide)? {
        "flagged" => Some(("PHI?", crate::theme::tokens::WARNING, Color32::BLACK)),
        "no_findings" => Some((
            "checked",
            Color32::from_black_alpha(140),
            crate::theme::tokens::TEXT_SECONDARY,
        )),
        _ => None,
    }
}

/// The slide's PHI check result, if it was checked.
fn phi_status(slide: &Slide) -> Option<&str> {
    slide
        .metadata
        .iter()
        .find(|kv| kv.source == patina_core::SOURCE_PHI && kv.key == patina_core::KEY_PHI_CHECK)
        .map(|kv| kv.value.as_str())
}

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

fn slide_list(ui: &mut Ui, p: &mut Session, pending: &mut Vec<Edit>) {
    let keys = list_keys(p);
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
            .num_columns(3 + keys.len())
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
                    ui.label(slide.tags.join(", "));
                    match phi_status(&slide) {
                        Some("flagged") => {
                            ui.colored_label(crate::theme::tokens::WARNING, "flagged");
                        }
                        Some("no_findings") => {
                            ui.label("no findings");
                        }
                        Some(other) => {
                            ui.label(other);
                        }
                        None => {
                            ui.weak("not checked");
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
        let why = p.check(action).err();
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
        // The library does PHI review without a run, so there is nothing
        // to set up until other (experimental) templates are offered.
        let can_set_up = patina_core::workflow::offered()
            .iter()
            .any(|t| t.runnable() && t.id != patina_core::workflow::PHI_REVIEW);
        ui.horizontal(|ui| {
            if can_set_up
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
    if p.ui.draft_for.as_deref() != Some(&s.id) {
        p.ui.draft_for = Some(s.id.clone());
        p.ui.name.clone_from(&s.name);
        p.ui.description.clone_from(&s.description);
        p.ui.pixel_size = s.pixel_size.map_or(String::new(), |[x, y]| {
            if (x - y).abs() < 1e-12 {
                short_number(x)
            } else {
                format!("{}, {}", short_number(x), short_number(y))
            }
        });
        p.ui.channel_names = s.channel_names.join(", ");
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
        egui::Grid::new("slide-fields")
            .num_columns(2)
            .show(ui, |ui| {
                ui.label("Name");
                let r = ui.text_edit_singleline(&mut p.ui.name);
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
                ui.label("Pixel size");
                ui.horizontal(|ui| {
                    let r = ui
                        .add(egui::TextEdit::singleline(&mut p.ui.pixel_size).desired_width(80.0));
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
                    ui.label("Channels");
                    let r = ui.text_edit_singleline(&mut p.ui.channel_names);
                    if r.lost_focus() {
                        let names = split_commas(&p.ui.channel_names);
                        if names != s.channel_names && names.len() == s.channel_names.len() {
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
        ui.label("Description");
        let r = ui.add(
            egui::TextEdit::multiline(&mut p.ui.description)
                .desired_rows(2)
                .desired_width(f32::INFINITY),
        );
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
                });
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
                .button(format!("{t}  ×"))
                .on_hover_text("Remove tag")
                .clicked()
            {
                pending.push(("project.tag", json!({ "slides": list(ids), "remove": [t] })));
            }
        }
        let r = ui.add(
            egui::TextEdit::singleline(&mut p.ui.new_tag)
                .hint_text("Add tag")
                .desired_width(90.0),
        );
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
                    if ui.button(n).clicked() {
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
        egui::Grid::new("kv")
            .num_columns(3)
            .striped(true)
            .show(ui, |ui| {
                for kv in &s.metadata {
                    // The whole PHI report is shown in the review panel.
                    if kv.key == patina_core::KEY_PHI_REPORT {
                        continue;
                    }
                    ui.label(&kv.key);
                    ui.label(&kv.value);
                    ui.horizontal(|ui| {
                        ui.weak(RichText::new(&kv.source).small());
                        // What the slide reader found (width, levels...)
                        // is a fact about the file: it comes back on the
                        // next read, so it has no remove button.
                        if kv.source != patina_core::SOURCE_READER
                            && ui.small_button("×").on_hover_text("Remove").clicked()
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
        );
        ui.add(
            egui::TextEdit::singleline(&mut p.ui.new_value)
                .hint_text("Value")
                .desired_width(90.0),
        );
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

/// The add-slides, CSV preview, relink and remove dialogs.
pub fn dialogs(ctx: &egui::Context, p: &mut Session, pending: &mut Vec<Edit>) {
    let w = p.words();
    if let Some(d) = &mut p.ui.add_dialog {
        let mut close = crate::dialog::escape(ctx);
        crate::dialog::window(format!("Add {} slides", d.paths.len()), ctx)
            .resizable(false)
            .show(ctx, |ui| {
                for path in d.paths.iter().take(6) {
                    ui.label(RichText::new(path).small());
                }
                if d.paths.len() > 6 {
                    ui.weak(format!("and {} more", d.paths.len() - 6));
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
                        });
                    ui.end_row();
                    ui.label(format!("or new {}", w.group_lc));
                    ui.text_edit_singleline(&mut d.new_dataset);
                    ui.end_row();
                    ui.label("Tags");
                    ui.add(egui::TextEdit::singleline(&mut d.tags).hint_text("comma separated"));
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
                                });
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
            ui.label("Slides whose path starts with");
            ui.add(egui::TextEdit::singleline(from).desired_width(360.0));
            ui.label("now live under");
            ui.add(egui::TextEdit::singleline(to).desired_width(360.0));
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
                    "The slide files are not touched. The slides leave every project, and their annotations go to the library trash."
                } else if p.in_library {
                    "The slide files are not touched, and the slides stay in the library with their annotations."
                } else {
                    "The slide files are not touched. Annotations go to the project trash."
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

/// What shows with nothing open: ways in, then the library's projects and
/// recent slides side by side.
pub fn start_screen(
    ui: &mut Ui,
    library: Option<&crate::project::Library>,
    recent_slides: &[String],
    open: Option<&str>,
    pending: &mut Vec<Edit>,
) {
    let projects = library.map_or(&[][..], |l| l.projects.as_slice());
    let any = !projects.is_empty() || !recent_slides.is_empty();
    // Sit a little above the middle when there is nothing to list.
    ui.add_space(if any {
        48.0
    } else {
        (ui.available_height() * 0.28).max(48.0)
    });
    ui.vertical_centered(|ui| {
        ui.label(RichText::new("Patina").size(28.0).strong());
        ui.add_space(2.0);
        ui.weak("Open a slide, drop one here, or start a project.");
        ui.add_space(18.0);
        // Home over an open slide: the way back to it comes first.
        if let Some(name) = open {
            if ui
                .add(crate::theme::primary_button(format!(
                    "Continue with {name}"
                )))
                .on_hover_text("Back to the open slide (⌘3)")
                .clicked()
            {
                pending.push(("go.viewer", json!({})));
            }
            ui.add_space(12.0);
        }
        let mut buttons = vec![("Try the demo slide", "file.demo")];
        if library.is_some() {
            buttons.push(("Slide library", "library.open"));
        }
        buttons.push(("New project…", "project.new"));
        buttons.push(("Open project file…", "project.open"));
        ui.horizontal(|ui| {
            // Centre the row of buttons.
            let width = if library.is_some() { 640.0 } else { 540.0 };
            ui.add_space(((ui.available_width() - width) / 2.0).max(0.0));
            if ui
                .add(crate::theme::primary_button("Open a slide…"))
                .clicked()
            {
                pending.push(("file.open", json!({})));
            }
            for (label, id) in buttons {
                if ui.button(label).clicked() {
                    pending.push((id, json!({})));
                }
            }
        });
        if let Some(lib) = library {
            ui.add_space(8.0);
            ui.weak(format!(
                "The library holds {} slide{}.",
                lib.slides,
                if lib.slides == 1 { "" } else { "s" }
            ));
        }
    });
    if let Some(lib) = library
        && !lib.work.items.is_empty()
    {
        ui.add_space(28.0);
        let width = 760.0_f32.min(ui.available_width() - 32.0);
        ui.horizontal_top(|ui| {
            ui.add_space(((ui.available_width() - width) / 2.0).max(0.0));
            ui.vertical(|ui| {
                ui.set_width(width);
                crate::work_ui::my_work(ui, &lib.work, None, pending);
            });
        });
    }
    if !any {
        return;
    }
    ui.add_space(28.0);
    let col = 320.0;
    let gap = 32.0;
    let both = !projects.is_empty() && !recent_slides.is_empty();
    let total = if both { 2.0 * col + gap } else { col };
    ui.horizontal_top(|ui| {
        ui.add_space(((ui.available_width() - total) / 2.0).max(0.0));
        if !projects.is_empty() {
            ui.vertical(|ui| {
                ui.set_width(col);
                ui.strong("Projects");
                ui.add_space(4.0);
                for p in projects.iter().take(10) {
                    let mut line =
                        format!("{} slide{}", p.slides, if p.slides == 1 { "" } else { "s" });
                    if p.datasets > 0 {
                        line += &format!(
                            ", {} dataset{}",
                            p.datasets,
                            if p.datasets == 1 { "" } else { "s" }
                        );
                    }
                    if let Some(at) = p.opened_at.as_deref().and_then(|t| t.get(..10)) {
                        line += &format!(" · opened {at}");
                    }
                    recent_entry(ui, &p.name, &line, &p.name, true, || {
                        pending.push(("project.open", json!({ "path": p.id })));
                    });
                }
                if projects.len() > 10 {
                    ui.weak(format!("{} more in the library", projects.len() - 10));
                }
            });
        }
        if both {
            ui.add_space(gap);
        }
        if !recent_slides.is_empty() {
            ui.vertical(|ui| {
                ui.set_width(col);
                ui.strong("Recent slides");
                ui.add_space(4.0);
                for path in recent_slides {
                    let p = std::path::Path::new(path);
                    let name = p
                        .file_name()
                        .map_or_else(|| path.clone(), |n| n.to_string_lossy().into_owned());
                    let there = p.exists() || crate::project::is_stream_url(path);
                    recent_entry(ui, &name, path, path, there, || {
                        pending.push(("file.open-path", json!({ "target": path })));
                    });
                }
            });
        }
    });
}

/// One start-screen item: its name as a link-like button, a detail line
/// (a path, or a project's size) underneath.
fn recent_entry(
    ui: &mut Ui,
    name: &str,
    detail: &str,
    hover: &str,
    exists: bool,
    open: impl FnOnce(),
) {
    let r = ui
        .add_enabled(exists, egui::Button::new(name).frame(false))
        .on_hover_text(hover)
        .on_disabled_hover_text(format!("{hover} (not found)"));
    if r.clicked() {
        open();
    }
    ui.add(egui::Label::new(RichText::new(detail).small().weak()).truncate());
    ui.add_space(6.0);
}

/// The list of sources on the start screen: this computer, then each
/// server. Returns `Some(choice)` when one is clicked (`None` inside is
/// this computer).
pub fn sources(
    ui: &mut Ui,
    servers: &crate::servers::Servers,
    current: Option<&str>,
    pending: &mut Vec<Edit>,
) -> Option<Option<String>> {
    let mut choice = None;
    ui.add_space(8.0);
    ui.strong("Sources");
    ui.add_space(4.0);
    if tree_row(ui, current.is_none(), "This computer".into()).clicked() {
        choice = Some(None);
    }
    for s in &servers.entries {
        let selected = current == Some(s.url.as_str());
        let mut text = s.label();
        if s.local {
            text.push_str(" (local server)");
        }
        let r = tree_row(ui, selected, text).on_hover_text(&s.url);
        if r.clicked() {
            choice = Some(Some(s.url.clone()));
        }
        ui.horizontal(|ui| {
            ui.add_space(12.0);
            if let Some(w) = &s.waiting {
                ui.spinner();
                waiting_note(ui, w);
            } else if s.connecting() {
                ui.spinner();
                ui.weak("Connecting…");
            } else if let Some(t) = &s.terms {
                ui.weak(RichText::new(format!("{} to accept", t.title)).small());
            } else if let Some(e) = &s.error {
                ui.colored_label(crate::theme::tokens::ERROR, RichText::new(e).small());
            } else if s.store.as_ref().is_some_and(|st| st.is_anonymous()) {
                ui.weak(RichText::new("View-only site").small());
            } else if s.store.is_some() {
                ui.weak(RichText::new(format!("Signed in as {}", s.login)).small());
            } else {
                ui.weak(RichText::new("Not signed in").small());
            }
        });
    }
    ui.add_space(8.0);
    if ui.button("Sign in to a server…").clicked() {
        pending.push(("server.sign-in", json!({})));
    }
    choice
}

/// What a single sign-on in progress needs from the person.
fn waiting_note(ui: &mut Ui, w: &crate::servers::Waiting) {
    use crate::servers::Waiting;
    ui.vertical(|ui| match w {
        Waiting::Browser { url } => {
            ui.weak(RichText::new("Finish signing in in your browser").small());
            ui.hyperlink_to(RichText::new("Open the sign-in page again").small(), url);
        }
        Waiting::Device {
            code,
            uri,
            complete,
        } => {
            ui.label(RichText::new(format!("Open {uri} and type")).small());
            ui.label(RichText::new(code).monospace().strong());
            ui.hyperlink_to(RichText::new("Open it here").small(), complete);
        }
    });
}

/// The parts of the server's Home page (`/home`) that the projects list
/// below doesn't show: the slide to continue with, recent slides and
/// reader studies. The same model as the web page, so the app's Home and
/// the server's say the same.
fn server_home(
    ui: &mut Ui,
    server: &str,
    home: &patina_core::home::HomeSummary,
    pending: &mut Vec<Edit>,
) {
    let open = |pending: &mut Vec<Edit>, r: &patina_core::home::RecentSlide| {
        pending.push((
            "server.open-project",
            json!({ "server": server, "project": r.project }),
        ));
        pending.push(("project.open-slide", json!({ "slide": r.slide })));
    };
    if let Some(c) = &home.continue_with {
        let b = ui
            .add(crate::theme::primary_button(format!(
                "Continue with {}",
                c.slide_name
            )))
            .on_hover_text(format!(
                "{} · last opened {}",
                c.project_name,
                c.at.get(..10).unwrap_or("")
            ));
        if b.clicked() {
            open(pending, c);
        }
        ui.add_space(8.0);
    }
    let recent: Vec<_> = home
        .recent
        .iter()
        .filter(|r| home.continue_with.as_ref() != Some(*r))
        .take(5)
        .collect();
    if !recent.is_empty() {
        ui.strong("Recent slides");
        for r in recent {
            ui.horizontal(|ui| {
                if ui.link(&r.slide_name).clicked() {
                    open(pending, r);
                }
                ui.weak(&r.project_name);
            });
        }
        ui.add_space(8.0);
    }
    #[cfg(not(target_arch = "wasm32"))]
    if !home.studies.is_empty() {
        ui.strong("Reader studies");
        for st in &home.studies {
            let text = |k: &str| st[k].as_str().unwrap_or_default().to_owned();
            ui.horizontal(|ui| {
                if ui.link(text("title")).clicked() {
                    pending.push((
                        "study.open",
                        json!({ "server": server, "study": text("id") }),
                    ));
                }
                ui.weak(format!("{} · {}", text("role"), text("status")));
            });
        }
        ui.add_space(8.0);
    }
}

/// A server's Home: who is signed in, the slide to carry on with, My
/// work, and the projects as cards to open, with a field to start one.
pub fn server_projects(ui: &mut Ui, server: &crate::servers::ServerEntry, pending: &mut Vec<Edit>) {
    // One centred column with room either side on a wide window, edge to
    // edge on a narrow one (a phone), so nothing is squeezed or cut.
    let full = ui.available_width();
    let width = full.min(HOME_MAX_WIDTH) - 2.0 * HOME_MARGIN.min(full * 0.04);
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.add_space(20.0);
            ui.horizontal_top(|ui| {
                ui.add_space(((ui.available_width() - width) / 2.0).max(0.0));
                ui.vertical(|ui| {
                    ui.set_width(width);
                    ui.set_max_width(width);
                    server_home_page(ui, server, pending);
                });
            });
            ui.add_space(24.0);
        });
    if let Some(p) = &server.progress {
        crate::work_ui::progress_window(ui.ctx(), &server.url, p, pending);
    }
}

/// The widest the Home column grows, and the space kept either side.
const HOME_MAX_WIDTH: f32 = 1120.0;
const HOME_MARGIN: f32 = 24.0;
/// Project cards: the narrowest a card gets before the grid drops a
/// column, and the gap between cards.
const CARD_MIN_WIDTH: f32 = 220.0;
const CARD_GAP: f32 = 16.0;

/// The cover's height for a card this wide: a landscape picture, not so
/// tall that a phone shows one card a screen.
fn cover_height(card_width: f32) -> f32 {
    (card_width * 0.6).clamp(130.0, 200.0)
}

fn server_home_page(ui: &mut Ui, server: &crate::servers::ServerEntry, pending: &mut Vec<Edit>) {
    let read_only = server.store.as_ref().is_some_and(|s| s.read_only());
    let anonymous = server.store.as_ref().is_some_and(|s| s.is_anonymous());
    // Who and where: the server's name, and on the right who is signed in.
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(server.label()).size(24.0).strong())
            .on_hover_text(&server.url);
        ui.add_space(8.0);
        ui.weak(
            server
                .url
                .trim_start_matches("https://")
                .trim_start_matches("http://"),
        );
    });
    if let Some(w) = &server.waiting {
        ui.horizontal(|ui| {
            ui.spinner();
            waiting_note(ui, w);
        });
        return;
    }
    if server.connecting() {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label("Connecting…");
        });
        return;
    }
    if let Some(e) = &server.error {
        ui.colored_label(crate::theme::tokens::ERROR, e);
    }
    if server.store.is_none() {
        if ui.button("Sign in…").clicked() {
            pending.push(("server.sign-in", json!({ "url": server.url })));
        }
        return;
    }
    if let Some(t) = &server.terms {
        crate::terms_ui::terms(ui, server, t, pending);
        return;
    }
    ui.horizontal_wrapped(|ui| {
        if anonymous {
            // A published site: nobody signs in, and nothing changes.
            ui.weak(
                "View-only: look at these slides and their annotations; nothing you do is saved.",
            );
        } else {
            ui.weak(format!("Signed in as {}", server.login));
            if !server.local && ui.small_button("Sign out").clicked() {
                pending.push(("server.sign-out", json!({ "server": server.url })));
            }
        }
    });
    ui.add_space(16.0);

    if let Some(home) = &server.home {
        server_home(ui, &server.url, home, pending);
    }
    if let Some(w) = &server.work
        && !(w.items.is_empty() && w.tasks.is_empty())
    {
        crate::work_ui::my_work(ui, w, Some(&server.url), pending);
        ui.add_space(16.0);
    }

    // Projects, with the controls that act on the list beside the heading.
    let filter_id = ui.make_persistent_id(("home-filter", &server.url));
    let mut filter: String = ui.data_mut(|d| d.get_temp(filter_id).unwrap_or_default());
    // On a narrow window (a phone) the new project field gets a line of
    // its own rather than wrapping word by word.
    let inline = ui.available_width() >= 640.0;
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("Projects").size(17.0).strong());
        if !server.projects.is_empty() {
            ui.weak(server.projects.len().to_string());
        }
        ui.add_space(12.0);
        if server.projects.len() > 8 {
            ui.add(
                egui::TextEdit::singleline(&mut filter)
                    .hint_text("Filter projects")
                    .desired_width(180.0),
            );
        }
        if !read_only && inline {
            new_project_field(ui, server, pending);
        }
    });
    if !read_only && !inline {
        ui.horizontal(|ui| new_project_field(ui, server, pending));
    }
    ui.data_mut(|d| d.insert_temp(filter_id, filter.clone()));
    ui.add_space(10.0);

    if server.projects.is_empty() {
        ui.weak("No projects you can see yet.");
        if !read_only {
            ui.weak(
                "Name one above to start your own, or ask the server's administrator \
                 to add you to a group whose projects you should see.",
            );
        }
        return;
    }
    // Most recently opened first, where the server says; otherwise its order.
    let opened = |id: &str| {
        server
            .home
            .as_ref()
            .and_then(|h| h.projects.iter().find(|p| p.id == id))
            .and_then(|p| p.last_opened.clone())
    };
    let needle = filter.trim().to_lowercase();
    let mut shown: Vec<&patina_remote::store::ServerProject> = server
        .projects
        .iter()
        .filter(|p| {
            needle.is_empty()
                || p.info.name.to_lowercase().contains(&needle)
                || p.info.description.to_lowercase().contains(&needle)
        })
        .collect();
    shown.sort_by_key(|p| std::cmp::Reverse(opened(&p.info.id)));
    if shown.is_empty() {
        ui.weak("No projects match.");
        return;
    }

    let setup_id = ui.scope_id().with(("workflow-setup", &server.url));
    let mut setup: Option<crate::work_ui::Setup> = None;
    let width = ui.available_width();
    let cols = (((width + CARD_GAP) / (CARD_MIN_WIDTH + CARD_GAP)).floor() as usize).max(1);
    let card_w = (width - CARD_GAP * (cols - 1) as f32) / cols as f32;
    let organiser = shown.iter().any(|p| p.access.allows(Action::Organise));
    let card_h = cover_height(card_w) + 96.0 + if organiser { 32.0 } else { 0.0 };
    for row in shown.chunks(cols) {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = CARD_GAP;
            for p in row {
                let cover = Covers::get(ui.ctx(), server, &p.info.id);
                let slides = server
                    .home
                    .as_ref()
                    .and_then(|h| h.projects.iter().find(|h| h.id == p.info.id))
                    .map(|h| h.slides)
                    .or(cover.as_ref().map(|c| c.slides));
                project_card(
                    ui,
                    server,
                    p,
                    egui::vec2(card_w, card_h),
                    cover.and_then(|c| c.texture),
                    slides,
                    &mut setup,
                    pending,
                );
            }
        });
        ui.add_space(CARD_GAP);
    }
    if setup.is_some() {
        ui.data_mut(|d| d.insert_temp(setup_id, setup.clone()));
    }
    crate::work_ui::setup_dialog(ui.ctx(), setup_id, &server.url, pending);
}

/// The name of a new project and Create, kept in egui's memory between
/// frames.
fn new_project_field(ui: &mut Ui, server: &crate::servers::ServerEntry, pending: &mut Vec<Edit>) {
    let id = new_project_name_id(&server.url);
    let mut name: String = ui.data_mut(|d| d.get_temp(id).unwrap_or_default());
    let label = ui.label("New project");
    let r = ui
        .add(
            egui::TextEdit::singleline(&mut name)
                .hint_text("Name")
                .desired_width(180.0),
        )
        .labelled_by(label.id);
    let go = (r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)))
        | ui.add_enabled(!name.trim().is_empty(), egui::Button::new("Create"))
            .clicked();
    if go && !name.trim().is_empty() {
        // The name stays until the project is made (the viewer clears it
        // then), so a refusal does not lose what was typed.
        pending.push((
            "server.new-project",
            json!({ "server": server.url, "name": name.trim() }),
        ));
    }
    ui.data_mut(|d| d.insert_temp(id, name));
}

/// What the signed-in person may do in a project, in words.
fn access_words(p: &patina_remote::store::ServerProject, login: &str) -> &'static str {
    if !login.is_empty() && p.owner == login {
        "Yours"
    } else if p.access.allows(Action::Organise) {
        "You can edit"
    } else if p.access.allows(Action::Annotate) {
        "You can annotate"
    } else {
        "View only"
    }
}

/// One project on Home: its first slide as a cover, its name, size and
/// description. A click anywhere opens it.
#[allow(clippy::too_many_arguments)]
fn project_card(
    ui: &mut Ui,
    server: &crate::servers::ServerEntry,
    p: &patina_remote::store::ServerProject,
    size: egui::Vec2,
    cover: Option<egui::TextureHandle>,
    slides: Option<usize>,
    setup: &mut Option<crate::work_ui::Setup>,
    pending: &mut Vec<Edit>,
) {
    use crate::theme::tokens;
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let name = p.info.name.clone();
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), &name));
    let mut hover = p.info.name.clone();
    if !p.info.description.is_empty() {
        hover += &format!("\n\n{}", p.info.description);
    }
    hover += &format!(
        "\n\nGroup {} ({}) · owner {}",
        p.group.name,
        p.group.level.as_str(),
        p.owner
    );
    let response = response
        .on_hover_text(hover)
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let painter = ui.painter_at(rect);
    let round = 8.0;
    painter.rect_filled(rect, round, tokens::BG_RAISED);
    let stroke = if response.hovered() {
        egui::Stroke::new(1.5, crate::theme::accent())
    } else {
        egui::Stroke::new(1.0, tokens::BORDER)
    };
    // The cover: the slide whole, on the canvas colour, as in the viewer.
    let cover_rect = egui::Rect::from_min_size(
        rect.min,
        egui::vec2(rect.width(), cover_height(rect.width())),
    );
    painter.rect_filled(
        cover_rect,
        egui::CornerRadius {
            nw: round as u8,
            ne: round as u8,
            sw: 0,
            se: 0,
        },
        tokens::BG_CANVAS,
    );
    match &cover {
        Some(t) => {
            let inner = cover_rect.shrink(8.0);
            let s = t.size_vec2();
            let scale = (inner.width() / s.x).min(inner.height() / s.y);
            let img = egui::Rect::from_center_size(inner.center(), s * scale);
            painter.image(
                t.id(),
                img,
                egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                Color32::WHITE,
            );
        }
        None => {
            painter.text(
                cover_rect.center(),
                egui::Align2::CENTER_CENTER,
                crate::icons::MICROSCOPE,
                egui::FontId::new(32.0, egui::FontFamily::Name(crate::icons::FAMILY.into())),
                tokens::TEXT_WEAK,
            );
        }
    }
    painter.rect_stroke(rect, round, stroke, egui::StrokeKind::Inside);

    // Name (two lines at most), then a line of facts, then the description.
    let text = egui::Rect::from_min_max(
        egui::pos2(rect.left() + 12.0, cover_rect.bottom() + 10.0),
        egui::pos2(rect.right() - 12.0, rect.bottom() - 8.0),
    );
    let wrap = text.width();
    let clamp = |s: &str, size: f32, colour: Color32, rows: usize| {
        let mut job = egui::text::LayoutJob::single_section(
            s.to_owned(),
            egui::TextFormat::simple(egui::FontId::proportional(size), colour),
        );
        job.wrap = egui::text::TextWrapping {
            max_width: wrap,
            max_rows: rows,
            break_anywhere: false,
            overflow_character: Some('…'),
        };
        ui.fonts_mut(|f| f.layout_job(job))
    };
    let mut y = text.top();
    let title = clamp(&p.info.name, 15.0, tokens::TEXT, 2);
    let title_h = title.size().y;
    painter.galley(egui::pos2(text.left(), y), title, tokens::TEXT);
    y += title_h + 4.0;
    let mut facts = Vec::new();
    if let Some(n) = slides {
        facts.push(format!("{n} slide{}", if n == 1 { "" } else { "s" }));
    }
    facts.push(access_words(p, &server.login).to_owned());
    if let Some(at) = &p.expires_at {
        facts.push(expires_note(at));
    }
    let facts = clamp(&facts.join(" · "), 12.0, tokens::TEXT_SECONDARY, 1);
    let facts_h = facts.size().y;
    painter.galley(egui::pos2(text.left(), y), facts, tokens::TEXT_SECONDARY);
    y += facts_h + 4.0;
    if !p.info.description.is_empty() {
        let rows = if title_h > 24.0 { 1 } else { 2 };
        let d = clamp(&p.info.description, 12.0, tokens::TEXT_WEAK, rows);
        painter.galley(egui::pos2(text.left(), y), d, tokens::TEXT_WEAK);
    }

    // An owner's actions, along the bottom: they sit over the card, so a
    // click on one doesn't also open the project.
    if p.access.allows(Action::Organise) {
        let row = egui::Rect::from_min_max(
            egui::pos2(text.left(), rect.bottom() - 34.0),
            egui::pos2(text.right(), rect.bottom() - 6.0),
        );
        ui.scope_builder(egui::UiBuilder::new().max_rect(row), |ui| {
            ui.horizontal(|ui| {
                if ui
                    .small_button("Set up review…")
                    .on_hover_text("Hand this project's cases out to reviewers for PHI review")
                    .clicked()
                {
                    *setup = Some(crate::work_ui::Setup::new(&p.info.id, &p.info.name));
                }
                if ui
                    .small_button("Progress…")
                    .on_hover_text("How far this project's review has got, case by case")
                    .clicked()
                {
                    pending.push((
                        "workflow.progress",
                        json!({ "server": server.url, "project": p.info.id }),
                    ));
                }
            });
        });
    }
    if response.clicked() {
        pending.push((
            "server.open-project",
            json!({ "server": server.url, "project": p.info.id }),
        ));
    }
}

/// A project's cover on Home: a slide's thumbnail, and how many slides
/// the project holds.
#[derive(Clone)]
struct Cover {
    slides: usize,
    texture: Option<egui::TextureHandle>,
}

/// What a cover job hands back: the slide count and the picture.
type CoverResult = (usize, Option<egui::ColorImage>);

/// Covers read so far on one server, and the one being read.
#[derive(Default)]
struct CoverCache {
    done: std::collections::HashMap<String, Cover>,
    job: Option<(String, crate::loader::Job<CoverResult>)>,
}

thread_local! {
    /// Home's covers by server, on the UI thread.
    static COVERS: std::cell::RefCell<std::collections::HashMap<String, CoverCache>> =
        Default::default();
}

/// Read covers one project at a time, off the UI thread, so Home draws at
/// once and the pictures arrive as they are made.
struct Covers;

impl Covers {
    /// The cover of `project`, once read; starts reading it when nothing
    /// else is being read.
    fn get(
        ctx: &egui::Context,
        server: &crate::servers::ServerEntry,
        project: &str,
    ) -> Option<Cover> {
        COVERS.with_borrow_mut(|all| {
            let cache = all.entry(server.url.clone()).or_default();
            if let Some((id, job)) = &mut cache.job
                && let Some((slides, image)) = job.take()
            {
                let texture = image.map(|ci| {
                    ctx.load_texture(
                        format!("cover-{}-{id}", server.url),
                        ci,
                        egui::TextureOptions::LINEAR,
                    )
                });
                cache.done.insert(id.clone(), Cover { slides, texture });
                cache.job = None;
                ctx.request_repaint();
            }
            if let Some(c) = cache.done.get(project) {
                return Some(c.clone());
            }
            if cache.job.is_none()
                && let Some(store) = server.store.clone()
            {
                let id = project.to_owned();
                let job = crate::loader::Job::spawn(ctx, {
                    let id = id.clone();
                    move || read_cover(store.as_ref(), &id)
                });
                cache.job = Some((id, job));
            }
            None
        })
    }
}

/// A project's slide count and a picture for it: a thumbnail the server
/// keeps if it has one, otherwise one made from the first brightfield slide
/// (an RGB overview is a few small tiles), otherwise from the first slide.
fn read_cover(store: &patina_remote::ServerStore, project: &str) -> CoverResult {
    use crate::loader::block_on;
    use patina_core::project::ProjectStore;
    let project = project.to_owned();
    let slides = block_on(store.list_slides(&project)).unwrap_or_default();
    let decode = |png: &[u8]| {
        let img = image::load_from_memory(png).ok()?.to_rgba8();
        let (w, h) = img.dimensions();
        Some(egui::ColorImage::from_rgba_unmultiplied(
            [w as usize, h as usize],
            &img,
        ))
    };
    let first = &slides[..slides.len().min(4)];
    for s in first {
        if let Ok(Some(png)) = block_on(store.thumbnail(&project, &s.id)) {
            return (slides.len(), decode(&png));
        }
    }
    let sources: Vec<_> = first
        .iter()
        .filter_map(|s| crate::project::open_uri(&s.uri).ok())
        .collect();
    let pick = sources
        .iter()
        .find(|src| !matches!(src.info().channels, patina_core::Channels::Multi { .. }))
        .or(sources.first());
    let image = pick
        .and_then(|src| crate::project::thumbnail_png(src.as_ref()).ok())
        .and_then(|png| decode(&png));
    (slides.len(), image)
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

    #[test]
    fn long_names_keep_both_ends() {
        let w = |t: &str| t.chars().count() as f32;
        assert_eq!(super::elide_middle("short.tif", 20.0, w), "short.tif");
        let e = super::elide_middle("exemplar-001-cycle-08.ome.tiff", 16.0, w);
        assert_eq!(e.chars().count(), 16);
        assert!(e.starts_with("exempl") && e.ends_with("ome.tiff"), "{e}");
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
