//! Guided demos: a workflow walked through step by step in the real app, on
//! public slides that are downloaded the first time.
//!
//! A demo is a TOML file in `guides/`. Each step says what is going on, what
//! to do and what should then be seen, names the control to press the way a
//! screen reader would, and says how Patina's state shows that it was done.
//! That one file drives three things: the card over the app
//! ([`crate::viewer`]'s `guide` module), the test that plays every demo
//! (`tests/guides.rs`), and the animated pictures for the manual
//! (`patina --record-guide`). A control that is renamed or moved away fails
//! the test before it strands a person.
//!
//! Every workflow in `workflows/` needs a demo, or a line in [`NO_DEMO_YET`].

use std::collections::BTreeMap;
use std::sync::OnceLock;

use egui::{Key, KeyboardShortcut, Modifiers};
use patina_analysis::fetch::FileEntry;
use patina_api::{Command, Extension, Menu, Registry, Value, json};
use serde::Deserialize;

/// The demos, in the order they are listed.
const FILES: &[(&str, &str)] = &[
    ("alignment", include_str!("../../../guides/alignment.toml")),
    (
        "alignment-refused",
        include_str!("../../../guides/alignment-refused.toml"),
    ),
    (
        "alignment-bent",
        include_str!("../../../guides/alignment-bent.toml"),
    ),
    (
        "slide-qc-good",
        include_str!("../../../guides/slide-qc-good.toml"),
    ),
    (
        "slide-qc-damaged",
        include_str!("../../../guides/slide-qc-damaged.toml"),
    ),
    (
        "slide-qc-sort",
        include_str!("../../../guides/slide-qc-sort.toml"),
    ),
    (
        "mxif-qc-fibre",
        include_str!("../../../guides/mxif-qc-fibre.toml"),
    ),
    (
        "phi-review-clean",
        include_str!("../../../guides/phi-review-clean.toml"),
    ),
    (
        "phi-review-writing",
        include_str!("../../../guides/phi-review-writing.toml"),
    ),
    ("anatomy", include_str!("../../../guides/anatomy.toml")),
    (
        "anatomy-refused",
        include_str!("../../../guides/anatomy-refused.toml"),
    ),
];

/// Every slide the demos open, with its size and checksum. The app does not
/// carry the slides: a demo's own are downloaded when it is first started.
/// See `guides/slides/README.md` for where they come from.
const SLIDES: &str = include_str!("../../../guides/slides/index.toml");

/// Where the slides are published: this repository.
const PUBLISHED: &str = "https://raw.githubusercontent.com/jim-bo/patina/main/guides/slides";

/// Where to get the slides: `PATINA_GUIDE_SLIDES` (a folder or a URL that
/// holds them, for a computer without internet access) or the repository.
pub fn slide_source() -> String {
    std::env::var("PATINA_GUIDE_SLIDES")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| PUBLISHED.to_owned())
}

fn slide_index() -> &'static [FileEntry] {
    #[derive(Deserialize)]
    struct Index {
        slides: Vec<FileEntry>,
    }
    static ALL: OnceLock<Vec<FileEntry>> = OnceLock::new();
    ALL.get_or_init(|| match toml::from_str::<Index>(SLIDES) {
        Ok(i) => i.slides,
        Err(e) => {
            log::error!("guides/slides/index.toml: {e}");
            Vec::new()
        }
    })
}

/// The files `g` opens.
pub fn slide_files(g: &Guide) -> Result<Vec<FileEntry>, String> {
    let find = |n: &str| slide_index().iter().find(|f| f.name == n).cloned();
    let slides = g.slides.iter().map(|s| &s.file);
    slides
        .chain(g.scan.iter().map(|s| &s.file))
        .map(|n| find(n).ok_or(format!("no demo slide {n}")))
        .collect()
}

/// Workflow templates that were there before demos were asked for. Take a
/// line out when its demo is written; do not add one for a new workflow.
#[cfg(test)]
const NO_DEMO_YET: &[&str] = &[
    "cyclic-multiplex",
    "debris-cleanup",
    "he-tumour",
    "mif-immunoprofile",
    "tissue-teach",
];

