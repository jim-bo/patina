//! Slurm clusters reached over SSH (Analyze > Clusters…): setting them up,
//! testing them, giving them work and putting what comes back on the slides.
//! What talks to the cluster is [`patina_server::cluster`].
//!
//! Only a person sets a cluster up, because its settings are commands that
//! run on it. An agent may give work to one that is set up, after asking
//! ([`crate::ask`]): slides can leave this computer with it.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use patina_api::{Command, Detector, Menu, Registry, Viewer};
use patina_core::project::ProjectStore;
use patina_core::{Action as Permission, Detections, Region};
use patina_server::cluster::runs::{DETECT, EMBED, Made, Order, Ready, Run, Runs, SLIDE_QC};
use patina_server::cluster::runs::{SlideState, State};
use patina_server::cluster::{Cluster, FolderMap, Report, Way, ssh};
use patina_server::governance::Class;
use serde_json::{Value, json};

use crate::annotate::Edit;
use crate::theme::tokens;

/// The keychain entry of a key's passphrase is `<key> @ ssh`.
const KEYCHAIN: &str = "ssh";

/// Asked by `ssh` for a key's passphrase ([`ssh::ASKPASS`] is set): print it.
/// Returns the exit code.
pub fn askpass(key: &str, prompt: &str) -> i32 {
    match crate::keychain::load(KEYCHAIN, key).filter(|_| ssh::answers(prompt)) {
        Some(p) => {
            println!("{p}");
            0
        }
        None => 1,
    }
}

/// The clusters of this computer and the runs on them.
#[derive(Default)]
pub struct Clusters {
    config: Option<PathBuf>,
    list: Vec<Cluster>,
    runs: Option<Arc<Runs>>,
    /// The runs as last seen, and the version that was.
    shown: Vec<Run>,
    version: u64,
    dialog: Option<Dialog>,
    test: Option<Test>,
    /// What the last test of a cluster found.
    tested: Option<(String, Result<Report, String>)>,
}

#[derive(Default)]
struct Dialog {
    form: Option<Form>,
    /// Asked to remove this one, and not confirmed yet.
    remove: Option<String>,
    encoder: String,
    error: Option<String>,
}

/// A cluster being set up.
struct Form {
    /// Its name before, unless it is new.
    was: Option<String>,
    c: Cluster,
}

struct Test {
    name: String,
    rx: Receiver<Result<Report, String>>,
}

/// What the "Run on" menus need of a cluster.
#[derive(Clone)]
pub struct Place {
    pub name: String,
    pub detectors: Vec<Arc<dyn Detector>>,
    /// Whether it was tested, so that its models are known.
    pub known: bool,
}

impl Clusters {
    /// The clusters set up in `config`. Runs that are not over are looked
    /// after again.
    pub fn open(config: Option<&Path>, ctx: &egui::Context) -> Self {
        let Some(config) = config else {
            return Self::default();
        };
        let mut me = Self {
            config: Some(config.to_owned()),
            list: patina_server::cluster::load(config),
            ..Self::default()
        };
        if config.join("cluster-runs.json").exists() {
            me.runs(ctx);
        }
        me
    }

    fn runs(&mut self, ctx: &egui::Context) -> Option<Arc<Runs>> {
        let config = self.config.as_ref()?;
        let runs = self.runs.get_or_insert_with(|| {
            let ctx = ctx.clone();
            Runs::open(config, std::env::current_exe().ok(), move || {
                ctx.request_repaint();
            })
        });
        Some(runs.clone())
    }

    pub fn close(&mut self) {
        if let Some(r) = self.runs.take() {
            r.close();
        }
    }

