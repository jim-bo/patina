//! Getting around: the rail of places down the left of the window (Home,
//! Projects, Viewer, Catalog, Work), back and forward through the places
//! and tasks visited, and the breadcrumb that says where you are.
//!
//! A place is worked out from what the app shows ([`crate::viewer`]'s
//! `State::place`), so opening a slide or a project from anywhere moves
//! the app to the Viewer or Projects without the rail's help. Home and
//! Work are the two places that sit over the rest: going there keeps the
//! slide and the project open underneath, so Viewer and Projects lead
//! straight back to them.

use egui::{Color32, RichText, Role, Sense, Ui, WidgetInfo};
use patina_api::{Command, Extension, Key, Menu, Modifiers, Registry, Value, json};

use crate::annotate::Edit;
use crate::theme::tokens;
use crate::viewer::compare::Canvas;

/// One of the rail's places.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Home,
    Projects,
    Viewer,
    Catalog,
    Work,
}

impl Place {
    pub const ALL: [Place; 5] = [
        Place::Home,
        Place::Projects,
        Place::Viewer,
        Place::Catalog,
        Place::Work,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Place::Home => "home",
            Place::Projects => "projects",
            Place::Viewer => "viewer",
            Place::Catalog => "catalog",
            Place::Work => "work",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Place::Home => "Home",
            Place::Projects => "Projects",
            Place::Viewer => "Viewer",
            Place::Catalog => "Catalog",
            Place::Work => "Work",
        }
    }

    pub fn parse(s: &str) -> Option<Place> {
        Place::ALL.into_iter().find(|p| p.id() == s)
    }

    fn icon(self) -> &'static str {
        match self {
            Place::Home => crate::icons::HOUSE,
            Place::Projects => crate::icons::FOLDERS,
            Place::Viewer => crate::icons::MICROSCOPE,
            Place::Catalog => crate::icons::DATABASE,
            Place::Work => crate::icons::LIST_CHECKS,
        }
    }

    /// What the rail's hover text says about the place.
    fn about(self) -> &'static str {
        match self {
            Place::Home => "Continue where you were, your work, projects and recent slides",
            Place::Projects => "The slide library and its projects",
            Place::Viewer => "The open slide",
            Place::Catalog => "Public datasets to stream or download",
            Place::Work => "Cases handed to you, here and on each server",
        }
    }
}

/// The most stops kept to go back to.
const HISTORY: usize = 50;

/// A project that can be opened again.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub enum ProjectAt {
    /// In the slide library, or the library itself, by id.
    Library(String),
    /// A project file.
    File(String),
    /// On a server: its address, and the project's id.
    Server(String, String),
}

/// What a stop shows, so that going back to it shows that again and not
/// whatever was opened since (#944).
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub enum Opened {
    Project(ProjectAt),
    /// A slide of a project, by id.
    Slide(ProjectAt, String),
    /// A slide open by itself, by its address.
    Address(String),
    /// What can't be opened again from here, such as a scan or a case of a
    /// reader study, by its name.
    Other(String),
}

/// One step of the history: a place, what was open there and, in the
/// Viewer, the task the slide was in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stop {
    pub place: Place,
    /// None outside the Viewer, and for a scan, which has no tasks.
    pub mode: Option<Mode>,
    /// None where nothing is, and in the places that lie over the rest.
    pub open: Option<Opened>,
}

/// A stop, and what was on the canvas there: the part of the tissue in view
/// and the slides beside it (#1026).
struct Left {
    stop: Stop,
    canvas: Option<Canvas>,
}

impl Left {
    fn at(stop: &Stop) -> Self {
        Self {
            stop: stop.clone(),
            canvas: None,
        }
    }
}

/// Where the app is, and where it has been.
#[derive(Default)]
pub struct Nav {
    /// Home is shown over whatever else is open.
    pub home: bool,
    /// Work is shown over whatever else is open.
    pub work: bool,
    back: Vec<Left>,
    forward: Vec<Left>,
    last: Option<Left>,
    /// The next change of stop comes from back or forward, so it is not
    /// a new step in the history.
    stepping: bool,
    /// What was open when Home or Work was last chosen; opening something
    /// else leaves them.
    pub shown: Option<Shown>,
}

/// What the app shows, beside Home and Work: when it changes, the person
/// opened something, and Home or Work gives way to it.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Shown {
    pub slide: Option<String>,
    pub project: Option<String>,
    pub browser: bool,
    pub catalog: bool,
}

