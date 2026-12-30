//! Home: what shows with no slide open. This computer's side is the slide
//! to carry on with, the library's projects as cards and the recent slides
//! as pictures; a server's is the same page made of its projects.

use egui::{Color32, RichText, Sense, Ui};
use patina_api::json;
use patina_core::Action;

use crate::annotate::Edit;
use crate::project_ui::{expires_note, new_project_name_id};
use crate::theme::tokens;

/// This computer's Home. Returns the place picked from its title, as
/// `switcher` does.
pub fn start_screen(
    ui: &mut Ui,
    places: Places,
    library: Option<&crate::project::Library>,
    recent_slides: &[String],
    open: Option<(String, Option<egui::TextureHandle>)>,
    pending: &mut Vec<Edit>,
) -> Option<Option<String>> {
    let mut choice = None;
    let projects = library.map_or(&[][..], |l| l.projects.as_slice());
    page(ui, |ui| {
        let empty = projects.is_empty() && recent_slides.is_empty() && open.is_none();
        if empty {
            ui.add_space((ui.ctx().content_rect().height() * 0.16).min(140.0));
        }
        if empty {
            ui.label(RichText::new("Welcome to Patina").size(24.0).strong());
            ui.add_space(4.0);
        }
        choice = switcher(ui, places, pending);
        ui.weak("Open a slide or a scan, drop one here, or start a project.");
        ui.add_space(14.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
            let why = crate::in_page::why_not_here("file.open");
            if ui
                .add_enabled(why.is_none(), crate::theme::primary_button("Open a slide…"))
                .on_disabled_hover_text(why.unwrap_or_default())
                .clicked()
            {
                pending.push(("file.open", json!({})));
            }
            let mut buttons = vec![
                ("Open a scan folder…", "file.open-folder"),
                ("New project…", "project.new"),
                ("Open project file…", "project.open"),
            ];
            if library.is_some() {
                buttons.push(("Slide library", "library.open"));
            }
            buttons.push(("Try the demo slide", "file.demo"));
            for (label, id) in buttons {
                let why = crate::in_page::why_not_here(id);
                let b = ui
                    .add_enabled(why.is_none(), egui::Button::new(label))
                    .on_disabled_hover_text(why.unwrap_or_default());
                let b = match (id, library) {
                    ("library.open", Some(lib)) => b.on_hover_text(format!(
                        "Every slide opened or added on this computer: {}",
                        count(lib.slides, "slide")
                    )),
                    _ => b,
                };
                if b.clicked() {
                    pending.push((id, json!({})));
                }
            }
        });
        ui.add_space(24.0);
        // Home over an open slide: the way back to it comes first.
        if let Some((name, picture)) = &open {
            if continue_card(ui, name, "Open now", picture.as_ref())
                .on_hover_text("Back to the open slide (⌘3)")
                .clicked()
            {
                pending.push(("go.viewer", json!({})));
            }
            ui.add_space(24.0);
        }
        if !projects.is_empty() {
            heading(ui, "Projects", projects.len());
            const SHOWN: usize = 12;
            let grid = Grid::of(ui, CARD_MIN_WIDTH);
            let size = egui::vec2(grid.card, cover_height(grid.card) + 72.0);
            grid.rows(ui, &projects[..projects.len().min(SHOWN)], |ui, p| {
                let mut facts = vec![count(p.slides, "slide")];
                if p.datasets > 0 {
                    facts.push(count(p.datasets, "dataset"));
                }
                if let Some(at) = p.opened_at.as_deref().and_then(|t| t.get(..10)) {
                    facts.push(format!("opened {at}"));
                }
                let cover = library.and_then(|l| library_cover(ui.ctx(), l, p));
                let card = Card {
                    name: &p.name,
                    facts: &facts.join(" · "),
                    description: "",
                    cover: cover.as_ref(),
                };
                if card.show(ui, size).on_hover_text(&p.name).clicked() {
                    pending.push(("project.open", json!({ "path": p.id })));
                }
            });
            if projects.len() > SHOWN {
                ui.horizontal(|ui| {
                    ui.weak(format!("{} more", projects.len() - SHOWN));
                    if ui.link("See them in the slide library").clicked() {
                        pending.push(("library.open", json!({})));
                    }
                });
            }
            ui.add_space(16.0);
        }
        let elsewhere: Vec<_> = places
            .servers
            .entries
            .iter()
            .filter(|s| !s.projects.is_empty())
            .collect();
        if !elsewhere.is_empty() {
            ui.horizontal_wrapped(|ui| {
                ui.weak(if projects.is_empty() {
                    "Projects in other places:"
                } else {
                    "Also in other places:"
                });
                for s in elsewhere {
                    let label = format!("{} ({})", s.label(), count(s.projects.len(), "project"));
                    if ui.link(label).clicked() {
                        choice = Some(Some(s.url.clone()));
                    }
                }
            });
            ui.add_space(16.0);
        }
        if !recent_slides.is_empty() {
            heading(ui, "Recent slides", recent_slides.len());
            let grid = Grid::of(ui, RECENT_MIN_WIDTH);
            let size = egui::vec2(grid.card, cover_height(grid.card) + 52.0);
            grid.rows(ui, recent_slides, |ui, path| {
                let p = std::path::Path::new(path);
                let name = crate::project::recent_name(library, path);
                let there = p.exists() || crate::project::is_stream_url(path);
                let folder = p
                    .parent()
                    .and_then(|d| d.file_name())
                    .map(|d| d.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let cover = library.and_then(|l| slide_cover(ui.ctx(), l, path));
                let facts = if there { folder } else { "Not found".into() };
                let card = Card {
                    name: &name,
                    facts: &facts,
                    description: "",
                    cover: cover.as_ref(),
                };
                let r = ui
                    .add_enabled_ui(there, |ui| card.show(ui, size))
                    .inner
                    .on_hover_text(path)
                    .on_disabled_hover_text(format!("{path} (not found)"));
                if r.clicked() {
                    pending.push(("file.open-path", json!({ "target": path })));
                }
            });
        }
        // Also a place of its own, whose rail button counts it.
        if let Some(lib) = library
            && !lib.work.items.is_empty()
        {
            ui.add_space(16.0);
            crate::work_ui::my_work(ui, &lib.work, None, pending);
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            ui.add_space(16.0);
            heading(ui, "Learn Patina", crate::guide::all().len());
            ui.weak("Guided demos on public slides: you do the steps, the guide shows where.");
            ui.add_space(6.0);
            for demos in crate::guide::all().chunk_by(|a, b| a.area == b.area) {
                ui.label(&demos[0].area);
                ui.horizontal_wrapped(|ui| {
                    for g in demos {
                        let b = ui.button(format!("{} ({} min)", g.title, g.minutes));
                        if b.on_hover_text(&g.about).clicked() {
                            pending.push(("guide.start", json!({ "guide": g.id })));
                        }
                    }
                });
                ui.add_space(6.0);
            }
        }
    });
    choice
}

