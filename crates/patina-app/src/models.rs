//! Downloading models and choosing the data folder they go in.
//!
//! The data folder is where Patina keeps what it downloads. It is
//! `PATINA_DATA_DIR` if set, else the folder chosen in the settings
//! (`settings.json` in the settings folder), else the platform default.
//! Models go in its `models` folder; see [`patina_analysis::fetch`].

use std::path::{Path, PathBuf};
use std::sync::Arc;

use patina_analysis::fetch::{self, Manifest, Offer};
use patina_api::{Progress, Value, json};

use crate::loader::Job;

// ---- settings ----

/// `settings.json` in the settings folder, as JSON so keys this version
/// does not know are kept.
#[derive(Debug, Default, Clone)]
pub struct Settings(serde_json::Map<String, Value>);

impl Settings {
    pub fn load(config_dir: &Path) -> Self {
        Self(
            std::fs::read_to_string(config_dir.join("settings.json"))
                .ok()
                .and_then(|t| serde_json::from_str(&t).ok())
                .unwrap_or_default(),
        )
    }

    pub fn save(&self, config_dir: &Path) -> Result<(), String> {
        std::fs::create_dir_all(config_dir)
            .map_err(|e| format!("{}: {e}", config_dir.display()))?;
        let p = config_dir.join("settings.json");
        let text = serde_json::to_string_pretty(&self.0).expect("json");
        std::fs::write(&p, text).map_err(|e| format!("{}: {e}", p.display()))
    }

    pub fn get(&self, key: &str) -> Option<&Value> {
        self.0.get(key)
    }

    pub fn data_dir(&self) -> Option<PathBuf> {
        self.0
            .get("data_dir")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
    }

    pub fn set_data_dir(&mut self, dir: Option<&Path>) {
        match dir {
            Some(d) => {
                self.0
                    .insert("data_dir".into(), Value::String(d.display().to_string()));
            }
            None => {
                self.0.remove("data_dir");
            }
        }
    }
}

/// Apply the saved data folder at start.
pub fn apply_settings(config_dir: Option<&Path>) {
    let s = config_dir.map(Settings::load).unwrap_or_default();
    patina_analysis::set_data_dir(s.data_dir());
}

/// The data folder as JSON for `settings.data-folder`.
pub fn data_folder_json(config_dir: Option<&Path>) -> Value {
    let chosen = config_dir.and_then(|d| Settings::load(d).data_dir());
    let from = if std::env::var_os("PATINA_DATA_DIR").is_some_and(|d| !d.is_empty()) {
        "env"
    } else if chosen.is_some() {
        "settings"
    } else {
        "default"
    };
    json!({
        "path": patina_analysis::data_dir().map(|p| p.display().to_string()),
        "from": from,
        "default": patina_analysis::model::default_data_dir().map(|p| p.display().to_string()),
        "models": patina_analysis::user_model_dir().map(|p| p.display().to_string()),
        "model_folders": patina_analysis::model_dirs().iter().map(|p| p.display().to_string()).collect::<Vec<_>>(),
        "can_save": config_dir.is_some(),
    })
}

/// Choose the data folder (`None`: back to the default) and save it.
pub fn set_data_folder(config_dir: Option<&Path>, path: Option<String>) -> Result<Value, String> {
    let dir = config_dir.ok_or("no settings folder, so the choice cannot be saved")?;
    let path = path.filter(|p| !p.trim().is_empty()).map(PathBuf::from);
    if let Some(p) = &path {
        if !p.is_absolute() {
            return Err(format!("{} is not an absolute path", p.display()));
        }
        std::fs::create_dir_all(p).map_err(|e| format!("{}: {e}", p.display()))?;
    }
    let mut s = Settings::load(dir);
    s.set_data_dir(path.as_deref());
    s.save(dir)?;
    patina_analysis::set_data_dir(path);
    Ok(data_folder_json(config_dir))
}

// ---- the download ----

/// A model download running on a worker thread.
pub struct Download {
    pub names: Vec<String>,
    pub source: String,
    pub dest: PathBuf,
    pub progress: Arc<Progress>,
    pub job: Job<Result<Vec<Offer>, String>>,
    pub started: std::time::Instant,
}

