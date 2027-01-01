//! Plays the expected behaviour of the app, one file per behaviour
//! (`tests/behaviour/*.toml`), with real pointer input on the real app. Each
//! names the rule it holds the app to (`docs/design.md`) and says for every
//! step what must follow and, with `only`, what may change at all: anything
//! else that changes is a failure. That is how a click that quietly does
//! more than it says is caught. How to write one: `docs/testing.md`.

use crate::common;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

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
    issue: Option<u32>,
    /// The app does not keep to the rule yet: the step that must fail, and
    /// what happens instead. Remove it with the fix.
    #[serde(default)]
    gap: Option<Gap>,
    start: Start,
    /// The window, in points: 1280 x 800 unless given.
    #[serde(default = "laptop")]
    size: [f32; 2],
    /// Follow starts off, as in the app: an agent asks before it moves the
    /// screen, and before it does what can't be undone, and its commands
    /// arrive as an MCP client's do.
    #[serde(default)]
    agents_ask: bool,
    steps: Vec<Step>,
}

fn laptop() -> [f32; 2] {
    LAPTOP
}

const LAPTOP: [f32; 2] = [1280.0, 800.0];
/// The smallest window the Mac app allows (`main.rs`).
const SMALLEST: [f32; 2] = [720.0, 480.0];

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Gap {
    step: usize,
    today: String,
}

/// What is open at the start: always a project, "My study", with the H&E and
/// the multiplex demo slide.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Start {
    /// No project and no slide.
    Nothing,
    /// A slide file is open whose tiles are damaged: the file opens, but
    /// none of its picture can be read.
    DamagedSlide,
    /// A synthetic CT scan is open, with no slide.
    Scan,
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
    /// Press the control of this name, as a screen reader says it. Where a
    /// menu has the same name as a button, the menu is `Compare` and the
    /// button `Compare #2`, counting from the top.
    #[serde(default)]
    click: Option<String>,
    /// Rest the pointer on the control of this name, greyed or not.
    #[serde(default)]
    hover: Option<String>,
    #[serde(default)]
    double_click: Option<String>,
    #[serde(default)]
    right_click: Option<String>,
    /// Press the slide at this part of the pane (0, 0 is the top left of
    /// what the cards leave free; 1, 1 the bottom right).
    #[serde(default)]
    click_slide: Option<[f32; 2]>,
    /// Press the middle of a pane.
    #[serde(default)]
    click_pane: Option<usize>,
    /// Drag over the slide between two such places.
    #[serde(default)]
    drag_slide: Option<[[f32; 2]; 2]>,
    /// Press a key, such as `Escape` or `Cmd+Z`.
    #[serde(default)]
    key: Option<String>,
    /// Type these letters, as from a keyboard: each is a key press that a
    /// shortcut may take, and its text.
    #[serde(default, rename = "type")]
    write: Option<String>,
    /// Drop a file of this path on the window.
    #[serde(default)]
    drop: Option<PathBuf>,
    /// Let this many seconds pass.
    #[serde(default)]
    wait: Option<f32>,
    /// Look while the work this step starts is still going, instead of
    /// waiting for it to end.
    #[serde(default)]
    meanwhile: bool,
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
    /// With `agents_ask`: words of the answer the agent has by now. Empty
    /// while it must still be waiting.
    #[serde(default)]
    told: Option<String>,
}

/// An agent connected to the app, and the answer to its last call.
struct Agent {
    tx: patina_app::AgentSender,
    reply: Option<std::sync::mpsc::Receiver<String>>,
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
    /// As an AI agent would, instead of the person.
    #[serde(default)]
    agent: bool,
    /// Words of the refusal, if it must be refused.
    #[serde(default)]
    refused: Option<String>,
}

type App = Harness<'static, ViewerApp>;

fn repo(path: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(path)
}

