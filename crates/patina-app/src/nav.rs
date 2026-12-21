//! Getting around: the rail of places down the left of the window (Home,
//! Projects, Viewer, Catalog, Work), back and forward through the places
//! visited, and the breadcrumb that says where you are.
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

/// The most places kept to go back to.
const HISTORY: usize = 50;

/// Where the app is, and where it has been.
#[derive(Default)]
pub struct Nav {
    /// Home is shown over whatever else is open.
    pub home: bool,
    /// Work is shown over whatever else is open.
    pub work: bool,
    back: Vec<Place>,
    forward: Vec<Place>,
    last: Option<Place>,
    /// The next change of place comes from back or forward, so it is not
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
    /// Note the place shown this frame, adding the one left to the
    /// history.
    pub fn observe(&mut self, now: Place) {
        if self.last != Some(now) {
            if let Some(left) = self.last
                && !self.stepping
            {
                self.back.push(left);
                if self.back.len() > HISTORY {
                    self.back.remove(0);
                }
                self.forward.clear();
            }
            self.last = Some(now);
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

    /// The place to go back to, skipping those `open` says are gone (a
    /// closed slide's Viewer).
    pub fn take_back(&mut self, open: impl Fn(Place) -> bool) -> Option<Place> {
        while let Some(p) = self.back.pop() {
            if open(p) && Some(p) != self.last {
                if let Some(now) = self.last {
                    self.forward.push(now);
                }
                self.stepping = true;
                return Some(p);
            }
        }
        None
    }

    /// The place to go forward to, as [`Nav::take_back`].
    pub fn take_forward(&mut self, open: impl Fn(Place) -> bool) -> Option<Place> {
        while let Some(p) = self.forward.pop() {
            if open(p) && Some(p) != self.last {
                if let Some(now) = self.last {
                    self.back.push(now);
                }
                self.stepping = true;
                return Some(p);
            }
        }
        None
    }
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

/// The rail: the places at the top, Settings and Help at the foot. Going
/// to a place runs its `go.*` command, as the Go menu and agents do.
/// What the Viewer is doing with the open slide. One switcher picks it,
/// and each mode keeps one panel on the right (navigation slice 3).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Slide,
    Compare,
    Explore,
    Figure,
    Review,
}

impl Mode {
    pub const ALL: [Mode; 5] = [
        Mode::Slide,
        Mode::Compare,
        Mode::Explore,
        Mode::Figure,
        Mode::Review,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Mode::Slide => "slide",
            Mode::Compare => "compare",
            Mode::Explore => "explore",
            Mode::Figure => "figure",
            Mode::Review => "review",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Mode::Slide => "Slide",
            Mode::Compare => "Compare",
            Mode::Explore => "Explore",
            Mode::Figure => "Figure",
            Mode::Review => "Review",
        }
    }

    pub fn about(self) -> &'static str {
        match self {
            Mode::Slide => "View, annotate and adjust one slide",
            Mode::Compare => "Slides side by side in linked panes; drag slides in from the project",
            Mode::Explore => "Select cells, build populations, linked plots and density maps",
            Mode::Figure => "Build a multipanel figure from views of your slides",
            Mode::Review => "Work through the cases a workflow hands you",
        }
    }

    pub fn parse(s: &str) -> Option<Mode> {
        Mode::ALL.into_iter().find(|m| m.id() == s)
    }

    pub fn icon(self) -> &'static str {
        use crate::icons as ic;
        match self {
            Mode::Slide => ic::IMAGE,
            Mode::Compare => ic::COLUMNS,
            Mode::Explore => ic::CHART_SCATTER,
            Mode::Figure => ic::FRAME_CORNERS,
            Mode::Review => ic::CHECK_SQUARE,
        }
    }
}

/// A project slide dragged from the slides drawer onto a pane.
#[derive(Clone, Debug)]
pub struct DraggedSlide {
    pub id: String,
}

/// How the mode tabs are drawn.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ModeLook {
    /// Icon and name.
    Full,
    /// The name alone: the Mac title bar, where the tools share the row.
    Words,
    /// The icon alone, the name on hover: a narrow window.
    Icons,
}