    pub fn places(&self) -> Vec<Place> {
        let place = |c: &Cluster| Place {
            name: c.name.clone(),
            detectors: c.about["detectors"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(crate::server_analysis::RemoteDetector::from_json)
                .map(|d| Arc::new(d) as Arc<dyn Detector>)
                .collect(),
            known: !c.about.is_null(),
        };
        self.list.iter().map(place).collect()
    }

    fn get(&self, name: &str) -> Result<&Cluster, String> {
        let found = self.list.iter().find(|c| c.name == name);
        found.ok_or_else(|| {
            let names: Vec<&str> = self.list.iter().map(|c| c.name.as_str()).collect();
            format!("no cluster {name:?}; there are {names:?} (Analyze > Clusters…)")
        })
    }

    fn save(&self) -> Result<(), String> {
        let config = self.config.as_ref().ok_or("there is no settings folder")?;
        patina_server::cluster::save(config, &self.list)
    }

    /// The list for agents: no addresses of keys, no patient's name.
    fn json(&self) -> Value {
        let clusters = self.list.iter().map(|c| {
            json!({
                "name": c.name, "host": c.host, "allows": c.allows,
                "detectors": c.about["detectors"], "encoders": c.about["encoders"],
                "tested": !c.about.is_null(),
            })
        });
        let runs = self.shown.iter().map(|r| {
            let slides = r.slides.iter().map(|s| {
                let (state, says) = match &s.state {
                    SlideState::Waiting => ("waiting", None),
                    SlideState::Fetched => ("fetched", None),
                    SlideState::Kept(t) => ("done", Some(t)),
                    SlideState::Failed(e) => ("failed", Some(e)),
                };
                json!({ "slide": s.id, "state": state, "message": says })
            });
            json!({
                "run": r.id, "cluster": r.cluster.name, "step": r.step, "state": r.state,
                "message": r.message, "trouble": r.trouble, "slurm_job": r.slurm,
                "started": r.started, "ended": r.ended, "slides": slides.collect::<Vec<_>>(),
            })
        });
        json!({ "clusters": clusters.collect::<Vec<_>>(), "runs": runs.collect::<Vec<_>>() })
    }

    /// Everything but `run`, which needs the project.
    pub fn op(&mut self, ctx: &egui::Context, op: &str, args: &Value) -> Result<Value, String> {
        let name = args["name"].as_str().unwrap_or_default().to_owned();
        match op {
            "dialog" => {
                self.dialog = (args["close"] != true).then(Dialog::default);
                Ok(json!({ "open": self.dialog.is_some() }))
            }
            "list" => Ok(self.json()),
            "set" => {
                let was = args["was"].as_str();
                let mut c: Cluster =
                    serde_json::from_value(args["cluster"].clone()).map_err(|e| e.to_string())?;
                c.name = c.name.trim().to_owned();
                c.host = c.host.trim().to_owned();
                c.folders
                    .retain(|f| !(f.here.is_empty() && f.there.is_empty()));
                c.check()?;
                if self
                    .list
                    .iter()
                    .any(|o| o.name == c.name && Some(o.name.as_str()) != was)
                {
                    return Err(format!("there is a cluster {} already", c.name));
                }
                let place = was.and_then(|w| self.list.iter().position(|o| o.name == w));
                match place {
                    Some(i) => self.list[i] = c.clone(),
                    None => self.list.push(c.clone()),
                }
                self.save()?;
                Ok(json!({ "cluster": c.name }))
            }
            "remove" => {
                let c = self.get(&name)?.clone();
                let here = |r: &&Run| r.cluster.name == name && r.active();
                if self.shown.iter().any(|r| here(&r)) {
                    return Err(format!("{name} still has runs; cancel them first"));
                }
                self.list.retain(|o| o.name != name);
                self.save()?;
                self.forget_key(&c);
                Ok(json!({ "removed": name }))
            }
            "make-key" => {
                let line = self.make_key(&name)?;
                Ok(json!({ "authorized_keys": line }))
            }
            "test" => {
                let c = self.get(&name)?.clone();
                if self.test.is_some() {
                    return Err("a test is running".into());
                }
                let (tx, rx) = channel();
                let ctx = ctx.clone();
                crate::awake::spawn(move || {
                    let program = std::env::current_exe().ok();
                    let r = c.test(program.as_deref(), &AtomicBool::new(false));
                    let _ = tx.send(r.map_err(|e| e.to_string()));
                    ctx.request_repaint();
                });
                self.tested = None;
                self.test = Some(Test { name, rx });
                Ok(json!({ "testing": true }))
            }
            "test-status" => Ok(match (&self.test, &self.tested) {
                (Some(t), _) => json!({ "running": true, "name": t.name }),
                (None, Some((name, Ok(r)))) => {
                    json!({ "running": false, "name": name, "good": r.good, "found": r.lines })
                }
                (None, Some((name, Err(e)))) => {
                    json!({ "running": false, "name": name, "good": false, "error": e })
                }
                (None, None) => json!({ "running": false }),
            }),
            "cancel" => {
                let run = args["run"].as_str().ok_or("run is needed")?.to_owned();
                let runs = self.runs(ctx).ok_or("no clusters here")?;
                runs.cancel(&run)?;
                Ok(json!({ "cancelled": run }))
            }
            "retry" => {
                self.runs(ctx).ok_or("no clusters here")?.retry()?;
                Ok(json!({ "ok": true }))
            }
            _ => Err(format!("unknown cluster operation {op}")),
        }
    }

    /// Give work to a cluster.
    pub fn start(
        &mut self,
        ctx: &egui::Context,
        name: &str,
        order: Order,
    ) -> Result<Value, String> {
        let c = self.get(name)?.clone();
        // What it said it has. A cluster not tested yet finds out itself.
        if let (Some(id), Some(known)) = (
            &order.detector,
            c.about[if order.step == EMBED {
                "encoders"
            } else {
                "detectors"
            }]
            .as_array(),
        ) {
            let has = |k: &Value| k.as_str().or(k["id"].as_str()) == Some(id);
            if !known.iter().any(has) {
                return Err(format!("{name} has no model {id}"));
            }
        }
        let n = order.slides.len();
        let runs = self.runs(ctx).ok_or("clusters need a settings folder")?;
        let id = runs.start(&c, order)?;
        self.shown = runs.list();
        Ok(json!({ "run": id, "cluster": name, "slides": n }))
    }

    /// Make a key pair for a cluster, and return the line that lets it in.
    fn make_key(&mut self, name: &str) -> Result<String, String> {
        let config = self.config.clone().ok_or("there is no settings folder")?;
        let before = self.get(name)?.clone();
        let file = patina_server::cluster::new_key(&config, name)?;
        let id = patina_server::cluster::key_name(&file);
        // The passphrase is for the keychain alone; nobody types it.
        let passphrase = crate::keychain::save(KEYCHAIN, &id, &ssh::random(24));
        let program = std::env::current_exe().map_err(|e| e.to_string())?;
        ssh::make_key(&ssh::Key {
            file: file.clone(),
            askpass: passphrase.then_some((program, id)),
        })?;
        let line = ssh::public_line(&file)?;
        if let Some(c) = self.list.iter_mut().find(|c| c.name == name) {
            c.key = Some(file);
            c.passphrase = passphrase;
        }
        self.save()?;
        self.forget_key(&before);
        Ok(line)
    }

    /// Delete the key made for `c`, once nothing uses it.
    fn forget_key(&self, c: &Cluster) {
        let Some(file) = c.key.as_ref().filter(|f| self.made_here(f)) else {
            return;
        };
        let used = self
            .list
            .iter()
            .chain(self.shown.iter().map(|r| &r.cluster));
        if used.into_iter().any(|o| o.key.as_ref() == Some(file)) {
            return;
        }
        crate::keychain::delete(KEYCHAIN, &patina_server::cluster::key_name(file));
        let _ = std::fs::remove_file(file);
        let _ = std::fs::remove_file(file.with_extension("pub"));
    }

    fn made_here(&self, key: &Path) -> bool {
        self.config
            .as_ref()
            .is_some_and(|c| key.starts_with(c.join("ssh")))
    }

    /// What changed since the last frame, and the next result to put on its
    /// slide. One at a time: some are large.
    pub fn poll(&mut self) -> Option<Ready> {
        if let Some(t) = &self.test {
            let got = match t.rx.try_recv() {
                Ok(r) => Some(r),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => Some(Err("the test crashed".into())),
            };
            if let Some(r) = got {
                let name = t.name.clone();
                self.test = None;
                if let Ok(r) = &r
                    && !r.about.is_null()
                    && let Some(c) = self.list.iter_mut().find(|c| c.name == name)
                {
                    c.about = r.about.clone();
                    if let Err(e) = self.save() {
                        log::warn!("{e}");
                    }
                }
                self.tested = Some((name, r));
            }
        }
        let runs = self.runs.as_ref()?;
        let v = runs.version();
        if v == self.version {
            return None;
        }
        self.version = v;
        self.shown = runs.list();
        runs.ready().into_iter().next()
    }

    /// Runs that ended since `before`, to tell of.
    pub fn ended(&self, before: &[(String, bool)]) -> Vec<Run> {
        let was = |r: &&Run| before.iter().any(|(id, over)| *id == r.id && !over);
        let now = self.shown.iter().filter(|r| r.state.over());
        now.filter(was).cloned().collect()
    }

    pub fn states(&self) -> Vec<(String, bool)> {
        let one = |r: &Run| (r.id.clone(), r.state.over());
        self.shown.iter().map(one).collect()
    }

    pub fn kept(&self, ready: &Ready, how: Result<String, String>) {
        if let Some(r) = &self.runs {
            r.kept(ready, how);
        }
    }
}

/// What `cluster.run` asks for.
pub fn order(v: &dyn Viewer, args: &Value) -> Result<Order, String> {
    let step = args["step"].as_str().ok_or("step is needed")?.to_owned();
    if ![DETECT, SLIDE_QC, EMBED].contains(&step.as_str()) {
        return Err(format!("step: use {DETECT}, {SLIDE_QC} or {EMBED}"));
    }
    let ctx = crate::phi::project(v)?;
    let open = v.open_project_slide_id();
    let named = args["slides"].is_array() || args["all"] == true || args["selected"] == true;
    // Cells are looked for on the open slide, as in the dialog.
    let mut only = args.clone();
    if step == DETECT && !named {
        only["slides"] = json!([open.clone().ok_or("no slide open")?]);
    }
    let slides = crate::phi::targets(v, &ctx, &only)?;
    let part = step == DETECT && !named && args["whole_slide"] != true;
    let region = part
        .then(|| crate::analysis::region_arg(v, args))
        .transpose()?;
    Ok(Order {
        step,
        detector: args["detector"].as_str().map(str::to_owned),
        params: match &args["params"] {
            Value::Null => json!({}),
            p => p.clone(),
        },
        region,
        project: ctx.1,
        slides,
    })
}

/// Put a result on its slide. Returns what to say of it, and the cells that
/// were there before.
pub fn keep(
    store: &dyn ProjectStore,
    ready: &Ready,
    by: &str,
) -> Result<(String, Option<Detections>), String> {
    use crate::loader::block_on;
    let (project, slide) = (&ready.project, &ready.slide);
    let e = |e: patina_core::PatinaError| e.to_string();
    match ready.read()? {
        Made::Cells(out) => {
            let before = block_on(store.read_detections(project, slide)).map_err(e)?;
            let mut d = before.clone().unwrap_or_default();
            let all = Region::rect(0.0, 0.0, f64::MAX, f64::MAX);
            let region = ready.region.as_ref().unwrap_or(&all);
            let kept = patina_core::cell_sets::keep_before_run;
            block_on(kept(store, (project, slide), &d, region, &out.run, by)).map_err(e)?;
            let n = patina_core::analysis::merge_detections(&mut d, region, out);
            block_on(store.save_detections(project, slide, Some(d.encode()))).map_err(e)?;
            let s = if n == 1 { "" } else { "s" };
            Ok((
                format!("{n} cell{s} found"),
                Some(before.unwrap_or_default()),
            ))
        }
        Made::Qc(r) => {
            block_on(patina_phi::qc::record(store, project, slide, &r)).map_err(e)?;
            Ok((r.tissue_text(), None))
        }
        Made::Embedding(pairs, says) => {
            block_on(store.set_metadata(
                project,
                std::slice::from_ref(slide),
                patina_core::project::SOURCE_EMBEDDING,
                &pairs,
            ))
            .map_err(e)?;
            Ok((says, None))
        }
    }
}

// ---- commands ----

pub struct ClusterCommands;

impl patina_api::Extension for ClusterCommands {
    fn name(&self) -> &'static str {
        "clusters"
    }