/// Waits by the clock, not by frames: registering two slides takes most of a
/// minute on a slow machine that plays other behaviours at the same time.
fn settle(h: &mut App) {
    let start = std::time::Instant::now();
    while start.elapsed().as_secs() < 240 {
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

/// A demo slide with every tile's data blanked out, at `path`.
fn damaged_slide(path: &Path) {
    use tiff::tags::Tag;
    let mut bytes = std::fs::read(repo("guides/slides/demo-slide-1.svs")).unwrap();
    let mut tiles = Vec::new();
    let mut d = tiff::decoder::Decoder::new(std::io::Cursor::new(&bytes)).unwrap();
    loop {
        if let (Ok(at), Ok(len)) = (
            d.get_tag_u64_vec(Tag::TileOffsets),
            d.get_tag_u64_vec(Tag::TileByteCounts),
        ) {
            tiles.extend(at.into_iter().zip(len));
        }
        if !d.more_images() {
            break;
        }
        d.next_image().unwrap();
    }
    assert!(!tiles.is_empty());
    for (at, len) in tiles {
        bytes[at as usize..(at + len) as usize].fill(0);
    }
    std::fs::write(path, bytes).unwrap();
}

/// The bundled slides at the address of a store: `loc://demo/...` for the
/// catalog's behaviours, `loc://codes/...` for names. The stores are the whole
/// program's, so tests that run together share one set of them.
pub(crate) fn guide_slides_as_stores() {
    static STORES: std::sync::Once = std::sync::Once::new();
    STORES.call_once(|| {
        let slides = concat!(env!("CARGO_MANIFEST_DIR"), "/../../guides/slides");
        let slides = std::fs::canonicalize(slides).unwrap();
        let store =
            |name| format!("[[storage]]\nname = \"{name}\"\nkind = \"posix\"\nroot = {slides:?}\n");
        let text = store("demo") + &store("codes");
        patina_slide::locations::set(patina_slide::locations::parse(&text).unwrap());
    });
}

fn begin(start: Start, size: [f32; 2], agents_ask: bool, dir: &Path) -> App {
    // Slides at the address of a store, but on this disk: `loc://demo/...`.
    guide_slides_as_stores();
    let options = StartOptions {
        config_dir: Some(dir.to_owned()),
        // A tiny cell detector, so that no real model is needed.
        models: vec![repo("crates/patina-analysis/tests/fixtures")],
        agents_ask,
        attended: agents_ask,
        ..Default::default()
    };
    let mut h = Harness::builder()
        .with_size(egui::Vec2::from(size))
        .with_pixels_per_point(1.0)
        .wgpu_setup(common::shared_gpu())
        .build_eframe(move |cc| ViewerApp::new(cc, options));
    settle(&mut h);
    if start == Start::Nothing {
        return h;
    }
    if start == Start::DamagedSlide {
        let path = dir.join("damaged.svs");
        damaged_slide(&path);
        run(&mut h, "file.open-path", json!({ "target": path }));
        settle(&mut h);
        return h;
    }
    if start == Start::Scan {
        let scan = dir.join("scan");
        std::fs::create_dir_all(&scan).unwrap();
        patina_radiology::testing::write_phantom(
            &scan,
            &patina_radiology::testing::Phantom {
                slices: 8,
                size: 64,
                ..Default::default()
            },
        )
        .unwrap();
        run(&mut h, "series.open", json!({ "path": scan }));
        settle(&mut h);
        return h;
    }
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
        "still_loading",
    ] {
        state.remove(own);
    }
    let at = run(h, "go.where", json!({}));
    s["place"] = at["place"].clone();
    s["mode"] = at["mode"].clone();
    s["slides"] = json!([]);
    s["tags"] = json!([]);
    if !s["project"].is_null() {
        let list = run(h, "project.list-slides", json!({}));
        for x in list["slides"].as_array().unwrap() {
            s["slides"].as_array_mut().unwrap().push(x["name"].clone());
        }
        let tags = run(h, "project.tags", json!({}));
        let tags = tags.as_array().unwrap().iter();
        s["tags"] = tags.map(|t| t["name"].clone()).collect();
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

/// The middle of the control called `name`, which must not be greyed out.
fn control(h: &App, name: &str) -> Result<egui::Pos2, String> {
    match find(h, name)? {
        (_, true) => Err(format!("{name:?} is greyed out")),
        (pos, false) => Ok(pos),
    }
}

/// The middle of the control called `name`, and whether it is greyed out.
fn find(h: &App, name: &str) -> Result<(egui::Pos2, bool), String> {
    let (name, nth) = match name.rsplit_once(" #") {
        Some((n, k)) if k.parse::<usize>().is_ok() => (n, k.parse::<usize>().unwrap()),
        _ => (name, 1),
    };
    let mut found = Vec::new();
    let mut names = Vec::new();
    for n in h.root().children_recursive() {
        let a = n.accesskit_node();
        let role = format!("{:?}", a.role());
        if ["Label", "Window", "GenericContainer", "Unknown", "TextRun"].contains(&&*role) {
            continue;
        }
        let Some(label) = a.label() else { continue };
        if label == name && a.bounding_box().is_some() {
            found.push((n.rect().center(), a.is_disabled()));
        }
        names.push(label.to_string());
    }
    found.sort_by(|(a, _), (b, _)| a.y.total_cmp(&b.y));
    let missing = || format!("no control called {name:?} #{nth}; there are {names:?}");
    found.get(nth - 1).copied().ok_or_else(missing)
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

fn press(h: &mut App, button: egui::PointerButton, from: egui::Pos2, to: egui::Pos2) {
    let event = |pos, pressed| egui::Event::PointerButton {
        pos,
        button,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    h.event(egui::Event::PointerMoved(from));
    h.run_steps(3);
    h.event(event(from, true));
    // A hand holds still for a moment before it moves.
    h.run_steps(3);
    if to != from {
        for i in 1..=10 {
            h.event(egui::Event::PointerMoved(from.lerp(to, i as f32 / 10.0)));
            h.step();
        }
    }
    h.event(event(to, false));
    h.run_steps(3);
}

#[derive(Debug)]
struct Dropped(PathBuf);

impl egui::DroppedFile for Dropped {
    fn path(&self) -> &Path {
        &self.0
    }

    fn bytes(&self) -> Result<Vec<u8>, String> {
        std::fs::read(&self.0).map_err(|e| e.to_string())
    }
}

fn double_click(h: &mut App, pos: egui::Pos2) {
    h.event(egui::Event::PointerMoved(pos));
    h.run_steps(3);
    // `Harness::event` gives every event a frame of its own, and frames are
    // too far apart here for a double click.
    for frame in [&[true][..], &[false, true], &[false]] {
        for &pressed in frame {
            h.input_mut().events.push(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
        }
        h.step();
    }
    h.run_steps(3);
}

fn key(h: &mut App, name: &str) -> Result<(), String> {
    let (modifiers, name) = match name.split_once('+') {
        Some(("Cmd", rest)) => match rest.strip_prefix("Shift+") {
            Some(rest) => (egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, rest),
            None => (egui::Modifiers::COMMAND, rest),
        },
        Some(("Alt", rest)) => (egui::Modifiers::ALT, rest),
        _ => (egui::Modifiers::NONE, name),
    };
    let key = egui::Key::from_name(name).ok_or_else(|| format!("no key {name:?}"))?;
    h.key_press_modifiers(modifiers, key);
    h.run_steps(3);
    Ok(())
}

fn middle_of_pane(state: &Value, k: usize) -> Result<egui::Pos2, String> {
    let r = &state["compare"]["panes"][k]["rect"];
    let r: [f32; 4] = serde_json::from_value(r.clone())
        .map_err(|_| format!("no pane {k}: {}", state["compare"]))?;
    Ok(egui::pos2(r[0] + r[2] / 2.0, r[1] + r[3] / 2.0))
}

/// A place on the slide, as a part of what the cards leave free.
fn on_slide(state: &Value, [x, y]: [f32; 2]) -> egui::Pos2 {
    let r: [f32; 4] = serde_json::from_value(state["clear"].clone()).unwrap();
    egui::pos2(r[0] + x * (r[2] - r[0]), r[1] + y * (r[3] - r[1]))
}

fn act(h: &mut App, agent: &mut Option<Agent>, s: &Step, before: &Value) -> Result<(), String> {
    use egui::PointerButton::{Primary, Secondary};
    if let Some(name) = &s.click {
        let p = control(h, name)?;
        press(h, Primary, p, p);
    }
    if let Some(name) = &s.hover {
        let (p, _) = find(h, name)?;
        h.event(egui::Event::PointerMoved(p));
        // Longer than a tooltip takes to appear.
        h.run_steps(8);
    }
    if let Some(name) = &s.right_click {
        let p = control(h, name)?;
        press(h, Secondary, p, p);
    }
    if let Some(name) = &s.double_click {
        let p = control(h, name)?;
        double_click(h, p);
    }
    if let Some(at) = s.click_slide {
        let p = on_slide(before, at);
        press(h, Primary, p, p);
    }
    if let Some(k) = s.click_pane {
        let p = middle_of_pane(before, k)?;
        press(h, Primary, p, p);
    }
    if let Some([from, to]) = s.drag_slide {
        press(h, Primary, on_slide(before, from), on_slide(before, to));
    }
    if let Some(d) = &s.drag {
        let from = control(h, &d.from)?;
        let to = match (d.by, d.pane) {
            (Some([x, y]), _) => from + egui::vec2(x, y),
            (None, Some(k)) => middle_of_pane(before, k)?,
            _ => return Err("drag needs `by` or `pane`".into()),
        };
        press(h, Primary, from, to);
    }
    if let Some(name) = &s.key {
        key(h, name)?;
    }
    if let Some(text) = &s.write {
        for c in text.chars() {
            let key = egui::Key::from_name(&c.to_uppercase().to_string());
            if let Some(key) = key {
                h.key_down(key);
            }
            h.event(egui::Event::Text(c.to_string()));
            if let Some(key) = key {
                h.key_up(key);
            }
        }
        h.run_steps(3);
    }
    if let Some(r) = &s.run {
        let args = serde_json::to_value(&r.args).unwrap();
        let from = if r.agent { Source::Agent } else { Source::User };
        if let (true, Some(agent)) = (r.agent, agent) {
            let (tx, rx) = std::sync::mpsc::channel();
            let cmd = patina_app::AutomationCmd::Run(r.command.clone(), args);
            agent.tx.send((cmd, Some(tx.into()))).unwrap();
            agent.reply = Some(rx);
            h.step();
            return Ok(());
        }
        match (h.state_mut().invoke(&r.command, &args, from), &r.refused) {
            (Ok(_), None) => {}
            (Ok(_), Some(_)) => return Err(format!("{} was not refused", r.command)),
            (Err(e), Some(words)) if e.contains(&**words) => {}
            (Err(e), _) => return Err(format!("{}: {e}", r.command)),
        }
    }
    if let Some(path) = &s.drop {
        let file = std::sync::Arc::new(Dropped(path.clone()));
        h.input_mut().dropped_files.push(file);
        h.run_steps(3);
    }
    if let Some(seconds) = s.wait {
        let start = h.ctx.input(|i| i.time);
        while h.ctx.input(|i| i.time) < start + f64::from(seconds) {
            h.step();
        }
    }
    Ok(())
}

fn step(h: &mut App, agent: &mut Option<Agent>, s: &Step) -> Result<(), String> {
    let before = look(h);
    act(h, agent, s, &before)?;
    if s.meanwhile {
        h.run_steps(4);
    } else {
        settle(h);
    }
    let after = look(h);
    for (path, want) in &s.expect {
        let want = serde_json::to_value(want).unwrap();
        let is = at(&after, path);
        if *is != want {
            return Err(format!("{path} is {is}, not {want}"));
        }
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
        if !changed.is_empty() {
            let changed = changed.join("\n  ");
            return Err(format!("only {only:?} may change, but so did\n  {changed}"));
        }
    }
    if let Some(told) = &s.told {
        let reply = agent.as_ref().and_then(|a| a.reply.as_ref());
        let reply = reply.ok_or("no agent has called")?.try_recv();
        let right = match &reply {
            Ok(words) => !told.is_empty() && words.contains(&**told),
            Err(_) => told.is_empty(),
        };
        if !right {
            return Err(format!("the agent was told {reply:?}, not {told:?}"));
        }
    }
    if let Some(w) = s.see.iter().find(|w| !on_screen(h, w)) {
        return Err(format!("{w:?} is not on screen"));
    }
    if let Some(w) = s.not_see.iter().find(|w| on_screen(h, w)) {
        return Err(format!("{w:?} is on screen"));
    }
    Ok(())
}

fn play(file: &str) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("tests/behaviour/{file}.toml"));
    let text = std::fs::read_to_string(&path).unwrap();
    let b: Behaviour = toml::from_str(&text).unwrap_or_else(|e| panic!("{file}: {e}"));
    let dir = tempfile::tempdir().unwrap();
    let mut h = begin(b.start, b.size, b.agents_ask, dir.path());
    let mut agent = b.agents_ask.then(|| Agent {
        tx: h.state_mut().agent_channel(),
        reply: None,
    });
    let hold_spatial = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    struct Release(std::sync::Arc<std::sync::atomic::AtomicBool>);
    impl Drop for Release {
        fn drop(&mut self) {
            self.0.store(false, std::sync::atomic::Ordering::Release);
        }
    }
    let _release = Release(hold_spatial.clone());
    h.state_mut()
        .set_hold_spatial_read(Some(hold_spatial.clone()));
    let gap = b.gap.as_ref().map(|g| g.step);
    for (i, s) in b.steps.iter().enumerate() {
        let i = i + 1;
        hold_spatial.store(s.meanwhile, std::sync::atomic::Ordering::Release);
        match step(&mut h, &mut agent, s) {
            Ok(()) => {}
            Err(why) if gap == Some(i) => {
                println!("{} is a known gap: {why}", b.rule);
                return;
            }
            Err(why) => panic!("{} ({file}: {}), step {i}: {why}", b.rule, b.title),
        }
    }
    if let Some(g) = b.gap {
        panic!(
            "{} holds now in {file}, which says it does not ({}). Remove its `gap`, and the gap \
             in docs/design.md.",
            b.rule, g.today
        );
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
    clinical_catalog_slide_offers_a_project
    file_opens_by_itself
    file_is_added_when_asked
    file_that_fails_leaves_the_slide_open
    compare_click_fills_an_empty_pane
    compare_ends_with_another_patients_slide
    count_class_of_a_set_says_so
    count_goes_by_the_class_picked
    count_tap_on_a_dot_counts_nothing_twice
    count_cell_in_two_classes_says_so
    compare_drag_replaces_the_pane_it_lands_on
    compare_drag_replaces_the_left_pane
    compare_click_on_a_shown_slide_selects_its_pane
    range_slider_moves_the_handle_held
    nav_places_close_nothing
    nav_breadcrumb_goes_to_the_project
    nav_breadcrumb_uses_the_project_name
    nav_click_selects_double_click_opens
    nav_strip_click_opens
    note_pin_opens_its_note
    note_reply_takes_what_you_type
    nav_back_undoes_the_move_only
    nav_back_returns_to_the_task
    nav_back_returns_to_the_slide_before
    nav_back_returns_to_the_place_on_the_slide
    nav_back_brings_both_slides_back
    project_new_name_takes_what_you_type
    project_return_creates_it
    log_opens_from_the_menu
    log_opens_from_find_anything
    nav_home_title_switches_place
    nav_home_counts_slides_just_added
    view_stays_where_it_was_put
    view_task_changes_only_the_card
    view_leaving_a_task_puts_its_tool_down
    view_escape_steps_back_one_level
    ctrl_channel_button_toggles_that_channel
    pane_press_makes_it_active
    pane_zoom_bar_acts_on_the_active_pane
    pane_controls_change_their_own_slide
    pane_names_are_the_projects
    undo_brings_back_a_shape
    undo_takes_back_a_corner
    undo_takes_back_a_tag
    undo_takes_back_found_cells
    classify_says_which_classes_went
    undo_takes_back_the_last_change
    undo_brings_back_a_deleted_dataset
    undo_brings_back_cleared_cells
    view_escape_clears_picked_cells
    view_escape_keeps_an_outline_with_an_area
    view_moved_outline_offers_undo
    view_one_point_of_a_set_moves_and_goes
    nav_opening_the_open_project_closes_nothing
    project_delete_key_asks_to_remove
    undo_takes_back_a_decision_on_a_finding
    undo_menu_names_the_change
    undo_deleting_a_tag_asks_first
    undo_that_unlocks_says_so
    undo_trash_puts_a_tag_back
    undo_trash_puts_a_slide_back
    undo_deleting_a_dataset_asks_first
    dialog_escape_cancels
    message_error_stays
    message_kind_is_not_read_from_its_words
    message_nothing_to_review_is_news
    message_tile_error_says_what_to_do
    menu_greyed_item_says_why
    agent_moves_the_view_only_with_follow
    agent_keeps_your_slide_without_follow
    agent_asks_before_it_opens_a_slide
    agent_follows_once_you_say_so
    agent_hears_that_you_stay
    agent_asks_with_nothing_open
    agent_keeps_your_place_without_follow
    agent_asks_before_deleting
    agent_shows_what_it_did_with_undo
    detection_shows_progress_and_can_be_cancelled
    detection_finds_cells_in_the_region
    locked_annotation_keeps_its_class
    dialog_detection_cancel_starts_nothing
    dialog_detection_shows_only_its_own_settings
    dialog_detection_warns_of_a_slide_it_does_badly_on
    pane_linked_panes_move_together
    compare_failed_registration_says_so
    compare_two_patients_are_said_before_registering
    compare_registration_can_be_cancelled
    compare_card_says_register
    compare_unverified_registration_says_so
    compare_verified_registration_says_so
    compare_second_pane_offers_the_slides
    compare_comes_back_as_it_was
    project_remove_slides_asks_first
    review_decision_opens_the_next_case
    message_tile_error_goes_with_the_slide
    scan_has_no_slide_tools
    scan_zoom_keys_work
    visium_hd_run_opens_and_colours_by_gene
    visium_hd_catalog_runs_are_listed
    spatial_run_shows_reading_while_cells_load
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
        let row = rules
            .lines()
            .find(|l| l.starts_with(&format!("| {} |", b.rule)))
            .unwrap_or_else(|| panic!("{name}: docs/design.md has no rule {}", b.rule));
        assert!(
            b.gap.is_none() || b.issue.is_some(),
            "{name}: a gap is a bug, so file an issue and give its number as `issue`"
        );
        // The last column says what is missing.
        let listed = !row.trim_end_matches('|').trim().ends_with('|');
        assert!(
            b.gap.is_none() || listed,
            "{name}: docs/design.md lists no gap for {}",
            b.rule
        );
    }
}

/// Everything on screen that a person could read, and where controls are.
fn words(h: &App) -> Vec<String> {
    let all = h.root().children_recursive().map(|n| {
        let a = n.accesskit_node();
        let (label, value) = (a.label(), a.value());
        format!("{:?} {label:?} {value:?} {:?}", a.role(), a.toggled())
    });
    all.collect()
}

/// #1005: whatever Find anything offers does something you see: something
/// on screen changes, or a message says that there was nothing to change.
#[test]
fn everything_find_anything_offers_shows_something() {
    let mut idle: BTreeSet<&str> = BTreeSet::new();
    let mut tried: BTreeSet<&str> = BTreeSet::new();
    for start in [Start::CompareBoth, Start::Multiplex, Start::Nothing] {
        let dir = tempfile::tempdir().unwrap();
        let mut h = begin(start, LAPTOP, false, dir.path());
        for (id, why) in h.state().found_by_search() {
            // "…" can open the system's own file window, which a test can't
            // see, and would wait for.
            let label = h.state().command_label(id);
            if why.is_some() || label.ends_with('…') || !tried.insert(id) {
                continue;
            }
            // Nothing is downloaded: the models would stay on this computer,
            // and the other tests find other cells with them.
            assert_ne!(id, "analysis.download-models", "gigabytes, unasked");
            if id == "phi.install-models" {
                continue;
            }
            let before = (look(&mut h), words(&h));
            let told = h.state_mut().run_found(id);
            h.run_steps(3);
            if told {
                assert!(h.state().notice().is_some(), "{id}: no message");
            } else if (look(&mut h), words(&h)) == before {
                idle.insert(id);
            }
            for _ in 0..2 {
                key(&mut h, "Escape").unwrap();
            }
        }
    }
    assert!(idle.is_empty(), "nothing seen after {idle:?}");
    assert!(tried.len() > 100, "only tried {tried:?}");
}

/// Found by an agent's try-out of #1005: from another tab, Find anything
/// removed the slide picked in Slides without a word, and signed off the PHI
/// review of a slide that wasn't on screen.
#[test]
fn find_anything_names_what_it_removes_and_signs_off_only_what_shows() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = begin(Start::Nothing, LAPTOP, false, dir.path());
    run(&mut h, "project.new", json!({ "name": "Lymph nodes" }));
    let added = json!({ "paths": ["patina:demo", "patina:demo-multiplex"] });
    let ids = run(&mut h, "project.add-slides", added)["ids"].clone();
    let picked = json!({ "slides": [ids[0]] });
    run(&mut h, "project.select", picked);
    run(&mut h, "go.projects", json!({ "tab": "patients" }));
    settle(&mut h);
    let found = h.state().found_by_search();
    let sign_off = found.iter().find(|(id, _)| *id == "review.sign-off");
    let why = sign_off.unwrap().1.as_deref();
    assert_eq!(why, Some("Go to the slide first (Viewer)"));
    assert!(h.state_mut().run_found("project.remove-slides"));
    h.run_steps(3);
    let said = h.state().notice().unwrap().to_owned();
    assert!(said.contains("Demo slide"), "{said}");
    assert_eq!(run(&mut h, "project.list-slides", json!({}))["count"], 1);
}

/// MSG-5: the card about tiles that can't be read keeps its place while they
/// are tried again, so a click on it lands (issue 376).
#[test]
fn message_tile_error_keeps_its_place() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = begin(Start::DamagedSlide, LAPTOP, false, dir.path());
    let place = control(&h, "Technical details").unwrap();
    let mut tried_again = 0;
    // The first tries are 2, 4 and 8 seconds apart, and a frame is 1/4 second.
    for frame in 0..80 {
        h.step();
        tried_again += usize::from(!h.state().is_settled());
        let now = control(&h, "Technical details").unwrap();
        assert_eq!(now, place, "the card moved in frame {frame}");
    }
    assert!(tried_again > 0, "no tile was tried again");
}

/// The controls on screen: role, name, and where.
fn controls(h: &App) -> Vec<(String, String, egui::Rect)> {
    let pressable = [
        "Button",
        "CheckBox",
        "ComboBox",
        "Link",
        "MultilineTextInput",
        "RadioButton",
        "Slider",
        "SpinButton",
        "TextInput",
    ];
    let mut all = Vec::new();
    for n in h.root().children_recursive() {
        let a = n.accesskit_node();
        let role = format!("{:?}", a.role());
        if pressable.contains(&&*role) && a.bounding_box().is_some() {
            all.push((role, a.label().unwrap_or_default(), n.rect()));
        }
    }
    all
}

/// CTRL-3 and CTRL-4 on every screen: each control has a name made of words,
/// no two in one part of the window share it, and none lies half under
/// another. None is cut off by the
/// window's sides either. `known` lists what breaks this today: a new one
/// fails, and so does a line there that has been put right.
fn sweep(size: [f32; 2], known: &[&str]) {
    let screens: [(&str, Start, &str, Value); 8] = [
        (
            "Look",
            Start::Multiplex,
            "view.mode",
            json!({ "mode": "look" }),
        ),
        (
            "Annotate",
            Start::Multiplex,
            "view.mode",
            json!({ "mode": "annotate" }),
        ),
        (
            "Cells",
            Start::Multiplex,
            "view.mode",
            json!({ "mode": "cells" }),
        ),
        (
            "Compare",
            Start::CompareBoth,
            "view.mode",
            json!({ "mode": "compare" }),
        ),
        ("Home", Start::Multiplex, "go.home", json!({})),
        ("Projects", Start::Multiplex, "go.projects", json!({})),
        ("Catalog", Start::Multiplex, "go.catalog", json!({})),
        ("Work", Start::Multiplex, "go.work", json!({})),
    ];
    let mut found = Vec::new();
    for (screen, start, command, args) in screens {
        let dir = tempfile::tempdir().unwrap();
        let mut h = begin(start, size, false, dir.path());
        run(&mut h, command, args);
        settle(&mut h);
        let all = controls(&h);
        for (i, (role, name, r)) in all.iter().enumerate() {
            if !name.chars().any(|c| c.is_ascii_alphanumeric()) {
                found.push(format!("{screen}: {role} {name:?} has no name in words"));
            }
            if r.min.x < -1.0 || r.max.x > size[0] + 1.0 {
                found.push(format!(
                    "{screen}: {name:?} is cut off by the window's side"
                ));
            }
            for (other_role, other, o) in &all[i + 1..] {
                // The same name in a menu and on a button is one idea.
                let bar = |r: &egui::Rect| r.max.y < 31.0;
                if !name.is_empty() && name == other && role == other_role && bar(r) == bar(o) {
                    found.push(format!("{screen}: two controls are called {name:?}"));
                }
                let both = r.intersect(*o);
                let inside = r.contains_rect(*o) || o.contains_rect(*r);
                if both.is_positive() && both.width() > 3.0 && both.height() > 3.0 && !inside {
                    found.push(format!("{screen}: {name:?} and {other:?} overlap"));
                }
            }
        }
    }
    found.sort();
    found.dedup();
    let known: Vec<String> = known.iter().map(ToString::to_string).collect();
    let new: Vec<_> = found.iter().filter(|f| !known.contains(f)).collect();
    let fixed: Vec<_> = known.iter().filter(|k| !found.contains(k)).collect();
    assert!(new.is_empty(), "these break CTRL-3 or CTRL-4: {new:#?}");
    assert!(
        fixed.is_empty(),
        "put right, so take out of the list: {fixed:#?}"
    );
}

#[test]
fn every_control_has_its_own_name_and_place() {
    sweep(LAPTOP, &[]);
}

#[test]
fn every_control_has_its_place_in_the_smallest_window() {
    sweep(SMALLEST, &[]);
}

#[test]
fn every_control_has_its_place_on_a_large_screen() {
    sweep([2560.0, 1440.0], &[]);
}

/// Turn the wheel over an open menu, at `x`, until the item called `name` lies
/// in the window. Whether it did.
fn wheel_to(h: &mut App, name: &str, x: f32, size: [f32; 2]) -> bool {
    // What lies closer to the edge than this may be cut off.
    let seen = egui::Rangef::new(24.0, size[1] - 24.0);
    for _ in 0..60 {
        let Ok((at, _)) = find(h, name) else {
            return false;
        };
        if seen.contains(at.y) {
            return (0.0..size[0]).contains(&at.x);
        }
        h.event(egui::Event::PointerMoved(egui::pos2(x, size[1] / 2.0)));
        h.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, if at.y > seen.max { -80.0 } else { 80.0 }),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: egui::Modifiers::NONE,
        });
        h.run_steps(4);
    }
    false
}