impl Download {
    pub fn start(
        ctx: &egui::Context,
        names: Vec<String>,
        source: Option<String>,
    ) -> Result<Self, String> {
        let dest = patina_analysis::user_model_dir().ok_or("no data folder; set one first")?;
        let source = source.unwrap_or_else(fetch::default_source);
        let progress = Arc::new(Progress::new());
        let (p, s, d, n) = (
            progress.clone(),
            source.clone(),
            dest.clone(),
            names.clone(),
        );
        let job = Job::spawn(ctx, move || fetch::install(&s, &d, &n, &p));
        Ok(Self {
            names,
            source,
            dest,
            progress,
            job,
            started: std::time::Instant::now(),
        })
    }

    pub fn status(&self) -> Value {
        let (done, total) = self.progress.counts();
        json!({
            "state": if self.progress.cancelled() { "cancelling" } else { "running" },
            "models": self.names,
            "source": self.source,
            "folder": self.dest.display().to_string(),
            "files_done": done,
            "files": total,
            "message": self.progress.message(),
            "seconds": self.started.elapsed().as_secs_f64(),
        })
    }
}

/// What a source offers, with which models are already installed.
pub fn available(source: Option<String>) -> Result<Value, String> {
    let source = source.unwrap_or_else(fetch::default_source);
    let m = fetch::manifest(&source)?;
    Ok(offers_json(&source, &m))
}

fn offers_json(source: &str, m: &Manifest) -> Value {
    let installed: Vec<String> = patina_analysis::find_models(&patina_analysis::model_dirs())
        .into_iter()
        .map(|c| c.name)
        .collect();
    let models: Vec<Value> = m
        .models
        .iter()
        .map(|o| {
            json!({
                "name": o.name,
                "title": o.title,
                "licence": o.licence,
                "gated": o.gated,
                "training_data_licence": o.training_data_licence,
                "size": o.files.iter().map(|f| f.size).sum::<u64>(),
                "installed": installed.contains(&o.name),
            })
        })
        .collect();
    json!({ "source": source, "models": models })
}

// ---- the dialog ----

/// The Download models dialog.
pub struct ModelsDraft {
    /// The source's offer, read in the background when the dialog opens.
    offer: Option<Job<Result<Value, String>>>,
    listed: Result<Value, String>,
    chosen: Vec<String>,
}

impl ModelsDraft {
    pub fn new(ctx: &egui::Context) -> Self {
        Self {
            offer: Some(Job::spawn(ctx, || available(None))),
            listed: Ok(Value::Null),
            chosen: Vec::new(),
        }
    }
}

/// Draw the dialog. Returns the dialog to keep (if still open) and a
/// command to run.
/// Models up to this size start ticked in the Download models dialog.
const PRESELECT_MAX_BYTES: f64 = 100e6;

/// `n` bytes for people: MB below a gigabyte, GB above.
fn size_label(n: f64) -> String {
    if n >= 1e9 {
        format!("{:.1} GB", n / 1e9)
    } else {
        format!("{:.1} MB", n / 1e6)
    }
}