    fn register(&self, r: &mut Registry) {
        register(r);
    }
}

/// Settings that become commands on a cluster, and keys to it, are a
/// person's to make.
fn person(v: &dyn Viewer) -> Result<(), String> {
    if v.by_person() {
        Ok(())
    } else {
        Err("only a person sets up a cluster: ask them to use Analyze > Clusters…".into())
    }
}

fn register(r: &mut Registry) {
    let name = json!({"type": "object", "required": ["name"], "properties": {
        "name": {"type": "string", "description": "The cluster's name"}
    }});
    r.add(
        Command::with_args(
            "cluster.dialog",
            "Clusters…",
            Menu::Analyze,
            json!({"type": "object", "properties": {
                "close": {"type": "boolean", "description": "Close it instead"}
            }}),
            |v, args| v.clusters("dialog", args),
        )
        .describe("Set up a Slurm cluster that this computer reaches over SSH, and follow what runs there."),
    );
    r.add(
        Command::with_args(
            "cluster.list",
            "List clusters and their runs",
            Menu::Analyze,
            json!({"type": "object", "properties": {}}),
            |v, args| v.clusters("list", args),
        )
        .read_only()
        .hidden()
        .describe("The Slurm clusters set up on this computer, the detectors and encoders each has, and the runs given to them with the state of every slide."),
    );
    r.add(
        Command::with_args(
            "cluster.set",
            "Set up a cluster",
            Menu::Analyze,
            json!({"type": "object", "required": ["cluster"], "properties": {
                "cluster": {"type": "object", "description": "Its settings, as clusters.json keeps them"},
                "was": {"type": "string", "description": "The name of the one it replaces"}
            }}),
            |v, args| {
                person(v)?;
                v.clusters("set", args)
            },
        )
        .hidden()
        .describe("Add a cluster or change one. Only a person can: the settings are commands that run on it."),
    );
    r.add(
        Command::with_args(
            "cluster.remove",
            "Remove a cluster",
            Menu::Analyze,
            name.clone(),
            |v, args| {
                person(v)?;
                v.clusters("remove", args)
            },
        )
        .hidden()
        .describe("Forget a cluster and delete the key made for it. Nothing changes on the cluster. Only a person can."),
    );
    r.add(
        Command::with_args(
            "cluster.make-key",
            "Make a key for a cluster",
            Menu::Analyze,
            name.clone(),
            |v, args| {
                person(v)?;
                v.clusters("make-key", args)
            },
        )
        .hidden()
        .describe("Make a new SSH key pair for Patina and one cluster, and return the line to add to authorized_keys there. Only a person can."),
    );
    r.add(
        Command::with_args(
            "cluster.test",
            "Test a cluster",
            Menu::Analyze,
            name,
            |v, args| v.clusters("test", args),
        )
        .hidden()
        .describe("Sign in to a cluster and try what a run needs, in the background: Slurm, the folder, the options and the patina-server there. cluster.test-status has the outcome."),
    );
    r.add(
        Command::with_args(
            "cluster.test-status",
            "How the test of a cluster went",
            Menu::Analyze,
            json!({"type": "object", "properties": {}}),
            |v, args| v.clusters("test-status", args),
        )
        .read_only()
        .hidden()
        .describe("Whether the test that cluster.test started is over, and what it found."),
    );
    r.add(
        Command::with_args(
            "cluster.run",
            "Run on a cluster",
            Menu::Analyze,
            json!({"type": "object", "required": ["cluster", "step"], "properties": {
                "cluster": {"type": "string", "description": "The cluster's name, from cluster.list"},
                "step": {"type": "string", "enum": [DETECT, SLIDE_QC, EMBED], "description": "Cell detection, slide QC, or describing the tissue in numbers"},
                "detector": {"type": "string", "description": "The detector, or for embed the encoder, from cluster.list"},
                "params": {"type": "object", "description": "The step's settings, as for analysis.detect; min_part_mm2 for slide_qc; pixel_size_um for embed"},
                "slides": {"type": "array", "items": {"type": "string"}, "description": "Slide ids or names, each done as a whole; default the selected ones, or for detect the open one"},
                "all": {"type": "boolean", "description": "Or every slide of the project"},
                "selected": {"type": "boolean", "description": "For detect: the slides selected in the list"},
                "annotation": {"type": "string", "description": "For detect on the open slide: the area annotation; default the selected one"},
                "rect": {"type": "array", "items": {"type": "number"}, "description": "Or a rectangle [x, y, width, height] in slide pixels"},
                "whole_slide": {"type": "boolean", "description": "Or the whole open slide"}
            }}),
            |v, args| v.clusters("run", args),
        )
        .hidden()
        .needs_project()
        .requires(Permission::Annotate)
        .describe(
            "Run cell detection, slide QC or embedding on a Slurm cluster, as one job. Slides the \
             cluster doesn't see are copied there and removed at the end. The results come back to \
             the slides by themselves; follow it with cluster.list.",
        ),
    );
    r.add(
        Command::with_args(
            "cluster.cancel",
            "Cancel a run on a cluster",
            Menu::Analyze,
            json!({"type": "object", "required": ["run"], "properties": {
                "run": {"type": "string", "description": "The run's id, from cluster.list"}
            }}),
            |v, args| v.clusters("cancel", args),
        )
        .hidden()
        .describe("Stop a run and remove what it put on the cluster. Results that came back already stay."),
    );
    r.add(
        Command::with_args(
            "cluster.retry",
            "Connect to clusters again",
            Menu::Analyze,
            json!({"type": "object", "properties": {}}),
            |v, args| v.clusters("retry", args),
        )
        .hidden()
        .describe(
            "Try again now to reach clusters with runs, also those that refused to let Patina in.",
        ),
    );
}