/// "3 slides", "1 slide".
fn count(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

/// A section's title with how many it holds.
fn heading(ui: &mut Ui, title: &str, n: usize) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(title).size(17.0).strong());
        ui.weak(n.to_string());
    });
    ui.add_space(8.0);
}

/// One centred column with room either side on a wide window, edge to edge
/// on a narrow one, so nothing is squeezed or cut. It scrolls as a whole.
fn page(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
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
                    add(ui);
                });
            });
            ui.add_space(24.0);
        });
}

/// Cards in rows that fill the column.
struct Grid {
    cols: usize,
    card: f32,
}

impl Grid {
    /// As many cards at least `min` wide as fit.
    fn of(ui: &Ui, min: f32) -> Self {
        let width = ui.available_width();
        let cols = (((width + CARD_GAP) / (min + CARD_GAP)).floor() as usize).max(1);
        Self {
            cols,
            card: (width - CARD_GAP * (cols - 1) as f32) / cols as f32,
        }
    }

    fn rows<T>(&self, ui: &mut Ui, items: &[T], mut add: impl FnMut(&mut Ui, &T)) {
        for row in items.chunks(self.cols) {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = CARD_GAP;
                for x in row {
                    add(ui, x);
                }
            });
            ui.add_space(CARD_GAP);
        }
    }
}