impl Nav {
    /// Note the place and task shown this frame, with what is on the canvas,
    /// adding the ones left to the history.
    pub fn observe(&mut self, now: Stop, canvas: Option<Canvas>) {
        if let Some(l) = self.last.as_mut().filter(|l| l.stop == now) {
            l.canvas = canvas;
        } else {
            // Between a slide and a scan the Viewer gains or loses its
            // tasks; that is not a move.
            // Nor is another slide in the Viewer, but the place is left as
            // the slide shown last.
            let moved = |left: &Left| {
                let left = &left.stop;
                left.place != now.place
                    || (left.mode != now.mode && left.mode.is_some() && now.mode.is_some())
            };
            if let Some(left) = self.last.take_if(|l| !self.stepping && moved(l)) {
                self.back.push(left);
                if self.back.len() > HISTORY {
                    self.back.remove(0);
                }
                self.forward.clear();
            }
            self.last = Some(Left { stop: now, canvas });
        }
        self.stepping = false;
    }

    /// Leave Home and Work when something else was opened since they
    /// were chosen.
    pub fn follow(&mut self, shown: Shown) {
        if self.shown.as_ref().is_some_and(|s| *s != shown) {
            self.home = false;
            self.work = false;
        }
        self.shown = Some(shown);
    }

    pub fn can_go_back(&self) -> bool {
        !self.back.is_empty()
    }

    pub fn can_go_forward(&self) -> bool {
        !self.forward.is_empty()
    }

    /// Where to go back to. `open` gives a stop as it can be gone to now,
    /// or None when it is gone (a closed slide's Viewer); those are skipped.
    /// It is given what was on the canvas there too.
    pub fn take_back(
        &mut self,
        open: impl FnMut(&Stop, Option<&Canvas>) -> Option<Stop>,
    ) -> Option<Stop> {
        let to = next(&mut self.back, self.last.as_ref(), open)?;
        self.forward.extend(self.last.replace(Left::at(&to)));
        self.stepping = true;
        Some(to)
    }

    /// Where to go forward to, as [`Nav::take_back`].
    pub fn take_forward(
        &mut self,
        open: impl FnMut(&Stop, Option<&Canvas>) -> Option<Stop>,
    ) -> Option<Stop> {
        let to = next(&mut self.forward, self.last.as_ref(), open)?;
        self.back.extend(self.last.replace(Left::at(&to)));
        self.stepping = true;
        Some(to)
    }
}

/// The latest of `stops` that is open and isn't where the app already is.
fn next(
    stops: &mut Vec<Left>,
    last: Option<&Left>,
    mut open: impl FnMut(&Stop, Option<&Canvas>) -> Option<Stop>,
) -> Option<Stop> {
    while let Some(s) = stops.pop() {
        if let Some(s) = open(&s.stop, s.canvas.as_ref())
            && Some(&s) != last.map(|l| &l.stop)
        {
            return Some(s);
        }
    }
    None
}

/// What the rail asks of the window, beside going to a place.
pub enum RailAction {
    Settings,
}

/// What the rail needs to know.
pub struct RailState {
    pub place: Place,
    /// Places that can be gone to now, with the reason for those that
    /// cannot.
    pub blocked: Vec<(Place, &'static str)>,
    /// Places left out of this build (the Data catalog in the browser).
    pub absent: Vec<Place>,
    /// Cases waiting in My work, for the badge on Work.
    pub waiting: usize,
    /// The Help panel is open.
    pub help: bool,
}

const RAIL_WIDTH: f32 = 68.0;

/// What the person is doing with the open slide. The tabs over the slide
/// pick it, and it decides what the card on the left holds. (Commands and
/// agents call these modes; `slide` and `explore` are the first names Look
/// and Cells had.)
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Slide,
    Annotate,
    Explore,
    Compare,
    Review,
    Figure,
}

impl Mode {
    pub const ALL: [Mode; 6] = [
        Mode::Slide,
        Mode::Annotate,
        Mode::Explore,
        Mode::Compare,
        Mode::Review,
        Mode::Figure,
    ];