/// Folds the guide's card away, and opens it again.
pub const FOLD_KEY: KeyboardShortcut =
    KeyboardShortcut::new(Modifiers::COMMAND.plus(Modifiers::SHIFT), Key::G);

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Guide {
    #[allow(dead_code)]
    pub schema: u32,
    pub id: String,
    pub title: String,
    /// What it belongs to; demos are listed by it.
    pub area: String,
    /// The workflow template in `workflows/` it shows, if any.
    #[serde(default)]
    #[cfg_attr(not(test), allow(dead_code))]
    pub workflow: Option<String>,
    pub about: String,
    pub minutes: u32,
    /// Where the slides come from, and their licence.
    pub credit: String,
    #[serde(default)]
    pub slides: Vec<GuideSlide>,
    /// The scan it opens, instead of a slide.
    #[serde(default)]
    pub scan: Option<GuideScan>,
    /// Its project is in a slide library of the demo's own rather than in a
    /// file: My work, PHI review and workflow runs are for library projects.
    #[serde(default)]
    pub library: bool,
    /// Check the slides for PHI, as Patina does with every slide added.
    #[serde(default)]
    pub phi_check: bool,
    /// The name of the slide open at the start.
    #[serde(default)]
    pub open: String,
    /// What patina.bio needs to offer the demo in the browser
    /// (`deploy/cloudflare/scripts/guides.py`).
    #[serde(default)]
    #[allow(dead_code)]
    pub web: Option<toml::Value>,
    pub steps: Vec<Step>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GuideSlide {
    pub file: String,
    pub name: String,
}

/// A CT series, zipped: its slices in `scan/`, and in `outlines.dcm` the
/// anatomy the network drew on it beforehand, so that a demo need not
/// download the network.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GuideScan {
    pub file: String,
    /// Leave out this slice, counted from 1: a scan with a slice missing.
    #[serde(default)]
    pub leave_out: Option<usize>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Step {
    pub title: String,
    /// What is going on, and why.
    #[serde(default)]
    pub say: String,
    /// What to do, naming the control in bold.
    #[serde(default, rename = "do")]
    pub act: String,
    /// The controls to press, in order, by name. The last one on screen is
    /// pointed at, so a menu comes first and its entry after it. Where
    /// several have one name, "Keep #2" is the second from the top.
    #[serde(default)]
    pub click: Vec<String>,
    #[serde(default)]
    pub drag: Option<DragTo>,
    #[serde(default)]
    pub on_slide: Option<OnSlide>,
    /// A command that does the step, where the control cannot be pointed
    /// at: the Mac's menu bar is not part of the window.
    #[serde(default)]
    pub command: Option<String>,
    /// How the state shows the step was done. Without it, the person says so
    /// with Next.
    #[serde(default)]
    pub done: BTreeMap<String, toml::Value>,
    /// What must hold once it is done; if not, the guide says the app is
    /// wrong.
    #[serde(default)]
    pub expect: BTreeMap<String, toml::Value>,
    #[serde(default)]
    pub expect_say: String,
    /// What the person should see now. The guide waits for Next.
    #[serde(default)]
    pub see: String,
    /// The step's keys that differ in the browser, where controls have
    /// other names; `phone` in it holds those that differ on a phone.
    #[serde(default)]
    #[allow(dead_code)]
    pub web: Option<toml::Value>,
}

impl Step {
    /// The step has something to do in the app, not only to read.
    pub fn acts(&self) -> bool {
        !self.click.is_empty()
            || self.drag.is_some()
            || self.on_slide.is_some()
            || self.command.is_some()
    }
}

/// Drag the control named `from` onto a pane.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DragTo {
    pub from: String,
    pub pane: usize,
}

/// Something to do on the slide itself. Places are fractions of the pane.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OnSlide {
    #[serde(default)]
    pub pane: usize,
    pub how: How,
    pub at: [f32; 2],
    #[serde(default)]
    pub to: Option<[f32; 2]>,
    /// How far to scroll for `zoom`, in points; 250 without it.
    #[serde(default)]
    pub by: Option<f32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum How {
    /// Move the pointer from `at` to `to`.
    Point,
    /// Scroll to zoom in at `at`.
    Zoom,
}

/// Every demo.
pub fn all() -> &'static [Guide] {
    static ALL: OnceLock<Vec<Guide>> = OnceLock::new();
    ALL.get_or_init(|| {
        let mut out = Vec::new();
        for (id, text) in FILES {
            match toml::from_str::<Guide>(text) {
                Ok(g) => out.push(g),
                Err(e) => log::error!("guides/{id}.toml: {e}"),
            }
        }
        out
    })
}

pub fn find(id: &str) -> Result<&'static Guide, String> {
    all().iter().find(|g| g.id == id).ok_or_else(|| {
        let ids: Vec<&str> = all().iter().map(|g| g.id.as_str()).collect();
        format!("no guided demo {id}: {}", ids.join(", "))
    })
}