// ---- the window ----

/// The Clusters window. `targets`: how many slides are selected, or one when
/// only one is open.
pub fn dialog(ctx: &egui::Context, cl: &mut Clusters, targets: usize, pending: &mut Vec<Edit>) {
    let Some(mut dlg) = cl.dialog.take() else {
        return;
    };
    let mut open = !crate::dialog::escape(ctx);
    crate::dialog::window("Clusters", ctx)
        .pivot(egui::Align2::RIGHT_TOP)
        .default_pos(ctx.content_rect().right_top() + egui::vec2(-16.0, 80.0))
        .default_width(540.0)
        .resizable(false)
        .show(ctx, |ui| {
            let most = (crate::dialog::room(ctx).height() - 180.0).max(200.0);
            egui::ScrollArea::vertical()
                .max_height(most)
                .show(ui, |ui| {
                    ui.set_width(540.0);
                    if dlg.form.is_some() {
                        form(ui, cl, &mut dlg);
                    } else {
                        clusters(ui, cl, &mut dlg, targets, pending);
                        runs(ui, cl, pending);
                    }
                });
            if let Some(e) = &dlg.error {
                let first = e.chars().next().map(|c| c.to_uppercase().to_string());
                let rest: String = e.chars().skip(1).collect();
                ui.colored_label(tokens::ERROR, first.unwrap_or_default() + &rest);
            }
            ui.separator();
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if dlg.form.is_some() {
                    if ui.add(crate::theme::primary_button("Save")).clicked()
                        && let Some(f) = &dlg.form
                    {
                        let args = json!({ "cluster": f.c, "was": f.was });
                        match cl.op(ctx, "set", &args) {
                            Ok(_) => {
                                dlg.form = None;
                                dlg.error = None;
                            }
                            Err(e) => dlg.error = Some(e),
                        }
                    }
                    if ui.button("Cancel").clicked() {
                        dlg.form = None;
                        dlg.error = None;
                    }
                } else if ui.button("Close").clicked() {
                    open = false;
                }
            });
        });
    if open {
        cl.dialog = Some(dlg);
    }
}