    /// The tabs over the slide. Figure mode is a window, opened from its
    /// menu or by name.
    pub const TASKS: [Mode; 5] = [
        Mode::Slide,
        Mode::Annotate,
        Mode::Explore,
        Mode::Compare,
        Mode::Review,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Mode::Slide => "slide",
            Mode::Annotate => "annotate",
            Mode::Explore => "explore",
            Mode::Compare => "compare",
            Mode::Review => "review",
            Mode::Figure => "figure",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Mode::Slide => "Look",
            Mode::Annotate => "Annotate",
            Mode::Explore => "Cells",
            Mode::Compare => "Compare",
            Mode::Review => "Review",
            Mode::Figure => "Figure",
        }
    }

    /// The title of the task's card.
    pub fn title(self) -> &'static str {
        match self {
            Mode::Slide | Mode::Figure | Mode::Review => "On this slide",
            Mode::Annotate => "Annotations",
            Mode::Explore => "Cells",
            Mode::Compare => "Compare slides",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Mode::Slide => crate::icons::EYE,
            Mode::Annotate => crate::icons::PENCIL,
            Mode::Explore => crate::icons::CELLS,
            Mode::Compare => crate::icons::COLUMNS,
            Mode::Review => crate::icons::CHECK_CIRCLE,
            Mode::Figure => crate::icons::IMAGES,
        }
    }

    pub fn about(self) -> &'static str {
        match self {
            Mode::Slide => "What is on the slide: annotations, cells and channels",
            Mode::Annotate => "Draw and label regions",
            Mode::Explore => "Cell types, marker gates, selections and plots",
            Mode::Compare => "Slides side by side in linked panes",
            Mode::Review => "Work through the cases a workflow hands you",
            Mode::Figure => "Build a multipanel figure from views of your slides",
        }
    }

    /// By id, or by the name on its tab.
    pub fn parse(s: &str) -> Option<Mode> {
        Mode::ALL.into_iter().find(|m| m.id() == s).or(match s {
            "look" => Some(Mode::Slide),
            "cells" => Some(Mode::Explore),
            _ => None,
        })
    }
}

/// A project slide dragged from the slides drawer onto a pane.
#[derive(Clone, Debug)]
pub struct DraggedSlide {
    pub id: String,
}

/// The task tabs. `why_not` says why a task can't be chosen now (shown on
/// hover), or `None` when it can. Short of room, only the chosen task keeps
/// its word.
pub fn task_tabs(
    ui: &mut Ui,
    now: Mode,
    compact: bool,
    why_not: impl Fn(Mode) -> Option<&'static str>,
    pending: &mut Vec<Edit>,
) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        let style = ui.visuals_mut();
        style.selection.bg_fill = tokens::ACCENT;
        style.selection.stroke.color = tokens::ON_ACCENT;
        for m in Mode::TASKS {
            let on = m == now;
            let why = why_not(m);
            let text: egui::WidgetText = if compact && !on {
                crate::icons::icon(m.icon()).into()
            } else {
                crate::icons::with_label(ui, m.icon(), m.label())
            };
            let b = egui::Button::selectable(on, text)
                .corner_radius(8.0)
                .min_size(egui::vec2(34.0, 32.0));
            let r = ui.add_enabled(why.is_none() || on, b);
            r.widget_info(|| {
                WidgetInfo::selected(Role::Button, why.is_none() || on, on, m.label())
            });
            let r = match why {
                Some(w) if !on => r.on_disabled_hover_text(w),
                _ => r.on_hover_text(m.about()),
            };
            if r.clicked() && !on {
                pending.push(("view.mode", json!({ "mode": m.id() })));
            }
        }
    });
}

/// The width [`find_anything`] needs when only its icon fits.
pub const FIND_ROOM: f32 = 48.0;

/// The search that finds every command, in the title or menu bar.
pub fn find_anything(ui: &mut Ui, compact: bool, pending: &mut Vec<Edit>) {
    let key = ui.ctx().format_shortcut(&egui::KeyboardShortcut::new(
        egui::Modifiers::COMMAND,
        egui::Key::K,
    ));
    let text: egui::WidgetText = if compact {
        crate::icons::icon(crate::icons::MAGNIFYING_GLASS).into()
    } else {
        crate::icons::with_label(ui, crate::icons::MAGNIFYING_GLASS, "Find anything")
    };
    let mut b = egui::Button::new(text).min_size(egui::vec2(0.0, 26.0));
    if !compact {
        b = b.shortcut_text(&key);
    }
    let r = ui
        .add(b)
        .on_hover_text(format!("Type what you want to do and run it ({key})"));
    r.widget_info(|| WidgetInfo::labeled(Role::Button, true, "Find anything"));
    if r.clicked() {
        pending.push(("go.find-command", json!({})));
    }
}