/// `text` in at most `rows` lines of `width`, cut with an ellipsis.
fn clamp(
    ui: &Ui,
    text: &str,
    size: f32,
    colour: Color32,
    width: f32,
    rows: usize,
) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::single_section(
        text.to_owned(),
        egui::TextFormat::simple(egui::FontId::proportional(size), colour),
    );
    job.wrap = egui::text::TextWrapping {
        max_width: width,
        max_rows: rows,
        break_anywhere: rows == 1,
        overflow_character: Some('…'),
    };
    ui.fonts_mut(|f| f.layout_job(job))
}

/// A picture, whole, on the canvas colour as in the viewer; the microscope
/// where there is none.
fn picture(
    ui: &Ui,
    rect: egui::Rect,
    round: egui::CornerRadius,
    cover: Option<&egui::TextureHandle>,
) {
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, round, tokens::BG_CANVAS);
    if let Some(t) = cover {
        let inner = rect.shrink(8.0);
        let s = t.size_vec2();
        let scale = (inner.width() / s.x).min(inner.height() / s.y);
        painter.image(
            t.id(),
            egui::Rect::from_center_size(inner.center(), s * scale),
            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
            Color32::WHITE,
        );
    } else {
        painter.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            crate::icons::MICROSCOPE,
            egui::FontId::new(28.0, egui::FontFamily::Name(crate::icons::FAMILY.into())),
            tokens::TEXT_WEAK.gamma_multiply(0.6),
        );
    }
}

/// The outline of a card: the accent under the pointer or with the
/// keyboard's focus.
fn outline(r: &egui::Response) -> egui::Stroke {
    if r.enabled() && (r.hovered() || r.has_focus()) {
        egui::Stroke::new(1.5, crate::theme::accent())
    } else {
        egui::Stroke::new(1.0, tokens::BORDER)
    }
}

/// A project or a slide on Home: a picture, its name, a line of facts and
/// a description. A click anywhere on it is a click on the card.
struct Card<'a> {
    name: &'a str,
    facts: &'a str,
    description: &'a str,
    cover: Option<&'a egui::TextureHandle>,
}

impl Card<'_> {
    fn show(&self, ui: &mut Ui, size: egui::Vec2) -> egui::Response {
        let (rect, r) = ui.allocate_exact_size(size, Sense::click());
        r.widget_info(|| {
            let mut info =
                egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), self.name);
            // The line under the name is painted, so a screen reader needs it.
            info.current_text_value = Some(self.facts.to_owned());
            info
        });
        let r = r.on_hover_cursor(egui::CursorIcon::PointingHand);
        if !ui.is_rect_visible(rect) {
            return r;
        }
        let round = tokens::RADIUS_LARGE;
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, round, tokens::BG_RAISED);
        let top = egui::Rect::from_min_size(
            rect.min,
            egui::vec2(rect.width(), cover_height(rect.width())),
        );
        let corners = egui::CornerRadius {
            nw: round,
            ne: round,
            sw: 0,
            se: 0,
        };
        picture(ui, top, corners, self.cover);
        painter.rect_stroke(rect, round, outline(&r), egui::StrokeKind::Inside);
        // Name, then a line of facts, then the description.
        let text = egui::Rect::from_min_max(
            egui::pos2(rect.left() + 12.0, top.bottom() + 9.0),
            egui::pos2(rect.right() - 12.0, rect.bottom() - 8.0),
        );
        let w = text.width();
        let mut y = text.top();
        // Two lines for the name where the card has the room.
        let lines = if size.y - top.height() > 60.0 { 2 } else { 1 };
        let title = clamp(ui, self.name, 14.0, tokens::TEXT, w, lines);
        let title_h = title.size().y;
        painter.galley(egui::pos2(text.left(), y), title, tokens::TEXT);
        y += title_h + 3.0;
        let facts = clamp(ui, self.facts, 12.0, tokens::TEXT_SECONDARY, w, 1);
        let facts_h = facts.size().y;
        painter.galley(egui::pos2(text.left(), y), facts, tokens::TEXT_SECONDARY);
        y += facts_h + 4.0;
        if !self.description.is_empty() {
            let rows = if title_h > 24.0 { 1 } else { 2 };
            let d = clamp(ui, self.description, 12.0, tokens::TEXT_WEAK, w, rows);
            painter.galley(egui::pos2(text.left(), y), d, tokens::TEXT_WEAK);
        }
        r
    }
}