fn clusters(
    ui: &mut egui::Ui,
    cl: &mut Clusters,
    dlg: &mut Dialog,
    targets: usize,
    pending: &mut Vec<Edit>,
) {
    if cl.list.is_empty() {
        ui.label("Run cell detection, slide QC and embedding on a Slurm cluster you sign in to over SSH. Jobs run as you, and go on when this computer is closed or off the network.");
    }
    let mut todo: Option<(&str, String)> = None;
    for c in &cl.list {
        ui.push_id(&c.name, |ui| {
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.strong(&c.name);
                    ui.weak(&c.host);
                });
                ui.weak(format!("May have {} data", allows(c)));
                if let Some(line) = c.key.as_ref().filter(|k| cl.made_here(k)) {
                    key(ui, c, line);
                }
                if let Some((_, r)) = cl.tested.as_ref().filter(|(n, _)| *n == c.name) {
                    report(ui, r);
                } else if c.about.is_null() && cl.test.is_none() {
                    ui.weak("Test the connection to see what it can run.");
                }
                let encoders: Vec<&str> = c.about["encoders"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .collect();
                if !encoders.is_empty() {
                    embed(ui, &c.name, &encoders, &mut dlg.encoder, targets, pending);
                }
                ui.horizontal(|ui| {
                    let testing = cl.test.as_ref().is_some_and(|t| t.name == c.name);
                    if testing {
                        ui.spinner();
                        ui.label("Connecting…");
                    } else if ui
                        .add_enabled(cl.test.is_none(), egui::Button::new("Test connection"))
                        .clicked()
                    {
                        todo = Some(("test", c.name.clone()));
                    }
                    if ui.button("Edit…").clicked() {
                        dlg.error = None;
                        dlg.form = Some(Form {
                            was: Some(c.name.clone()),
                            c: c.clone(),
                        });
                    }
                    let made = c.key.as_ref().is_some_and(|k| cl.made_here(k));
                    if ui
                        .button(if made { "New key" } else { "Make a key" })
                        .on_hover_text("A key pair for Patina and this cluster only. The private half stays on this computer, locked by the keychain.")
                        .clicked()
                    {
                        todo = Some(("make-key", c.name.clone()));
                    }
                    if dlg.remove.as_deref() == Some(&c.name) {
                        if ui.button("Remove it").clicked() {
                            todo = Some(("remove", c.name.clone()));
                        }
                        if ui.button("Keep it").clicked() {
                            dlg.remove = None;
                        }
                    } else if ui.button("Remove").clicked() {
                        dlg.remove = Some(c.name.clone());
                    }
                });
            });
        });
        ui.add_space(4.0);
    }
    if let Some((op, name)) = todo {
        dlg.remove = None;
        dlg.error = cl.op(&ui.ctx().clone(), op, &json!({ "name": name })).err();
    }
    if ui.button("Add a cluster…").clicked() {
        dlg.error = None;
        dlg.form = Some(Form {
            was: None,
            c: Cluster::default(),
        });
    }
}