/// The rail: the places at the top, Settings and Help at the foot. Going
/// to a place runs its `go.*` command, as the Go menu and agents do.
pub fn rail(ui: &mut Ui, s: &RailState, pending: &mut Vec<Edit>) -> Option<RailAction> {
    let mut action = None;
    egui::Panel::left("rail")
        .resizable(false)
        .exact_size(RAIL_WIDTH)
        .frame(
            egui::Frame::new()
                .fill(tokens::BG_SUNKEN)
                .inner_margin(egui::Margin::symmetric(4, 8)),
        )
        .show(ui, |ui| {
            ui.vertical_centered(|ui| {
                for p in Place::ALL {
                    if s.absent.contains(&p) {
                        continue;
                    }
                    let blocked = s.blocked.iter().find(|(b, _)| *b == p).map(|(_, why)| *why);
                    let badge = (p == Place::Work && s.waiting > 0).then_some(s.waiting);
                    let r = rail_button(
                        ui,
                        p.icon(),
                        p.label(),
                        s.place == p,
                        blocked.is_none(),
                        badge,
                    );
                    let r = match blocked {
                        Some(why) => r.on_disabled_hover_text(why),
                        None => r.on_hover_text(p.about()),
                    };
                    if r.clicked() {
                        pending.push((go_id(p), json!({})));
                    }
                }
            });
            ui.with_layout(egui::Layout::bottom_up(egui::Align::Center), |ui| {
                let help = rail_button(ui, crate::icons::QUESTION, "Help", s.help, true, None)
                    .on_hover_text("Help for this screen, from the manual (F1)");
                if help.clicked() {
                    pending.push(("help.panel", json!({})));
                }
                let settings = rail_button(ui, crate::icons::GEAR, "Settings", false, true, None)
                    .on_hover_text("Viewer preferences, the local server and agents");
                if settings.clicked() {
                    action = Some(RailAction::Settings);
                }
            });
        });
    action
}

/// One place on the rail: an icon over its name, highlighted when it is
/// the place shown. Screen readers and UI tests know it by its name.
fn rail_button(
    ui: &mut Ui,
    icon: &str,
    label: &str,
    selected: bool,
    enabled: bool,
    badge: Option<usize>,
) -> egui::Response {
    let size = egui::vec2(RAIL_WIDTH - 8.0, 52.0);
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, r) = ui.allocate_exact_size(size, sense);
    r.widget_info(|| WidgetInfo::selected(Role::Button, enabled, selected, label));
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        let fill = if selected {
            tokens::ACCENT_BG
        } else if r.hovered() && enabled {
            tokens::CONTROL
        } else {
            Color32::TRANSPARENT
        };
        p.rect_filled(rect, tokens::RADIUS_LARGE, fill);
        let colour = if selected {
            tokens::TEXT
        } else if enabled {
            tokens::TEXT_SECONDARY
        } else {
            tokens::TEXT_WEAK.gamma_multiply(0.6)
        };
        let icon_pos = rect.center_top() + egui::vec2(0.0, 17.0);
        p.text(
            icon_pos,
            egui::Align2::CENTER_CENTER,
            icon,
            egui::FontId::new(21.0, egui::FontFamily::Name(crate::icons::FAMILY.into())),
            colour,
        );
        p.text(
            rect.center_bottom() - egui::vec2(0.0, 10.0),
            egui::Align2::CENTER_CENTER,
            label,
            egui::FontId::proportional(tokens::SMALL_SIZE),
            colour,
        );
        if let Some(n) = badge {
            let text = if n > 99 {
                "99+".to_owned()
            } else {
                n.to_string()
            };
            let at = icon_pos + egui::vec2(12.0, -9.0);
            let galley = p.layout_no_wrap(text, egui::FontId::proportional(10.0), Color32::WHITE);
            let w = (galley.size().x + 8.0).max(16.0);
            let pill = egui::Rect::from_center_size(at, egui::vec2(w, 15.0));
            p.rect_filled(pill, 7.5, tokens::ACCENT_STRONG);
            p.galley(pill.center() - galley.size() / 2.0, galley, Color32::WHITE);
        }
    }
    r
}

/// One step of the breadcrumb: its words, and the command it runs when
/// clicked (none for the last step, which is where you are).
pub struct Crumb {
    pub text: String,
    pub go: Option<&'static str>,
}