/// The slide to carry on with: one wide card, its picture at the left.
fn continue_card(
    ui: &mut Ui,
    name: &str,
    line: &str,
    cover: Option<&egui::TextureHandle>,
) -> egui::Response {
    let size = egui::vec2(ui.available_width().min(560.0), 96.0);
    let (rect, r) = ui.allocate_exact_size(size, Sense::click());
    let label = format!("Continue with {name}");
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), &label));
    let r = r.on_hover_cursor(egui::CursorIcon::PointingHand);
    let round = tokens::RADIUS_LARGE;
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, round, tokens::BG_RAISED);
    let left = egui::Rect::from_min_size(rect.min, egui::vec2(140.0, rect.height()));
    let corners = egui::CornerRadius {
        nw: round,
        ne: 0,
        sw: round,
        se: 0,
    };
    picture(ui, left, corners, cover);
    painter.rect_stroke(rect, round, outline(&r), egui::StrokeKind::Inside);
    let x = left.right() + 16.0;
    let w = rect.right() - 16.0 - x;
    let mut y = rect.top() + 16.0;
    for (text, size, colour) in [
        ("Continue", 12.0, crate::theme::accent()),
        (name, 16.0, tokens::TEXT),
        (line, 12.0, tokens::TEXT_SECONDARY),
    ] {
        let g = clamp(ui, text, size, colour, w, 1);
        let h = g.size().y;
        painter.galley(egui::pos2(x, y), g, colour);
        y += h + 4.0;
    }
    r
}

/// The places Home can show, for its title to switch between.
#[derive(Clone, Copy)]
pub struct Places<'a> {
    pub servers: &'a crate::servers::Servers,
    /// The server shown, by address; `None` is this computer.
    pub current: Option<&'a str>,
}

const THIS_COMPUTER: &str = "This computer";

/// How things stand with a server, for its line in the menu, and whether it
/// needs the person.
fn standing(s: &crate::servers::ServerEntry) -> (String, bool) {
    let address = s
        .url
        .trim_start_matches("https://")
        .trim_start_matches("http://");
    if s.waiting.is_some() {
        ("Finish signing in".into(), true)
    } else if s.connecting() {
        ("Connecting…".into(), false)
    } else if let Some(t) = &s.terms {
        (format!("{} to accept", t.title), true)
    } else if let Some(e) = &s.error {
        (e.clone(), true)
    } else if s.store.as_ref().is_some_and(|st| st.is_anonymous()) {
        (format!("{address} · view-only site"), false)
    } else if s.store.is_some() {
        (format!("{address} · signed in as {}", s.login), false)
    } else {
        (format!("{address} · not signed in"), false)
    }
}