fn allows(c: &Cluster) -> String {
    let class = class_name(c.allows.class).to_lowercase();
    match c.allows.sensitive {
        true => format!("{class}, and sensitive,"),
        false => class,
    }
}

fn class_name(c: Class) -> &'static str {
    match c {
        Class::Public => "Public",
        Class::Deidentified => "De-identified",
        Class::Limited => "Limited",
        Class::Identified => "Identified",
    }
}

/// How to let Patina's key in.
fn key(ui: &mut egui::Ui, c: &Cluster, file: &Path) {
    let line = match ssh::public_line(file) {
        Ok(l) => l,
        Err(e) => {
            ui.colored_label(tokens::WARNING, e);
            return;
        }
    };
    ui.collapsing("Patina's key", |ui| {
        ui.label("Add this line to ~/.ssh/authorized_keys on the cluster, or to the page where your site keeps SSH keys:");
        ui.add(egui::Label::new(egui::RichText::new(&line).monospace()).wrap());
        ui.horizontal(|ui| {
            if ui.button("Copy the line").clicked() {
                ui.ctx().copy_text(line.clone());
            }
            if ui
                .button("Copy a Terminal command")
                .on_hover_text("Signs in the way you do today and adds the line")
                .clicked()
            {
                ui.ctx().copy_text(add_command(&c.host, &line));
            }
        });
        if !c.passphrase {
            ui.colored_label(
                tokens::WARNING,
                "This computer has no keychain Patina can use, so the private key is not locked: anyone who can read your files can use it.",
            );
        }
    });
}

/// What adds `line` on the cluster, for the person's own terminal.
fn add_command(host: &str, line: &str) -> String {
    format!("ssh {host} 'umask 077; mkdir -p ~/.ssh; echo \"{line}\" >> ~/.ssh/authorized_keys'")
}

fn report(ui: &mut egui::Ui, r: &Result<Report, String>) {
    let mark = |ui: &mut egui::Ui, good: bool, text: &str| {
        let (sign, colour) = match good {
            true => (crate::icons::CHECK, tokens::SUCCESS),
            false => (crate::icons::CLOSE, tokens::ERROR),
        };
        ui.horizontal_top(|ui| {
            ui.label(crate::icons::icon(sign).color(colour));
            ui.add(egui::Label::new(text).wrap());
        });
    };
    match r {
        Ok(r) => r.lines.iter().for_each(|(l, good)| mark(ui, *good, l)),
        Err(e) => mark(ui, false, e),
    }
}