/// "Add to" the open project, beside the breadcrumb of a slide that was
/// opened by itself.
#[cfg(not(target_arch = "wasm32"))]
pub fn add_to_project(ui: &mut Ui, project: &str, pending: &mut Vec<Edit>) {
    ui.add_space(8.0);
    let r = ui.small_button(format!("Add to {}", short(project)));
    if r.on_hover_text(format!(
        "This slide is open by itself. Add it to {project} and carry on there."
    ))
    .clicked()
    {
        pending.push(("catalog.add-open", json!({})));
    }
}

/// Back and forward, then the breadcrumb. Back and forward run
/// `go.back` and `go.forward`. It takes `room` at most: the last step, the
/// slide, shortens first.
pub fn breadcrumb(
    ui: &mut Ui,
    crumbs: &[Crumb],
    room: f32,
    back: bool,
    forward: bool,
    pending: &mut Vec<Edit>,
) {
    /// The least a step takes, and the mark before it.
    const LEAST: f32 = 30.0;
    const MARK: f32 = 20.0;
    let end = ui.cursor().left() + room;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        let arrow = |ui: &mut Ui, code: &str, name: &str, enabled: bool, hover: &str| {
            let r = ui.add_enabled(
                enabled,
                egui::Button::new(crate::icons::icon(code)).frame(false),
            );
            r.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, name));
            r.on_hover_text(hover)
        };
        if arrow(ui, crate::icons::CARET_LEFT, "Back", back, "Back (⌘[)").clicked() {
            pending.push(("go.back", json!({})));
        }
        if arrow(
            ui,
            crate::icons::CARET_RIGHT,
            "Forward",
            forward,
            "Forward (⌘])",
        )
        .clicked()
        {
            pending.push(("go.forward", json!({})));
        }
        ui.add_space(8.0);
        ui.spacing_mut().item_spacing.x = 6.0;
        for (i, c) in crumbs.iter().enumerate() {
            let text = short(&c.text);
            if i > 0 {
                ui.label(RichText::new("›").color(tokens::TEXT_WEAK));
            }
            let after = (crumbs.len() - i - 1) as f32 * (LEAST + MARK);
            let most = (end - ui.cursor().left() - after).max(LEAST);
            let last = i + 1 == crumbs.len();
            ui.scope(|ui| {
                ui.set_max_width(most);
                let text = RichText::new(&text);
                match c.go {
                    Some(id) if !last => {
                        let b = egui::Button::new(text.color(tokens::TEXT_SECONDARY));
                        if ui.add(b.frame(false).truncate()).clicked() {
                            pending.push((id, json!({})));
                        }
                    }
                    _ if last => {
                        ui.add(egui::Label::new(text.strong()).truncate())
                            .on_hover_text(&c.text);
                    }
                    _ => {
                        ui.add(egui::Label::new(text.color(tokens::TEXT_SECONDARY)).truncate());
                    }
                }
            });
        }
    });
}

/// A breadcrumb step's words, cut to fit beside the tools.
fn short(text: &str) -> String {
    const MAX: usize = 36;
    if text.chars().count() <= MAX {
        text.to_owned()
    } else {
        let head: String = text.chars().take(MAX - 1).collect();
        format!("{head}…")
    }
}

/// The command that goes to a place.
pub fn go_id(p: Place) -> &'static str {
    match p {
        Place::Home => "go.home",
        Place::Projects => "go.projects",
        Place::Viewer => "go.viewer",
        Place::Catalog => "go.catalog",
        Place::Work => "go.work",
    }
}

/// The Go menu: one command per place, back and forward.
pub struct NavCommands;