/// The value at `path` ("compare.panes.1.name"); null where there is none.
fn at<'a>(state: &'a Value, path: &str) -> &'a Value {
    path.split('.')
        .fold(state, |v, k| match k.parse::<usize>() {
            Ok(i) if v.is_array() => &v[i],
            _ => &v[k],
        })
}

/// Whether one condition holds: a plain value to be equal to, or a table of
/// `any` (is there a value), `changed` (since the step began), `min`, `max`
/// and `count` (entries in a list).
fn holds(want: &toml::Value, now: &Value, before: &Value) -> bool {
    let num = |v: &toml::Value| v.as_float().or(v.as_integer().map(|i| i as f64));
    match want {
        toml::Value::Table(t) => t.iter().all(|(k, w)| match k.as_str() {
            "any" => w.as_bool() == Some(!now.is_null()),
            "changed" => w.as_bool() == Some(now != before),
            "min" => now.as_f64().zip(num(w)).is_some_and(|(n, w)| n >= w),
            "max" => now.as_f64().zip(num(w)).is_some_and(|(n, w)| n <= w),
            "count" => now.as_array().map(|a| a.len() as i64) == w.as_integer(),
            _ => false,
        }),
        w if num(w).is_some() => now.as_f64() == num(w),
        w => serde_json::to_value(w).is_ok_and(|w| w == *now),
    }
}

/// The first condition that does not hold, with what is there instead.
pub fn unmet(
    want: &BTreeMap<String, toml::Value>,
    now: &Value,
    before: &Value,
) -> Option<(String, Value)> {
    want.iter()
        .find(|(p, w)| !holds(w, at(now, p), at(before, p)))
        .map(|(p, _)| (p.clone(), at(now, p).clone()))
}

/// A control on screen, as a screen reader is told of it.
#[derive(Debug, Clone)]
pub struct Control {
    pub name: String,
    pub rect: egui::Rect,
    pub enabled: bool,
    pub node: egui::accesskit::NodeId,
}

/// Keeps the names and places of the controls drawn in the last frame, from
/// what egui prepares for screen readers. So a demo can point at any control
/// without the code that draws it knowing.
#[derive(Default)]
pub struct Controls {
    drawn: Vec<Control>,
    /// The control to scroll to in the next frame.
    scroll_to: Option<egui::accesskit::NodeId>,
}

impl Controls {
    /// The control called `name`; `name #2` is the second one of that name.
    pub fn find(&self, name: &str) -> Option<&Control> {
        let (name, n) = match name.rsplit_once(" #") {
            Some((name, n)) => (name, n.parse().unwrap_or(1)),
            None => (name, 1),
        };
        self.drawn.iter().filter(|c| c.name == name).nth(n - 1)
    }

    /// Scrolls the control called `name` into view, as a screen reader would:
    /// it may be further down a list or a check than the window shows.
    pub fn scroll_to(&mut self, name: &str) {
        self.scroll_to = self.find(name).map(|c| c.node);
    }
}

impl egui::Plugin for Controls {
    fn debug_name(&self) -> &'static str {
        "guide controls"
    }

    fn input_hook(&mut self, _: &egui::Context, input: &mut egui::RawInput) {
        use egui::accesskit::{Action, ActionRequest, TreeId};
        if let Some(target_node) = self.scroll_to.take() {
            let to = egui::Event::AccessKitActionRequest(ActionRequest {
                action: Action::ScrollIntoView,
                target_tree: TreeId::ROOT,
                target_node,
                data: None,
            });
            input.events.push(to);
        }
    }

    fn output_hook(&mut self, _: &egui::Context, out: &mut egui::FullOutput) {
        use egui::accesskit::Role;
        let Some(tree) = &out.platform_output.accesskit_update else {
            return;
        };
        let text = |id| {
            let (_, n) = tree.nodes.iter().find(|(i, _)| *i == id)?;
            n.label().or(n.value()).map(str::to_owned)
        };
        self.drawn.clear();
        for (node, n) in &tree.nodes {
            if !matches!(
                n.role(),
                Role::Button
                    | Role::ComboBox
                    | Role::CheckBox
                    | Role::RadioButton
                    | Role::MenuItem
                    | Role::Link
            ) {
                continue;
            }
            let name = match n.label() {
                Some(l) => Some(l.to_owned()),
                None => n.labelled_by().iter().find_map(|id| text(*id)),
            };
            if let (Some(name), Some(b)) = (name, n.bounds()) {
                let p = |x: f64, y: f64| egui::pos2(x as f32, y as f32);
                self.drawn.push(Control {
                    name,
                    rect: egui::Rect::from_min_max(p(b.x0, b.y0), p(b.x1, b.y1)),
                    enabled: !n.is_disabled(),
                    node: *node,
                });
            }
        }
    }
}