/// The menus, at both ends of the sizes: every item can be reached
/// (CTRL-4), none is there twice (MENU-1), and a grey one says why in plain
/// words (MENU-4).
fn menus(start: Start, size: [f32; 2]) {
    const BAR: [&str; 9] = [
        "File", "Edit", "View", "Go", "Annotate", "Analyze", "Compare", "Review", "Help",
    ];
    let dir = tempfile::tempdir().unwrap();
    let mut h = begin(start, size, false, dir.path());
    let mut found = Vec::new();
    for menu in BAR {
        let before = controls(&h);
        let p = control(&h, menu).unwrap();
        press(&mut h, egui::PointerButton::Primary, p, p);
        let mut items = controls(&h);
        items.retain(|i| !before.contains(i));
        assert!(!items.is_empty(), "{menu} opened nothing");
        for (i, (_, name, r)) in items.iter().enumerate() {
            if items[..i].iter().any(|(_, other, _)| other == name) {
                found.push(format!("{menu}: {name:?} is there twice"));
            }
            if !wheel_to(&mut h, name, r.center().x, size) {
                found.push(format!("{menu}: {name:?} can't be reached"));
                continue;
            }
            let words = |h: &App| -> Vec<String> {
                let all = h.root().children_recursive();
                all.filter_map(|n| n.accesskit_node().label().or(n.accesskit_node().value()))
                    .collect()
            };
            let Ok((at, true)) = find(&h, name) else {
                continue;
            };
            // Away first: the item before may have shown the same words.
            h.event(egui::Event::PointerMoved(egui::pos2(1.0, size[1] - 1.0)));
            h.run_steps(4);
            let was = words(&h);
            h.event(egui::Event::PointerMoved(at));
            h.run_steps(8);
            let mut why = words(&h);
            why.retain(|w| !was.contains(w));
            let why = why.join(" ");
            // A command's own name, such as `image.auto-range`.
            let internal = why.split_whitespace().any(|w| {
                let part = |p: &str| p.chars().all(|c| c.is_ascii_lowercase() || c == '-');
                w.split_once('.')
                    .is_some_and(|(a, b)| !a.is_empty() && !b.is_empty() && part(a) && part(b))
            });
            if why.is_empty() || internal {
                found.push(format!("{menu}: {name:?} is grey, and says {why:?}"));
            }
        }
        key(&mut h, "Escape").unwrap();
        h.event(egui::Event::PointerMoved(egui::pos2(1.0, size[1] - 1.0)));
        h.run_steps(4);
        assert_eq!(controls(&h).len(), before.len(), "Esc left {menu} open");
    }
    found.dedup();
    assert!(found.is_empty(), "these break a menu rule: {found:#?}");
}