fn embed(
    ui: &mut egui::Ui,
    name: &str,
    encoders: &[&str],
    encoder: &mut String,
    targets: usize,
    pending: &mut Vec<Edit>,
) {
    if !encoders.contains(&encoder.as_str()) {
        encoders[0].clone_into(encoder);
    }
    ui.horizontal(|ui| {
        let l = ui.label("Embed with");
        egui::ComboBox::from_id_salt("encoder")
            .selected_text(encoder.as_str())
            .show_ui(ui, |ui| {
                for e in encoders {
                    ui.selectable_value(encoder, (*e).to_owned(), *e);
                }
            })
            .response
            .labelled_by(l.id);
        let mut go = |all: bool| {
            let mut args = json!({ "cluster": name, "step": EMBED, "detector": encoder });
            if all {
                args["all"] = json!(true);
            }
            pending.push(("cluster.run", args));
        };
        let this = match targets {
            0 | 1 => "This slide".to_owned(),
            n => format!("{n} selected slides"),
        };
        if ui
            .add_enabled(targets > 0, egui::Button::new(this))
            .on_hover_text("Describes the tissue in numbers. The files stay on the cluster, and the slide notes where.")
            .clicked()
        {
            go(false);
        }
        if ui.button("All slides").clicked() {
            go(true);
        }
    });
}

fn runs(ui: &mut egui::Ui, cl: &Clusters, pending: &mut Vec<Edit>) {
    if cl.shown.is_empty() {
        return;
    }
    ui.add_space(8.0);
    ui.strong("Runs");
    for r in &cl.shown {
        ui.push_id(&r.id, |ui| {
            ui.horizontal(|ui| {
                let n = r.slides.len();
                let what = match r.slides.first().filter(|_| n == 1) {
                    Some(s) => s.name.clone(),
                    None => format!("{n} slides"),
                };
                ui.label(format!("{} on {}: {what}", r.label, r.cluster.name));
                if !r.state.over() && ui.small_button("Cancel").clicked() {
                    pending.push(("cluster.cancel", json!({ "run": r.id })));
                }
            });
            if matches!(r.state, State::Queued | State::Running) {
                ui.add(egui::ProgressBar::new(r.fraction()).desired_height(6.0));
            }
            let colour = match r.state {
                State::Failed => tokens::ERROR,
                State::Done if r.message != "Finished" => tokens::WARNING,
                State::Done => tokens::SUCCESS,
                _ => tokens::TEXT_SECONDARY,
            };
            let mut text = r.message.clone();
            if n_sent(r) > 0 && r.state == State::Queued {
                text += &format!(". {} sent", plural(n_sent(r)));
            }
            if let ([one], State::Done) = (&r.slides[..], r.state)
                && let SlideState::Kept(says) = &one.state
            {
                text = format!("{text}: {says}");
            }
            ui.colored_label(colour, text);
            let failed = r.slides.iter().filter_map(|s| match &s.state {
                SlideState::Failed(e) if r.slides.len() > 1 && r.state == State::Done => {
                    Some(format!("{}: {e}", s.name))
                }
                _ => None,
            });
            let failed: Vec<String> = failed.collect();
            if !failed.is_empty() {
                ui.collapsing(format!("{} without a result", plural(failed.len())), |ui| {
                    for f in &failed {
                        ui.add(egui::Label::new(f).wrap());
                    }
                });
            }
            if let Some(t) = &r.trouble {
                ui.add(egui::Label::new(egui::RichText::new(t).color(tokens::WARNING)).wrap());
                if r.paused {
                    if ui.button("Try again").clicked() {
                        pending.push(("cluster.retry", json!({})));
                    }
                } else if !r.state.over() && r.slurm.is_some() {
                    ui.weak("The job goes on there. Patina keeps trying, and brings the results when the network is back.");
                } else if r.state.over() {
                    ui.weak("What it put on the cluster is removed when the network is back.");
                } else {
                    ui.weak("Patina keeps trying, and sends it when the network is back.");
                }
            }
        });
        ui.add_space(6.0);
    }
}

fn n_sent(r: &Run) -> usize {
    let copy = |s: &&patina_server::cluster::runs::RunSlide| matches!(s.way, Way::Copy { .. });
    r.slides.iter().filter(copy).count()
}

fn plural(n: usize) -> String {
    format!("{n} slide{}", if n == 1 { "" } else { "s" })
}