/// "Show me how", which opens the list of demos at those about `area`.
pub fn show_me(ui: &mut egui::Ui, area: &str, pending: &mut Vec<crate::annotate::Edit>) {
    if crate::in_page::why_not_here("guide.open").is_some() {
        return;
    }
    let link = ui.link("Show me how");
    if link
        .on_hover_text(format!("Guided demos: {area}, step by step"))
        .clicked()
    {
        pending.push(("guide.open", json!({ "area": area })));
    }
}

pub struct GuideCommands;

impl Extension for GuideCommands {
    fn name(&self) -> &'static str {
        "guide"
    }

    fn register(&self, r: &mut Registry) {
        r.add(
            Command::with_args(
                "guide.open",
                "Guided demos…",
                Menu::Go,
                json!({"type": "object", "properties": {
                    "area": {"type": "string", "description": "List these first: Registration, Slide QC, PHI review or Scans"}
                }}),
                |v, args| v.go(&format!("guide/open/{}", args["area"].as_str().unwrap_or(""))),
            )
            .describe("Open the list of guided demos: a workflow walked through step by step in Patina, on public slides, with the control to press pointed out."),
        );
        r.add(
            Command::with_args(
                "guide.list",
                "List guided demos",
                Menu::Go,
                json!({"type": "object", "properties": {}}),
                |_, _| {
                    Ok(json!(
                        all()
                            .iter()
                            .map(|g| json!({
                                "id": g.id, "title": g.title, "area": g.area,
                                "about": g.about, "minutes": g.minutes,
                                "steps": g.steps.len(),
                            }))
                            .collect::<Vec<_>>()
                    ))
                },
            )
            .hidden()
            .read_only()
            .describe("The guided demos: id, title, what each shows, minutes and number of steps."),
        );
        r.add(
            Command::with_args(
                "guide.start",
                "Start a guided demo",
                Menu::Go,
                json!({"type": "object", "properties": {
                    "guide": {"type": "string", "description": "A demo's id from guide.list"},
                    "play": {"type": "boolean", "description": "Do every step by itself, at reading speed, instead of waiting for the person"}
                }, "required": ["guide"]}),
                |v, args| {
                    let id = args["guide"].as_str().ok_or("give a demo's id")?;
                    let how = if args["play"].as_bool() == Some(true) { "play" } else { "start" };
                    v.go(&format!("guide/{how}/{id}"))
                },
            )
            .hidden()
            .describe("Start a guided demo from its first step, in a fresh project of its own with public slides. The open project is saved and closed. A card over the app says what to do and waits for the person to do it."),
        );
        for (id, label, to, about) in [
            (
                "guide.next",
                "Next step",
                "guide/next",
                "Go to the guided demo's next step, whether or not this one was done.",
            ),
            (
                "guide.do-step",
                "Do this step",
                "guide/do",
                "Let the guided demo do the current step itself, with a pointer the person can follow.",
            ),
            (
                "guide.close",
                "Close the guided demo",
                "guide/close",
                "End the guided demo and close its project.",
            ),
        ] {
            r.add(
                Command::with_args(
                    id,
                    label,
                    Menu::Go,
                    json!({"type": "object", "properties": {}}),
                    move |v, _| v.go(to),
                )
                .hidden()
                .describe(about),
            );
        }
        r.add(
            Command::with_args(
                "guide.fold",
                "Fold or unfold the guide",
                Menu::Go,
                json!({"type": "object", "properties": {}}),
                |v, _| v.go("guide/fold"),
            )
            .shortcut(FOLD_KEY.modifiers, FOLD_KEY.logical_key)
            .hidden()
            .describe("Fold the guided demo's card to one line, or open it again."),
        );
        r.add(
            Command::with_args(
                "guide.state",
                "Guided demo state",
                Menu::Go,
                json!({"type": "object", "properties": {}}),
                |v, _| v.go("guide/state"),
            )
            .hidden()
            .read_only()
            .describe("The guided demo that is running: its step, and whether the step is waiting, done or went wrong (with why)."),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_demo_reads_and_makes_sense() {
        assert_eq!(all().len(), FILES.len(), "a demo's file does not read");
        for (g, (id, _)) in all().iter().zip(FILES) {
            assert_eq!(g.id, *id);
            let opens = g.slides.iter().any(|s| s.name == g.open);
            assert!(opens != g.scan.is_some(), "{id}: open a slide or a scan");
            slide_files(g).unwrap();
            let of_area = all().iter().filter(|o| o.area == g.area).count();
            let runs = all().chunk_by(|a, b| a.area == b.area);
            assert!(
                runs.into_iter()
                    .any(|r| r[0].area == g.area && r.len() == of_area),
                "{id}: keep an area's demos together"
            );
            assert!(
                g.credit.contains("CC BY"),
                "{id}: say whose slides they are"
            );
            for s in &g.steps {
                let at = format!("{id}, {}", s.title);
                assert!(!s.say.is_empty() || !s.act.is_empty(), "{at}: no words");
                assert_eq!(
                    s.acts(),
                    !s.act.is_empty(),
                    "{at}: `do` needs a way to do it"
                );
                assert!(s.expect.is_empty() || !s.expect_say.is_empty(), "{at}");
                // A step that needs a paragraph to do needs a better screen.
                let words = |t: &str| t.split_whitespace().count();
                assert!(words(&s.act) <= 20, "{at}: `do` is too long");
                assert!(words(&s.say) <= 60, "{at}: `say` is too long");
            }
        }
    }

    /// A slide that was published stays as it is: an app that is out there
    /// checks it against the index it was built with. Give a changed slide a
    /// new name.
    /// Slides that only the demos of apps already out there open. They stay on
    /// `main`, where those apps download them.
    const ONLY_OLDER_APPS: &[&str] = &["demo-slide-1.svs", "demo-slide-3.svs"];

    #[test]
    fn the_slides_are_what_the_index_says() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../guides/slides");
        for f in slide_index() {
            let path = dir.join(&f.name);
            assert_eq!(
                std::fs::metadata(&path).unwrap().len(),
                f.size,
                "{}",
                f.name
            );
            let sha = patina_analysis::fetch::sha256_file(&path).unwrap();
            assert_eq!(sha, f.sha256, "{}", f.name);
        }
        let used = |n: &str| {
            let opens = |g: &Guide| {
                g.slides.iter().any(|s| s.file == n) || g.scan.iter().any(|s| s.file == n)
            };
            all().iter().any(opens)
        };
        for f in std::fs::read_dir(dir).unwrap() {
            let name = f.unwrap().file_name().to_string_lossy().into_owned();
            if [".tif", ".svs", ".zip"].iter().any(|e| name.ends_with(e)) {
                assert!(slide_index().iter().any(|f| f.name == name), "{name}");
                assert!(
                    used(&name) != ONLY_OLDER_APPS.contains(&name.as_str()),
                    "no demo opens {name}, or one does and it is in ONLY_OLDER_APPS"
                );
            }
        }
    }

    #[test]
    fn a_new_workflow_comes_with_a_demo() {
        let shown = |w: &str| all().iter().any(|g| g.workflow.as_deref() == Some(w));
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../workflows");
        for f in std::fs::read_dir(dir).unwrap() {
            let f = f.unwrap().path();
            if f.extension().is_none_or(|e| e != "toml") {
                continue;
            }
            let id = f.file_stem().unwrap().to_string_lossy().into_owned();
            // The app has no scans of a server's project to show one on.
            let excused = NO_DEMO_YET.contains(&id.as_str())
                || patina_core::workflow::SERVER_ONLY.contains(&id.as_str());
            assert!(
                shown(&id) != excused,
                "workflow {id}: write a guided demo for it in guides/ (see docs/guided-demos.md), \
                 or, if it now has one, take it out of NO_DEMO_YET"
            );
        }
    }

    #[test]
    fn conditions() {
        let c = |s: &str| toml::from_str::<BTreeMap<String, toml::Value>>(s).unwrap();
        let now = json!({"a": {"b": [1, {"c": "x"}]}, "n": 2.0, "z": null});
        let ok = |s: &str| unmet(&c(s), &now, &json!({"n": 1.0})).is_none();
        assert!(ok("'a.b.1.c' = 'x'\nn = 2"));
        assert!(ok(
            "n = { changed = true, min = 1, max = 2.5 }\nz = { any = false }"
        ));
        assert!(ok("'a.b' = { count = 2 }"));
        assert!(!ok("n = { max = 1 }"));
        assert!(!ok("z = { any = true }"));
        assert!(!ok("n = { typo = 1 }"));
        assert_eq!(unmet(&c("n = 3"), &now, &now).unwrap().1, json!(2.0));
    }
}