#[test]
fn every_menu_item_can_be_reached_and_explains_itself() {
    menus(Start::Multiplex, LAPTOP);
}

#[test]
fn every_menu_explains_itself_with_nothing_open() {
    menus(Start::Nothing, LAPTOP);
}

#[test]
fn every_menu_item_can_be_reached_in_the_smallest_window() {
    menus(Start::Multiplex, SMALLEST);
}

/// CTRL-3 in the dialogs, which lie over the screen the sweep above looks
/// at: every field, number, menu and tick box there has a name.
#[test]
fn every_dialog_names_its_controls() {
    let dir = tempfile::tempdir().unwrap();
    let mut nameless = Vec::new();
    for (command, args) in [
        ("analysis.detect-dialog", json!({})),
        ("classify.dialog", json!({})),
        ("multiplex.measure-dialog", json!({})),
        ("project.relink", json!({})),
        ("project.open-trash", json!({})),
        ("qc.dialog", json!({})),
        ("server.sign-in", json!({})),
    ] {
        let mut h = begin(Start::Multiplex, LAPTOP, false, dir.path());
        let before = controls(&h).len();
        run(&mut h, command, args);
        settle(&mut h);
        let all = controls(&h);
        assert!(all.len() > before, "{command} opened no dialog");
        for (role, name, _) in all {
            if !name.chars().any(|c| c.is_ascii_alphanumeric()) {
                nameless.push(format!("{command}: {role} {name:?}"));
            }
        }
    }
    assert!(nameless.is_empty(), "these break CTRL-3: {nameless:#?}");
}