/// Home's title: the name of the place shown, which opens a menu of the
/// others. Returns `Some(choice)` when one is picked (`None` inside is this
/// computer).
fn switcher(ui: &mut Ui, places: Places, pending: &mut Vec<Edit>) -> Option<Option<String>> {
    let entries = &places.servers.entries;
    let here = places.current.and_then(|u| places.servers.find(u));
    let title = here.map_or_else(|| THIS_COMPUTER.to_owned(), |s| s.label());
    let mut job = egui::text::LayoutJob::default();
    let body = egui::FontId::proportional(24.0);
    job.append(
        &title,
        0.0,
        egui::TextFormat::simple(body, ui.visuals().strong_text_color()),
    );
    let icon = |colour| egui::TextFormat {
        valign: egui::Align::Center,
        ..egui::TextFormat::simple(crate::icons::font(18.0), colour)
    };
    job.append(crate::icons::CARET_DOWN, 8.0, icon(crate::theme::accent()));
    // Another place that needs the person says so without the menu open.
    let needs: Vec<String> = entries
        .iter()
        .filter(|s| here.is_none_or(|h| h.url != s.url))
        .filter_map(|s| {
            let (line, needs) = standing(s);
            needs.then(|| format!("{}: {line}", s.label()))
        })
        .collect();
    if !needs.is_empty() {
        job.append(crate::icons::WARNING, 8.0, icon(tokens::WARNING));
    }
    // The words line up with the page, and the frame that shows it is a
    // button reaches outside them.
    let behind = ui.painter().add(egui::Shape::Noop);
    let button = ui.add(egui::Button::new(job).frame(false));
    if button.hovered() || button.has_focus() || egui::Popup::menu(&button).is_open() {
        let frame = button.rect.expand2(egui::vec2(8.0, 4.0));
        let fill = ui.visuals().widgets.hovered.weak_bg_fill;
        ui.painter().set(
            behind,
            egui::Shape::rect_filled(frame, tokens::RADIUS_LARGE, fill),
        );
    }
    button.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::Role::Button,
            true,
            format!("{title}, choose where your projects are"),
        )
    });
    let mut tip = "Choose where your projects are".to_owned();
    for n in &needs {
        tip += &format!("\n{n}");
    }
    let button = button.on_hover_text(tip);
    let mut choice = None;
    egui::Popup::menu(&button).show(|ui| {
        ui.set_width(MENU_WIDTH);
        ui.spacing_mut().button_padding = egui::vec2(10.0, 7.0);
        let own = "Projects in the slide library on this computer";
        if place_row(ui, here.is_none(), THIS_COMPUTER, own, false).clicked() {
            choice = Some(None);
        }
        for s in entries {
            let on = here.is_some_and(|h| h.url == s.url);
            let (line, needs) = standing(s);
            if place_row(ui, on, &s.label(), &line, needs)
                .on_hover_text(&s.url)
                .clicked()
            {
                choice = Some(Some(s.url.clone()));
            }
        }
        ui.separator();
        if ui
            .add(
                egui::Button::new("Sign in to a server…")
                    .min_size(egui::vec2(ui.available_width(), 28.0)),
            )
            .clicked()
        {
            pending.push(("server.sign-in", json!({})));
        }
    });
    choice
}

const MENU_WIDTH: f32 = 330.0;