/// The mode switcher: one segmented control, its modes as tabs (see
/// [`ModeLook`]).
/// `why_not` says why a mode can't be chosen now (shown on hover), or
/// `None` when it can. It leads the viewer's toolbar row, so the modes read
/// as the viewer's own tabs rather than squeezed in beside the menus.
pub fn mode_switch(
    ui: &mut Ui,
    now: Mode,
    look: ModeLook,
    why_not: impl Fn(Mode) -> Option<&'static str>,
    pending: &mut Vec<Edit>,
) {
    egui::Frame::new()
        .fill(tokens::BG_SUNKEN)
        .stroke(egui::Stroke::new(1.0, tokens::BORDER))
        .corner_radius(tokens::RADIUS + 1)
        .inner_margin(egui::Margin::same(1))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                // No taller than the tools beside it: the frame's border and
                // margin come out of the tabs' height.
                let sp = ui.spacing_mut();
                sp.item_spacing.x = 2.0;
                sp.button_padding = egui::vec2(8.0, 0.0);
                sp.interact_size.y -= 4.0;
                // In a right-to-left row, add them last first so they read
                // left to right.
                let mut order = Mode::ALL;
                if ui.layout().prefer_right_to_left() {
                    order.reverse();
                }
                for m in order {
                    let on = m == now;
                    let why = why_not(m);
                    let text: egui::WidgetText = match look {
                        ModeLook::Full => crate::icons::with_label(ui, m.icon(), m.label()),
                        ModeLook::Words => RichText::new(m.label()).size(13.0).into(),
                        ModeLook::Icons => crate::icons::icon(m.icon()).into(),
                    };
                    let b = egui::Button::selectable(on, text).corner_radius(tokens::RADIUS);
                    let enabled = why.is_none() || on;
                    let r = ui.add_enabled(enabled, b);
                    // Screen readers (and tests) get the plain name, not the
                    // icon's code point.
                    r.widget_info(|| WidgetInfo::selected(Role::Button, enabled, on, m.label()));
                    let r = match why {
                        Some(w) if !on => r.on_disabled_hover_text(format!("{}: {w}", m.label())),
                        _ => r.on_hover_text(format!("{}: {}", m.label(), m.about())),
                    };
                    if r.clicked() && !on {
                        pending.push(("view.mode", json!({ "mode": m.id() })));
                    }
                }
            });
        });
}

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
            p.rect_filled(pill, 7.5, tokens::ACCENT);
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

/// Back and forward, then the breadcrumb. Back and forward run
/// `go.back` and `go.forward`.
pub fn breadcrumb(
    ui: &mut Ui,
    crumbs: &[Crumb],
    back: bool,
    forward: bool,
    pending: &mut Vec<Edit>,
) {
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
            let last = i + 1 == crumbs.len();
            match c.go {
                Some(id) if !last => {
                    let r = ui.add(
                        egui::Button::new(RichText::new(&text).color(tokens::TEXT_SECONDARY))
                            .frame(false),
                    );
                    if r.clicked() {
                        pending.push((id, json!({})));
                    }
                }
                _ if last => {
                    ui.label(RichText::new(&text).strong())
                        .on_hover_text(&c.text);
                }
                _ => {
                    ui.label(RichText::new(&text).color(tokens::TEXT_SECONDARY));
                }
            }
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
            Command::new("go.find-command", "Find a command…", Menu::Go, |v| {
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
                             "description": "slide, compare, explore, figure or review"}
                }, "required": ["mode"]}),
                |v, args| {
                    let m = args["mode"].as_str().ok_or("mode is required")?;
                    v.go(&format!("mode/{m}"))
                },
            )
            // The switcher is its menu; a menu item can't say which mode.
            .hidden()
            .describe("Switch what the Viewer does with the open slide: slide (one slide with its tools), compare (linked panes side by side, with the project's slides in a drawer to drag into panes), explore (cell selection, populations and plots), figure (Figure mode) or review (review mode over the cases handed to you). Leaving a mode closes its panes and panel; each mode keeps one panel on the right. go.where reports the mode."),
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
            .describe("Go back to the place shown before this one."),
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

    #[test]
    fn history_steps_back_and_forward() {
        let mut n = Nav::default();
        n.observe(Place::Home);
        n.observe(Place::Projects);
        n.observe(Place::Viewer);
        assert!(n.can_go_back());
        assert_eq!(n.take_back(|_| true), Some(Place::Projects));
        n.observe(Place::Projects);
        assert_eq!(n.take_back(|_| true), Some(Place::Home));
        n.observe(Place::Home);
        assert!(!n.can_go_back());
        assert_eq!(n.take_forward(|_| true), Some(Place::Projects));
        n.observe(Place::Projects);
        // A new place drops the forward history.
        n.observe(Place::Work);
        assert!(!n.can_go_forward());
        assert_eq!(n.take_back(|_| true), Some(Place::Projects));
    }

    #[test]
    fn back_skips_places_that_are_gone() {
        let mut n = Nav::default();
        n.observe(Place::Viewer);
        n.observe(Place::Home);
        // The slide was closed: there is no Viewer to go back to.
        assert_eq!(n.take_back(|p| p != Place::Viewer), None);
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