impl Extension for NavCommands {
    fn name(&self) -> &'static str {
        "nav"
    }

    fn register(&self, r: &mut Registry) {
        r.add(
            Command::with_args(
                "help.panel",
                "Help for this screen",
                Menu::Go,
                json!({"type": "object", "properties": {
                    "page": {"type": "string", "enum": ["here", "getting-around"],
                             "description": "here: the page for the place or Viewer mode shown (default); getting-around: the overview"},
                    "close": {"type": "boolean"}
                }}),
                |v, args| {
                    if args["close"].as_bool() == Some(true) {
                        return v.go("help/close");
                    }
                    match args["page"].as_str() {
                        Some("getting-around") => v.go("help/getting-around"),
                        Some("here") => v.go("help/here"),
                        Some(p) => Err(format!("no help page {p}: here or getting-around")),
                        None => v.go("help/toggle"),
                    }
                },
            )
            .shortcut(Modifiers::NONE, Key::F1)
            .describe("Show or hide the Help panel: the manual's page for the place or Viewer mode shown (Projects, Compare, Explore, Figure, Review mode, Work…), bundled with the app, with a link to the manual online."),
        );
        r.add(
            Command::new("go.find-command", "Find anything…", Menu::Go, |v| {
                let _ = v.go("palette");
            })
            .shortcut(Modifiers::COMMAND, Key::K)
            .describe("Open command search (⌘K): type what you want to do and run the command, including ones with no menu item."),
        );
        r.add(
            Command::with_args(
                "view.mode",
                "Viewer mode",
                Menu::View,
                json!({"type": "object", "properties": {
                    "mode": {"type": "string", "enum": Mode::ALL.map(Mode::id),
                             "description": "slide (Look), annotate, explore (Cells), compare, review or figure"}
                }, "required": ["mode"]}),
                |v, args| {
                    let m = args["mode"].as_str().ok_or("mode is required")?;
                    v.go(&format!("mode/{m}"))
                },
            )
            // The switcher is its menu; a menu item can't say which mode.
            .hidden()
            .describe("Switch what the Viewer does with the open slide, as its task tabs do: slide (Look: annotations, cells and channels), annotate (drawing tools, classes and the list of shapes), explore (Cells: types, gates, selections, populations and plots), compare (linked panes side by side, with the project's slides to drag into them), review (work through the cases handed to you) or figure (Figure mode). Leaving a mode closes its panes and panels. go.where reports the mode."),
        );
        let place = |id: &'static str,
                     label: &'static str,
                     key: Key,
                     to: &'static str,
                     describe: &'static str| {
            Command::with_args(
                id,
                label,
                Menu::Go,
                json!({"type": "object"}),
                move |v, _| v.go(to),
            )
            .shortcut(Modifiers::COMMAND, key)
            .describe(describe)
        };
        r.add(place(
            "go.home",
            "Home",
            Key::Num1,
            "home",
            "Show Home: the last slide to continue with, My work, projects from every source, recent slides and the servers. The open slide and project stay open underneath.",
        ));
        r.add(
            Command::with_args(
                "go.projects",
                "Projects",
                Menu::Go,
                json!({"type": "object", "properties": {
                    "tab": {"type": "string", "enum": crate::project_tabs::Tab::ALL.map(|t| t.id()),
                            "description": "The project tab to show; leave out to keep the one shown last"}
                }}),
                |v, args| match args["tab"].as_str() {
                    Some(t) => v.go(&format!("projects/{t}")),
                    None => v.go("projects"),
                },
            )
            .shortcut(Modifiers::COMMAND, Key::Num2)
            .describe("Show the open project's browser, or the slide library when no project is open. A project has tabs: slides, results (numbers analysis and checks wrote on each slide), figures made from its slides, reader studies using it, workflows with their progress, and details. The slide library has slides, results and details."),
        );
        r.add(place(
            "go.viewer",
            "Viewer",
            Key::Num3,
            "viewer",
            "Show the open slide. Fails when no slide is open.",
        ));
        #[cfg(not(target_arch = "wasm32"))]
        r.add(place(
            "go.catalog",
            "Catalog",
            Key::Num4,
            "catalog",
            "Show the Data catalog of public datasets.",
        ));
        r.add(place(
            "go.work",
            "Work",
            Key::Num5,
            "work",
            "Show My work: every case handed to you, on this computer and on each signed-in server.",
        ));
        r.add(
            Command::with_args(
                "go.back",
                "Back",
                Menu::Go,
                json!({"type": "object"}),
                |v, _| v.go("back"),
            )
            .shortcut(Modifiers::COMMAND, Key::OpenBracket)
            .describe("Go back to the place, or the Viewer's task, shown before this one, with the slide or project that was open there. Undoes no change to your data."),
        );
        r.add(
            Command::with_args(
                "go.forward",
                "Forward",
                Menu::Go,
                json!({"type": "object"}),
                |v, _| v.go("forward"),
            )
            .shortcut(Modifiers::COMMAND, Key::CloseBracket)
            .describe("Go forward again after going back."),
        );
        r.add(
            Command::with_args(
                "go.where",
                "Where am I",
                Menu::Go,
                json!({"type": "object"}),
                |v, _| Ok(v.place()),
            )
            .read_only()
            .hidden()
            .describe("The place shown (home, projects, viewer, catalog or work), the places that can be gone to now, and whether back and forward lead anywhere."),
        );
    }
}