/// A place in the menu: its name in full, and under it how it stands.
fn place_row(ui: &mut Ui, on: bool, name: &str, line: &str, needs: bool) -> egui::Response {
    let mut job = egui::text::LayoutJob::default();
    let body = egui::TextStyle::Button.resolve(ui.style());
    let small = egui::TextStyle::Small.resolve(ui.style());
    job.append(name, 0.0, egui::TextFormat::simple(body, tokens::TEXT));
    let colour = if needs {
        tokens::WARNING
    } else {
        tokens::TEXT_WEAK
    };
    job.append(
        &format!("\n{line}"),
        0.0,
        egui::TextFormat::simple(small, colour),
    );
    let width = ui.available_width();
    let r = ui.add(
        egui::Button::selectable(on, (job, egui::Atom::grow()))
            .wrap()
            .min_size(egui::vec2(width, 0.0)),
    );
    r.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::Button, true, on, format!("{name}: {line}"))
    });
    r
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
        let line = format!(
            "{} · last opened {}",
            c.project_name,
            c.at.get(..10).unwrap_or("")
        );
        let b = continue_card(ui, &c.slide_name, &line, None);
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
///
/// Its title switches between `places`; without them (in the browser, whose
/// page belongs to one server) it is only a title.
pub fn server_projects(
    ui: &mut Ui,
    server: &crate::servers::ServerEntry,
    places: Option<Places>,
    pending: &mut Vec<Edit>,
) -> Option<Option<String>> {
    let mut choice = None;
    page(ui, |ui| {
        choice = server_home_page(ui, server, places, pending);
    });
    if let Some(p) = &server.progress {
        crate::work_ui::progress_window(ui.ctx(), &server.url, p, pending);
    }
    choice
}

/// The widest the Home column grows, and the space kept either side.
const HOME_MAX_WIDTH: f32 = 1120.0;
const HOME_MARGIN: f32 = 24.0;
/// Project cards: the narrowest a card gets before the grid drops a
/// column, and the gap between cards.
const CARD_MIN_WIDTH: f32 = 220.0;
const CARD_GAP: f32 = 16.0;
/// Recent slides are smaller.
const RECENT_MIN_WIDTH: f32 = 160.0;

/// The cover's height for a card this wide: a landscape picture, not so
/// tall that a phone shows one card a screen.
fn cover_height(card_width: f32) -> f32 {
    (card_width * 0.6).clamp(130.0, 200.0)
}