fn form(ui: &mut egui::Ui, cl: &Clusters, dlg: &mut Dialog) {
    let Some(f) = &mut dlg.form else { return };
    let c = &mut f.c;
    fn row(ui: &mut egui::Ui, name: &str, value: &mut String, hint: &str, help: &str) {
        let l = ui.label(name).on_hover_text(help);
        ui.add(
            egui::TextEdit::singleline(value)
                .hint_text(hint)
                .desired_width(280.0),
        )
        .on_hover_text(help)
        .labelled_by(l.id);
        ui.end_row();
    }
    egui::Grid::new("cluster-form")
        .num_columns(2)
        .spacing([10.0, 6.0])
        .show(ui, |ui| {
            row(ui, "Name", &mut c.name, "Our cluster", "What Patina calls it");
            row(
                ui,
                "Address",
                &mut c.host,
                "me@login.example.org",
                "The node where you submit jobs, as you type it after ssh. A name from your ~/.ssh/config works too.",
            );
            ui.label("Sign in with");
            let mine = c.key.as_ref().is_some_and(|k| cl.made_here(k));
            ui.horizontal(|ui| {
                if mine {
                    ui.label("Patina's key");
                    if ui.button("Use my own SSH setup").clicked() {
                        c.key = None;
                        c.passphrase = false;
                    }
                } else {
                    ui.weak("Your own SSH setup. You can make a key for Patina after saving.");
                }
            });
            ui.end_row();
            row(
                ui,
                "Folder there",
                &mut c.folder,
                "~/patina",
                "Where Patina keeps a run's files and embeddings. The compute nodes must see it too.",
            );
            row(
                ui,
                "patina-server",
                &mut c.program,
                "~/patina/patina-server",
                "The program on the cluster, of the same version as this app",
            );
            row(
                ui,
                "Models folder",
                &mut c.models,
                "~/patina/models",
                "Where the detection models and encoders are on the cluster",
            );
            row(
                ui,
                "Container command",
                &mut c.wrap,
                "none",
                "What runs the program, if it is in a container, such as apptainer exec --nv ~/patina/patina.sif",
            );
            row(
                ui,
                "Slurm options",
                &mut c.sbatch,
                "--partition gpu --gres gpu:1 --time 4:00:00",
                "Options for sbatch, as in your own job scripts",
            );
            let l = ui.label("Run networks on");
            egui::ComboBox::from_id_salt("device")
                .selected_text(if c.device.starts_with("cuda") { "NVIDIA GPU" } else { "Processor" })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut c.device, "cpu".into(), "Processor");
                    ui.selectable_value(&mut c.device, "cuda".into(), "NVIDIA GPU")
                        .on_hover_text("Ask Slurm for one in the options above");
                })
                .response
                .labelled_by(l.id);
            ui.end_row();
            let l = ui.label("Data it may have");
            ui.horizontal(|ui| {
                egui::ComboBox::from_id_salt("allows")
                    .selected_text(class_name(c.allows.class))
                    .show_ui(ui, |ui| {
                        for class in Class::ALL {
                            ui.selectable_value(&mut c.allows.class, class, class_name(class));
                        }
                    })
                    .response
                    .on_hover_text("The most private data your site approved the cluster for. A slide file on this computer counts as identified unless its data tag or place says otherwise.")
                    .labelled_by(l.id);
                ui.checkbox(&mut c.allows.sensitive, "Sensitive too");
            });
            ui.end_row();
        });
    ui.add_space(6.0);
    ui.label("Folders both see. Slides in them are read there; others are copied for the run.");
    let mut gone = None;
    for (i, m) in c.folders.iter_mut().enumerate() {
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut m.here)
                    .hint_text("/Volumes/slides")
                    .desired_width(180.0),
            )
            .accessible_name(format!("Folder {} on this computer", i + 1));
            ui.label("is");
            ui.add(
                egui::TextEdit::singleline(&mut m.there)
                    .hint_text("/data/slides")
                    .desired_width(180.0),
            )
            .accessible_name(format!("Folder {} on the cluster", i + 1));
            if ui.button("Remove").clicked() {
                gone = Some(i);
            }
        });
    }
    if let Some(i) = gone {
        c.folders.remove(i);
    }
    if ui.button("Add a folder").clicked() {
        c.folders.push(FolderMap::default());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_command_adds_the_key_and_nothing_else() {
        let c = add_command("me@cluster", "restrict ssh-ed25519 AAAA patina");
        assert_eq!(
            c,
            "ssh me@cluster 'umask 077; mkdir -p ~/.ssh; echo \"restrict ssh-ed25519 AAAA patina\" >> ~/.ssh/authorized_keys'"
        );
    }

    #[test]
    fn a_cluster_is_kept_changed_and_removed() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = egui::Context::default();
        let mut cl = Clusters::open(Some(dir.path()), &ctx);
        let set = |cl: &mut Clusters, was: Option<&str>, name: &str| {
            let c = json!({ "name": name, "host": "cluster" });
            cl.op(&ctx, "set", &json!({ "cluster": c, "was": was }))
        };
        set(&mut cl, None, " One ").unwrap();
        assert!(set(&mut cl, None, "One").is_err());
        set(&mut cl, Some("One"), "Two").unwrap();
        let cl = Clusters::open(Some(dir.path()), &ctx);
        let names: Vec<_> = cl.places().into_iter().map(|p| p.name).collect();
        assert_eq!(names, ["Two"]);
        // Public data only until someone says otherwise.
        assert_eq!(cl.list[0].allows.class, Class::Public);
    }
}