pub fn dialog(
    ctx: &egui::Context,
    mut d: ModelsDraft,
    folder: &Value,
    download: Option<&Value>,
    last: &Value,
) -> (Option<ModelsDraft>, Option<crate::annotate::Edit>) {
    if let Some(job) = &mut d.offer {
        if let Some(r) = job.take() {
            d.offer = None;
            if let Ok(v) = &r {
                d.chosen = v["models"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|m| m["installed"] != true)
                    // Large downloads (Cellpose-SAM is 1.2 GB) are opt-in;
                    // the small models start ticked.
                    .filter(|m| m["size"].as_f64().unwrap_or(0.0) <= PRESELECT_MAX_BYTES)
                    .filter_map(|m| m["name"].as_str().map(str::to_owned))
                    .collect();
            }
            d.listed = r;
        } else {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
    }
    let mut open = !crate::dialog::escape(ctx);
    let mut run = None;
    crate::dialog::window("Download models", ctx)
        .open(&mut open)
        .resizable(false)
        .default_width(460.0)
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label("Data folder");
                ui.monospace(folder["path"].as_str().unwrap_or("(none)"));
            });
            ui.horizontal(|ui| {
                let can = folder["can_save"] == true && folder["from"] != "env";
                if ui.add_enabled(can, egui::Button::new("Change…")).clicked()
                    && let Some(p) = rfd::FileDialog::new().pick_folder()
                {
                    run = Some((
                        "settings.data-folder",
                        json!({ "path": p.to_string_lossy() }),
                    ));
                }
                if ui
                    .add_enabled(
                        can && folder["from"] == "settings",
                        egui::Button::new("Use default"),
                    )
                    .clicked()
                {
                    run = Some(("settings.data-folder", json!({ "reset": true })));
                }
                if folder["from"] == "env" {
                    ui.weak("Set by PATINA_DATA_DIR");
                }
            });
            ui.weak("Models are saved in its models folder.");
            ui.separator();
            if d.offer.is_some() {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Reading the list of models…");
                });
            }
            match &d.listed {
                Err(e) => {
                    ui.colored_label(crate::theme::tokens::WARNING, e);
                }
                Ok(v) => {
                    for m in v["models"].as_array().into_iter().flatten() {
                        let name = m["name"].as_str().unwrap_or_default().to_owned();
                        let mut on = d.chosen.contains(&name);
                        let size = size_label(m["size"].as_f64().unwrap_or(0.0));
                        let title = m["title"].as_str().unwrap_or(&name);
                        let label = if m["installed"] == true {
                            format!("{title} ({size}, installed)")
                        } else {
                            format!("{title} ({size})")
                        };
                        if ui.checkbox(&mut on, label).changed() {
                            d.chosen.retain(|n| *n != name);
                            if on {
                                d.chosen.push(name.clone());
                            }
                        }
                        let mut lic = format!("Licence {}", m["licence"].as_str().unwrap_or("?"));
                        if let Some(t) = m["training_data_licence"]
                            .as_str()
                            .filter(|t| !t.is_empty())
                        {
                            lic.push_str(&format!("; training data {t}"));
                        }
                        ui.indent(name.as_str(), |ui| {
                            ui.add(egui::Label::new(egui::RichText::new(lic).weak()).wrap());
                            if let Some(page) = m["gated"].as_str() {
                                ui.hyperlink_to("Ask its authors for access", page);
                            }
                        });
                    }
                }
            }
            ui.separator();
            if let Some(s) = download {
                ui.horizontal(|ui| {
                    let (done, total) = (s["files_done"].as_f64(), s["files"].as_f64());
                    let f = match (done, total) {
                        (Some(a), Some(b)) if b > 0.0 => (a / b) as f32,
                        _ => 0.0,
                    };
                    ui.add(egui::ProgressBar::new(f).desired_width(200.0));
                    ui.label(s["message"].as_str().unwrap_or(""));
                });
            } else {
                match last["state"].as_str() {
                    Some("done") => {
                        ui.label(format!(
                            "Installed {}.",
                            last["models"]
                                .as_array()
                                .map(|a| a
                                    .iter()
                                    .filter_map(Value::as_str)
                                    .collect::<Vec<_>>()
                                    .join(", "))
                                .unwrap_or_default()
                        ));
                    }
                    Some("failed") => {
                        ui.colored_label(
                            crate::theme::tokens::WARNING,
                            last["error"].as_str().unwrap_or("failed"),
                        );
                    }
                    _ => {}
                }
                if ui
                    .add_enabled(!d.chosen.is_empty(), egui::Button::new("Download"))
                    .clicked()
                {
                    run = Some(("analysis.download-models", json!({ "models": d.chosen })));
                }
            }
        });
    let reopen = run
        .as_ref()
        .is_some_and(|(id, _)| *id == "settings.data-folder");
    if !open {
        (None, run)
    } else if reopen {
        // The installed flags depend on the folder: read the offer again.
        (Some(ModelsDraft::new(ctx)), run)
    } else {
        (Some(d), run)
    }
}