fn server_home_page(
    ui: &mut Ui,
    server: &crate::servers::ServerEntry,
    places: Option<Places>,
    pending: &mut Vec<Edit>,
) -> Option<Option<String>> {
    let mut choice = None;
    let read_only = server.store.as_ref().is_some_and(|s| s.read_only());
    let anonymous = server.store.as_ref().is_some_and(|s| s.is_anonymous());
    ui.horizontal_wrapped(|ui| {
        if let Some(places) = places {
            choice = switcher(ui, places, pending);
        } else {
            ui.label(RichText::new(server.label()).size(24.0).strong())
                .on_hover_text(&server.url);
        }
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
        return choice;
    }
    if server.connecting() {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label("Connecting…");
        });
        return choice;
    }
    if let Some(e) = &server.error {
        ui.colored_label(crate::theme::tokens::ERROR, e);
    }
    if server.store.is_none() {
        if ui.button("Sign in…").clicked() {
            pending.push(("server.sign-in", json!({ "url": server.url })));
        }
        return choice;
    }
    if let Some(t) = &server.terms {
        crate::terms_ui::terms(ui, server, t, pending);
        return choice;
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
        && !w.is_empty()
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
            )
            .accessible_name("Filter projects");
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
        return choice;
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
        return choice;
    }

    let setup_id = ui.scope_id().with(("workflow-setup", &server.url));
    let mut setup: Option<crate::work_ui::Setup> = None;
    let grid = Grid::of(ui, CARD_MIN_WIDTH);
    let card_w = grid.card;
    let organiser = shown.iter().any(|p| p.access.allows(Action::Organise));
    let card_h = cover_height(card_w) + 92.0 + if organiser { 32.0 } else { 0.0 };
    grid.rows(ui, &shown, |ui, p| {
        let cover = server_cover(ui.ctx(), server, &p.info.id);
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
    });
    if setup.is_some() {
        ui.data_mut(|d| d.insert_temp(setup_id, setup.clone()));
    }
    crate::work_ui::setup_dialog(ui.ctx(), setup_id, &server.url, pending);
    choice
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
    let mut facts = Vec::new();
    if let Some(n) = slides {
        facts.push(count(n, "slide"));
    }
    facts.push(access_words(p, &server.login).to_owned());
    if let Some(at) = &p.expires_at {
        facts.push(expires_note(at));
    }
    let response = Card {
        name: &p.info.name,
        facts: &facts.join(" · "),
        description: &p.info.description,
        cover: cover.as_ref(),
    }
    .show(ui, size)
    .on_hover_text(hover);
    let rect = response.rect;

    // An owner's actions, along the bottom: they sit over the card, so a
    // click on one doesn't also open the project.
    if p.access.allows(Action::Organise) {
        let row = egui::Rect::from_min_max(
            egui::pos2(rect.left() + 12.0, rect.bottom() - 34.0),
            egui::pos2(rect.right() - 12.0, rect.bottom() - 6.0),
        );
        // Not `scope_builder`, after which the next card would start where the
        // buttons end (#991).
        let mut over = ui.new_child(egui::UiBuilder::new().id_salt(&p.info.id).max_rect(row));
        over.horizontal(|ui| {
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
#[cfg(not(target_arch = "wasm32"))]
type CoverResult = (usize, Option<egui::ColorImage>);

/// Covers read so far on one server, and the one being read.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
struct CoverCache {
    done: std::collections::HashMap<String, Cover>,
    job: Option<(String, crate::loader::Job<CoverResult>)>,
}

#[cfg(not(target_arch = "wasm32"))]
thread_local! {
    /// Home's covers by server, on the UI thread.
    static COVERS: std::cell::RefCell<std::collections::HashMap<String, CoverCache>> =
        Default::default();
}

/// Give up on pictures still being read, as the page that would collect them
/// is no longer shown. It asks again when it is.
pub fn forget_covers_underway() {
    #[cfg(not(target_arch = "wasm32"))]
    COVERS.with_borrow_mut(|all| all.values_mut().for_each(|c| c.job = None));
}

/// True while a picture for Home is being read.
pub fn covers_busy() -> bool {
    #[cfg(not(target_arch = "wasm32"))]
    return COVERS.with_borrow(|all| all.values().any(|c| c.job.is_some()));
    #[cfg(target_arch = "wasm32")]
    false
}

/// The picture `id` of `source`, once read; starts reading it when nothing
/// else of that source is being read. One at a time, off the UI thread, so
/// Home draws at once and the pictures arrive as they are made.
#[cfg(not(target_arch = "wasm32"))]
fn cover<F: FnOnce() -> CoverResult + Send + 'static>(
    ctx: &egui::Context,
    source: &str,
    id: &str,
    read: impl FnOnce() -> Option<F>,
) -> Option<Cover> {
    COVERS.with_borrow_mut(|all| {
        let cache = all.entry(source.to_owned()).or_default();
        if let Some((id, job)) = &mut cache.job
            && let Some((slides, image)) = job.take()
        {
            let texture = image.map(|ci| {
                ctx.load_texture(
                    format!("cover-{source}-{id}"),
                    ci,
                    egui::TextureOptions::LINEAR,
                )
            });
            cache.done.insert(id.clone(), Cover { slides, texture });
            cache.job = None;
            ctx.request_repaint();
        }
        if let Some(c) = cache.done.get(id) {
            return Some(c.clone());
        }
        if cache.job.is_none()
            && let Some(f) = read()
        {
            cache.job = Some((id.to_owned(), crate::loader::Job::spawn(ctx, f)));
        }
        None
    })
}

/// A server project's cover.
#[cfg(not(target_arch = "wasm32"))]
fn server_cover(
    ctx: &egui::Context,
    server: &crate::servers::ServerEntry,
    project: &str,
) -> Option<Cover> {
    cover(ctx, &server.url, project, || {
        let (store, id) = (server.store.clone()?, project.to_owned());
        Some(move || read_cover(store.as_ref(), &id))
    })
}

/// The browser has no thread to read pictures on; the website's own Home
/// shows them.
#[cfg(target_arch = "wasm32")]
fn server_cover(_: &egui::Context, _: &crate::servers::ServerEntry, _: &str) -> Option<Cover> {
    None
}

/// A library project's cover: the first of its slides that has a stored
/// thumbnail. Read again when its number of slides changes.
#[cfg(not(target_arch = "wasm32"))]
fn library_cover(
    ctx: &egui::Context,
    library: &crate::project::Library,
    p: &crate::project::LibraryProject,
) -> Option<egui::TextureHandle> {
    let key = format!("{}/{}", p.id, p.slides);
    let source = library_key(library);
    cover(ctx, &source, &key, || {
        let (store, id) = (library.store.clone(), p.id.clone());
        Some(move || stored_cover(&store, &id, |_| true))
    })?
    .texture
}

/// A recent slide's picture, from the library that indexes it.
#[cfg(not(target_arch = "wasm32"))]
fn slide_cover(
    ctx: &egui::Context,
    library: &crate::project::Library,
    path: &str,
) -> Option<egui::TextureHandle> {
    let source = library_key(library);
    // A slide opened a moment ago has no thumbnail yet: ask again once the
    // library has grown.
    let key = format!("{path}/{}", library.slides);
    cover(ctx, &source, &key, || {
        let (store, path) = (library.store.clone(), path.to_owned());
        let all = patina_project::LIBRARY_ID.to_owned();
        Some(move || stored_cover(&store, &all, |s| s.uri == path))
    })?
    .texture
}

/// Covers are kept by library, as two can be open in one process (tests).
#[cfg(not(target_arch = "wasm32"))]
fn library_key(library: &crate::project::Library) -> String {
    format!("library-{:p}", std::sync::Arc::as_ptr(&library.store))
}

#[cfg(target_arch = "wasm32")]
fn library_cover(
    _: &egui::Context,
    _: &crate::project::Library,
    _: &crate::project::LibraryProject,
) -> Option<egui::TextureHandle> {
    None
}

#[cfg(target_arch = "wasm32")]
fn slide_cover(
    _: &egui::Context,
    _: &crate::project::Library,
    _: &str,
) -> Option<egui::TextureHandle> {
    None
}

#[cfg(not(target_arch = "wasm32"))]
fn stored_cover(
    store: &patina_project::LocalStore,
    project: &String,
    want: impl Fn(&patina_core::Slide) -> bool,
) -> CoverResult {
    use crate::loader::block_on;
    use patina_core::project::{ProjectStore, SlideQuery};
    let slides = block_on(store.query_slides(project, &SlideQuery::default())).unwrap_or_default();
    let image = slides
        .iter()
        .find(|s| s.has_thumbnail && want(s))
        .and_then(|s| block_on(store.thumbnail(project, &s.id)).ok()?)
        .and_then(|png| decode(&png));
    (slides.len(), image)
}

/// A PNG as a picture to draw.
#[cfg(not(target_arch = "wasm32"))]
fn decode(png: &[u8]) -> Option<egui::ColorImage> {
    let img = image::load_from_memory(png).ok()?.to_rgba8();
    let (w, h) = img.dimensions();
    Some(egui::ColorImage::from_rgba_unmultiplied(
        [w as usize, h as usize],
        &img,
    ))
}

/// A project's slide count and a picture for it: a thumbnail the server
/// keeps if it has one, otherwise one made from the first brightfield slide
/// (an RGB overview is a few small tiles), otherwise from the first slide.
#[cfg(not(target_arch = "wasm32"))]
fn read_cover(store: &patina_remote::ServerStore, project: &str) -> CoverResult {
    use crate::loader::block_on;
    use patina_core::project::ProjectStore;
    let project = project.to_owned();
    let slides = block_on(store.list_slides(&project)).unwrap_or_default();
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