/// The JSON `go.where` returns.
pub fn where_json(now: Place, open: impl Fn(Place) -> bool, nav: &Nav) -> Value {
    json!({
        "place": now.id(),
        "can_go": Place::ALL.into_iter().filter(|p| open(*p)).map(Place::id).collect::<Vec<_>>(),
        "back": nav.can_go_back(),
        "forward": nav.can_go_forward(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(place: Place) -> Stop {
        Stop {
            place,
            mode: None,
            open: None,
        }
    }

    /// As it was, whatever it was.
    fn any(s: &Stop, _: Option<&Canvas>) -> Option<Stop> {
        Some(s.clone())
    }

    fn task(mode: Mode) -> Stop {
        Stop {
            place: Place::Viewer,
            mode: Some(mode),
            open: None,
        }
    }

    #[test]
    fn history_steps_back_and_forward() {
        let mut n = Nav::default();
        n.observe(at(Place::Home), None);
        n.observe(at(Place::Projects), None);
        n.observe(at(Place::Viewer), None);
        assert!(n.can_go_back());
        assert_eq!(n.take_back(any), Some(at(Place::Projects)));
        n.observe(at(Place::Projects), None);
        assert_eq!(n.take_back(any), Some(at(Place::Home)));
        n.observe(at(Place::Home), None);
        assert!(!n.can_go_back());
        assert_eq!(n.take_forward(any), Some(at(Place::Projects)));
        n.observe(at(Place::Projects), None);
        // A new place drops the forward history.
        n.observe(at(Place::Work), None);
        assert!(!n.can_go_forward());
        assert_eq!(n.take_back(any), Some(at(Place::Projects)));
    }

    #[test]
    fn history_steps_through_tasks() {
        let mut n = Nav::default();
        n.observe(at(Place::Home), None);
        n.observe(task(Mode::Slide), None);
        n.observe(task(Mode::Annotate), None);
        assert_eq!(n.take_back(any), Some(task(Mode::Slide)));
        n.observe(task(Mode::Slide), None);
        assert_eq!(n.take_forward(any), Some(task(Mode::Annotate)));
        n.observe(task(Mode::Annotate), None);
        // A task that can't be chosen now is skipped.
        assert_eq!(
            n.take_back(|s, _| (s.mode != Some(Mode::Slide)).then(|| s.clone())),
            Some(at(Place::Home))
        );
    }

    #[test]
    fn swapping_a_slide_for_a_scan_is_not_a_step() {
        let mut n = Nav::default();
        n.observe(task(Mode::Slide), None);
        n.observe(at(Place::Viewer), None);
        n.observe(task(Mode::Slide), None);
        assert!(!n.can_go_back());
    }

    /// #944: the next slide in the strip is no step, and Back is to the
    /// slide that was on screen when the Viewer was left.
    #[test]
    fn a_stop_is_the_slide_shown_last() {
        let slide = |id: &str| Stop {
            open: Some(Opened::Address(id.into())),
            ..task(Mode::Slide)
        };
        let mut n = Nav::default();
        n.observe(slide("a"), None);
        n.observe(slide("b"), None);
        assert!(!n.can_go_back());
        n.observe(at(Place::Home), None);
        n.observe(slide("c"), None);
        assert_eq!(n.take_back(any), Some(at(Place::Home)));
        n.observe(at(Place::Home), None);
        assert_eq!(n.take_back(any), Some(slide("b")));
    }

    #[test]
    fn back_skips_places_that_are_gone() {
        let mut n = Nav::default();
        n.observe(at(Place::Viewer), None);
        n.observe(at(Place::Home), None);
        // The slide was closed: there is no Viewer to go back to.
        assert_eq!(
            n.take_back(|s, _| (s.place != Place::Viewer).then(|| s.clone())),
            None
        );
    }

    #[test]
    fn opening_something_leaves_home() {
        let mut n = Nav {
            home: true,
            ..Default::default()
        };
        n.follow(Shown::default());
        n.follow(Shown::default());
        assert!(n.home);
        n.follow(Shown {
            slide: Some("a.svs".into()),
            ..Default::default()
        });
        assert!(!n.home);
    }
}
