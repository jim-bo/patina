//! Plays the expected behaviour of the app, one file per behaviour
//! (`tests/behaviour/*.toml`), with real pointer input on the real app. Each
//! names the rule it holds the app to (`docs/design.md`) and says for every
//! step what must follow and, with `only`, what may change at all: anything
//! else that changes is a failure. That is how a click that quietly does
//! more than it says is caught. How to write one: `docs/testing.md`.

mod common;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Once;

use egui_kittest::Harness;
use egui_kittest::kittest::NodeT;
use patina_app::{Source, StartOptions, ViewerApp};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Behaviour {
    /// The rule in `docs/design.md`, such as `PANE-2`.
    rule: String,
    title: String,
    /// The issue that reported it broken, if one did.
    #[serde(default)]
    #[allow(dead_code)]
    issue: Option<u32>,
    start: Start,
    steps: Vec<Step>,
}

/// What is open at the start: always a project, "My study", with the H&E and
/// the multiplex demo slide.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Start {
    /// The multiplex slide is open.
    Multiplex,
    /// Compare, with the multiplex slide on the left and nothing beside it.
    CompareOne,
    /// Compare, with the multiplex slide on the left and the H&E beside it.
    CompareBoth,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Step {
    /// Press the control of this name, as a screen reader says it.
    #[serde(default)]
    click: Option<String>,
    #[serde(default)]
    drag: Option<Drag>,
    /// Run a command, for what a pointer can't reach here.
    #[serde(default)]
    run: Option<Run>,
    /// What must be so afterwards.
    #[serde(default)]
    expect: BTreeMap<String, toml::Value>,
    /// The only parts of the state that may change. Without it, anything
    /// may.
    #[serde(default)]
    only: Option<Vec<String>>,
    /// Words that must be on screen, and words that must not.
    #[serde(default)]
    see: Vec<String>,
    #[serde(default)]
    not_see: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Drag {
    from: String,
    /// Right and down, in points.
    #[serde(default)]
    by: Option<[f32; 2]>,
    /// Or onto the middle of this pane.
    #[serde(default)]
    pane: Option<usize>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Run {
    command: String,
    #[serde(default)]
    args: BTreeMap<String, toml::Value>,
}

type App = Harness<'static, ViewerApp>;

fn repo(path: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(path)
}

fn settle(h: &mut App) {
    for _ in 0..4000 {
        h.step();
        if h.state().is_settled() && !h.state().automation_busy() {
            h.run_steps(4);
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    panic!("viewer did not settle: {}", h.state().state_json());
}

fn run(h: &mut App, id: &str, args: Value) -> Value {
    h.state_mut()
        .invoke(id, &args, Source::User)
        .unwrap_or_else(|e| panic!("{id}: {e}"))
}

fn begin(start: Start, dir: &Path) -> App {
    // Slides at the address of a store, but on this disk: `loc://demo/...`.
    static STORE: Once = Once::new();
    STORE.call_once(|| {
        let text = format!(
            "[[storage]]\nname = \"demo\"\nkind = \"posix\"\nroot = {:?}\n",
            repo("guides/slides").canonicalize().unwrap()
        );
        patina_slide::locations::set(patina_slide::locations::parse(&text).unwrap());
    });
    let options = StartOptions {
        config_dir: Some(dir.to_owned()),
        ..Default::default()
    };
    let mut h = Harness::builder()
        .with_size(egui::vec2(1280.0, 800.0))
        .with_pixels_per_point(1.0)
        .wgpu_setup(common::shared_gpu())
        .build_eframe(move |cc| ViewerApp::new(cc, options));
    settle(&mut h);
    run(&mut h, "project.new", json!({ "name": "My study" }));
    let paths = ["patina:demo", "patina:demo-multiplex"];
    run(&mut h, "project.add-slides", json!({ "paths": paths }));
    run(
        &mut h,
        "project.open-slide",
        json!({ "slide": "Demo multiplex" }),
    );
    if start != Start::Multiplex {
        run(&mut h, "compare.layout", json!({ "rows": 1, "cols": 2 }));
    }
    if start == Start::CompareBoth {
        run(
            &mut h,
            "compare.open",
            json!({ "pane": 1, "slide": "Demo slide" }),
        );
    }
    settle(&mut h);
    h
}

/// Everything a step could change that a person would notice: what
/// `state.get` tells an agent, the panes, the place, the slides of the open
/// project by name, and which of them is `open`. Left out is what moves by
/// itself, such as the count of tiles read.
fn look(h: &mut App) -> Value {
    let mut s = h.state().state_json();
    let state = s.as_object_mut().unwrap();
    for own in [
        "tiles_read",
        "gpu_blends",
        "gpu_channel_bytes",
        "channel_stats",
        "cursor",
    ] {
        state.remove(own);
    }
    s["place"] = run(h, "go.where", json!({}))["place"].take();
    let mut names = BTreeMap::new();
    s["slides"] = json!([]);
    if !s["project"].is_null() {
        let list = run(h, "project.list-slides", json!({}));
        for x in list["slides"].as_array().unwrap() {
            names.insert(x["id"].to_string(), x["name"].clone());
            s["slides"].as_array_mut().unwrap().push(x["name"].clone());
        }
    }
    let sorted = s["slides"].as_array_mut().unwrap();
    sorted.sort_by_key(ToString::to_string);
    let mut compare = run(h, "compare.state", json!({}));
    for (k, p) in compare["panes"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .enumerate()
    {
        // The names in the project's list, which are those on screen.
        p["name"] = names.get(&p["slide"].to_string()).cloned().into();
        if k == 0 {
            // The same as `channels` and `adjust` of the state.
            p.as_object_mut().unwrap().remove("display");
        }
    }
    s["open"] = compare["panes"][0]["name"].clone();
    s["compare"] = compare;
    s
}

/// The paths at which two states differ.
fn differences(a: &Value, b: &Value, at: &str, out: &mut Vec<String>) {
    let under = |k: &str| {
        if at.is_empty() {
            k.to_owned()
        } else {
            format!("{at}.{k}")
        }
    };
    match (a, b) {
        (Value::Object(x), Value::Object(y)) => {
            let mut keys: Vec<&String> = x.keys().chain(y.keys()).collect();
            keys.sort();
            keys.dedup();
            for k in keys {
                differences(&a[k], &b[k], &under(k), out);
            }
        }
        (Value::Array(x), Value::Array(y)) if x.len() == y.len() => {
            for (i, (x, y)) in x.iter().zip(y).enumerate() {
                differences(x, y, &under(&i.to_string()), out);
            }
        }
        _ if a != b => out.push(format!("{at}: {a} -> {b}")),
        _ => {}
    }
}

fn at<'a>(state: &'a Value, path: &str) -> &'a Value {
    path.split('.')
        .fold(state, |v, k| match k.parse::<usize>() {
            Ok(i) if v.is_array() => &v[i],
            _ => &v[k],
        })
}

/// The middle of the control called `name`.
fn control(h: &App, name: &str) -> egui::Pos2 {
    let mut names = Vec::new();
    for n in h.root().children_recursive() {
        let a = n.accesskit_node();
        let role = format!("{:?}", a.role());
        if ["Label", "Window", "GenericContainer", "Unknown"].contains(&&*role) {
            continue;
        }
        let Some(label) = a.label() else { continue };
        if label == name {
            return n.rect().center();
        }
        names.push(label.to_string());
    }
    panic!("no control called {name:?}; there are {names:?}");
}

fn on_screen(h: &App, words: &str) -> bool {
    h.root().children_recursive().any(|n| {
        let a = n.accesskit_node();
        [a.label(), a.value()]
            .into_iter()
            .flatten()
            .any(|t| t.contains(words))
    })
}

fn press(h: &mut App, from: egui::Pos2, to: egui::Pos2) {
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    h.event(egui::Event::PointerMoved(from));
    h.run_steps(3);
    h.event(button(from, true));
    // A hand holds still for a moment before it moves.
    h.run_steps(3);
    if to != from {
        for i in 1..=10 {
            h.event(egui::Event::PointerMoved(from.lerp(to, i as f32 / 10.0)));
            h.step();
        }
    }
    h.event(button(to, false));
    h.run_steps(3);
}

fn play(file: &str) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("tests/behaviour/{file}.toml"));
    let text = std::fs::read_to_string(&path).unwrap();
    let b: Behaviour = toml::from_str(&text).unwrap_or_else(|e| panic!("{file}: {e}"));
    let dir = tempfile::tempdir().unwrap();
    let mut h = begin(b.start, dir.path());
    for (i, s) in b.steps.iter().enumerate() {
        let step = format!("{} ({}: {}), step {}", b.rule, file, b.title, i + 1);
        let before = look(&mut h);
        if let Some(name) = &s.click {
            let p = control(&h, name);
            press(&mut h, p, p);
        }
        if let Some(d) = &s.drag {
            let from = control(&h, &d.from);
            let to = match (d.by, d.pane) {
                (Some([x, y]), _) => from + egui::vec2(x, y),
                (None, Some(k)) => {
                    let r = &before["compare"]["panes"][k]["rect"];
                    let r: Vec<f32> = serde_json::from_value(r.clone())
                        .unwrap_or_else(|_| panic!("{step}: no pane {k}: {}", before["compare"]));
                    egui::pos2(r[0] + r[2] / 2.0, r[1] + r[3] / 2.0)
                }
                _ => panic!("{step}: drag needs `by` or `pane`"),
            };
            press(&mut h, from, to);
        }
        if let Some(r) = &s.run {
            run(&mut h, &r.command, serde_json::to_value(&r.args).unwrap());
        }
        settle(&mut h);
        let after = look(&mut h);
        for (path, want) in &s.expect {
            let want = serde_json::to_value(want).unwrap();
            assert_eq!(*at(&after, path), want, "{step}: {path}");
        }
        if let Some(only) = &s.only {
            let mut changed = Vec::new();
            differences(&before, &after, "", &mut changed);
            changed.retain(|c| {
                let path = c.split(": ").next().unwrap();
                !only
                    .iter()
                    .any(|o| path == o || path.starts_with(&format!("{o}.")))
            });
            assert!(
                changed.is_empty(),
                "{step}: only {only:?} may change, but so did\n  {}",
                changed.join("\n  ")
            );
        }
        for w in &s.see {
            assert!(on_screen(&h, w), "{step}: {w:?} is not on screen");
        }
        for w in &s.not_see {
            assert!(!on_screen(&h, w), "{step}: {w:?} is on screen");
        }
    }
}

macro_rules! behaviours {
    ($($name:ident)*) => {
        $(#[test] fn $name() { play(stringify!($name)); })*
        const PLAYED: &[&str] = &[$(stringify!($name)),*];
    };
}

behaviours! {
    catalog_slide_opens_by_itself
    catalog_slide_is_added_when_asked
    compare_click_fills_an_empty_pane
    compare_drag_replaces_the_pane_it_lands_on
    compare_click_on_a_shown_slide_selects_its_pane
    range_slider_moves_the_handle_held
}

/// Every file is played, and names a rule of the manual.
#[test]
fn every_file_is_played_and_names_a_rule() {
    let rules = std::fs::read_to_string(repo("docs/design.md")).unwrap();
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/behaviour");
    for f in std::fs::read_dir(dir).unwrap() {
        let path = f.unwrap().path();
        let name = path.file_stem().unwrap().to_str().unwrap().to_owned();
        assert!(
            PLAYED.contains(&&*name),
            "{name}.toml is not in behaviours!"
        );
        let b: Behaviour = toml::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert!(
            rules.contains(&format!("| {} |", b.rule)),
            "{name}: docs/design.md has no rule {}",
            b.rule
        );
    }
}
