//! The cluster's side of [`super`]: do the work a folder describes and leave
//! the results in it. Nothing here talks to anyone, so the machine needs no
//! way back to the computer that asked.
//!
//! In a run's folder:
//!
//! - `job.json`: what to do ([`JobFile`]);
//! - `in/`: copies of slides the cluster does not have, named by number;
//! - `out/N`: the result of slide N ([`Outcome::encode`]), there only once it
//!   is complete;
//! - `progress.json`: how far it is ([`Said`]);
//! - `done`: written last, when every slide has a result.
//!
//! A job that is stopped and started again skips the slides with a result.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use patina_core::{Detector, Progress};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::governance::Tag;
use crate::launcher::write_private;
use crate::steps::{Outcome, SlideTask, Tools, compute, outcome, stamped};

/// The version of what the two sides write for each other.
pub const FORMAT: u32 = 1;

/// How often progress is written.
const SAY: Duration = Duration::from_secs(3);

/// `job.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct JobFile {
    pub format: u32,
    pub kind: String,
    /// The detector, or the encoder.
    pub detector: Option<String>,
    #[serde(default)]
    pub params: Value,
    /// The part of the slide to look at; all of it when left out.
    #[serde(default)]
    pub region: Option<patina_core::Region>,
    /// What embeddings are filed under.
    pub project: String,
    /// The folder with models on the cluster.
    pub models: Option<String>,
    pub device: Option<String>,
    pub slides: Vec<JobSlide>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct JobSlide {
    /// A path relative to the folder is a copy in it.
    #[serde(flatten)]
    pub task: SlideTask,
    pub data: Tag,
}

/// `progress.json`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Said {
    /// Slides finished.
    pub slides: usize,
    /// How far the present slide is.
    #[serde(default)]
    pub done: usize,
    #[serde(default)]
    pub total: usize,
    #[serde(default)]
    pub message: String,
}

/// `patina-server worker about`.
pub fn about(models: Option<&str>) -> Value {
    let dirs = model_dirs(models);
    let detectors = patina_analysis::detectors_in(&dirs);
    json!({
        "format": FORMAT,
        "version": env!("CARGO_PKG_VERSION"),
        "detectors": detectors
            .iter()
            .map(|d| crate::analysis::detector_json(d.as_ref()))
            .collect::<Vec<_>>(),
        "encoders": crate::steps::encoders(&dirs),
        "cuda": cfg!(feature = "cuda"),
    })
}

fn model_dirs(models: Option<&str>) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(v) = std::env::var_os("PATINA_MODELS") {
        dirs.extend(std::env::split_paths(&v).filter(|p| !p.as_os_str().is_empty()));
    }
    dirs.extend(models.map(home));
    dirs
}

/// `~/x` as a path on this computer.
fn home(path: &str) -> PathBuf {
    match (path.strip_prefix("~/"), std::env::var_os("HOME")) {
        (Some(rest), Some(h)) => Path::new(&h).join(rest),
        _ => PathBuf::from(path),
    }
}

/// Write a file so that whoever sees it sees all of it.
fn put(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let part = path.with_extension("part");
    write_private(&part, bytes)?;
    std::fs::rename(&part, path).map_err(|e| format!("{}: {e}", path.display()))
}

/// `patina-server worker exec --folder DIR`.
pub fn exec(dir: &Path) -> Result<(), String> {
    let dir = std::path::absolute(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let file = dir.join("job.json");
    let text = std::fs::read(&file).map_err(|e| format!("{}: {e}", file.display()))?;
    let job: JobFile =
        serde_json::from_slice(&text).map_err(|e| format!("{}: {e}", file.display()))?;
    if job.format != FORMAT {
        return Err(format!(
            "this patina-server ({}) does not read what the app wrote (format {}): \
             use the same version on both",
            env!("CARGO_PKG_VERSION"),
            job.format
        ));
    }
    std::fs::create_dir_all(dir.join("out")).map_err(|e| format!("{}: {e}", dir.display()))?;
    let dirs = model_dirs(job.models.as_deref());
    // What stops every slide is every slide's result.
    let ready = match job.device.as_deref().filter(|d| !d.is_empty()) {
        Some(d) => patina_analysis::device::choose(d),
        None => Ok(()),
    };
    let detectors = patina_analysis::detectors_in(&dirs);
    let mut failed = 0;
    for (n, s) in job.slides.iter().enumerate() {
        let out = dir.join("out").join(n.to_string());
        if out.exists() {
            continue;
        }
        let made = match &ready {
            Ok(()) => one(&dir, &job, n, s, &detectors, &dirs)?,
            Err(e) => Outcome::Failed(e.clone()),
        };
        if let Outcome::Failed(e) = &made {
            eprintln!("slide {} of {}: {e}", n + 1, job.slides.len());
            failed += 1;
        }
        put(&out, &made.encode()?)?;
    }
    put(&dir.join("done"), b"")?;
    println!("{} slides, {failed} failed", job.slides.len());
    Ok(())
}

/// One slide's result, telling how far it is meanwhile.
fn one(
    dir: &Path,
    job: &JobFile,
    n: usize,
    s: &JobSlide,
    detectors: &[Arc<dyn Detector>],
    models: &[PathBuf],
) -> Result<Outcome, String> {
    let mut slide = s.task.clone();
    slide.at.clone_from(&slide.uri);
    if slide.uri.starts_with("in/") {
        slide.uri = dir.join(&slide.uri).display().to_string();
    }
    let task = json!({
        "params": job.params, "region": job.region, "project": job.project, "data": s.data,
    });
    let results = dir.ancestors().nth(2).map(|p| p.join("results"));
    let tools = Tools {
        detectors,
        models,
        results,
    };
    let progress = Progress::new();
    let over = AtomicBool::new(false);
    let made = std::thread::scope(|scope| {
        let saying = scope.spawn(|| {
            // Said at least once, also of a slide that is over at once.
            loop {
                let (done, total) = progress.counts();
                let said = Said {
                    slides: n,
                    done,
                    total,
                    message: progress.message(),
                };
                if let Err(e) = put(
                    &dir.join("progress.json"),
                    json!(said).to_string().as_bytes(),
                ) {
                    eprintln!("{e}");
                }
                if over.load(Ordering::Relaxed) {
                    break;
                }
                std::thread::park_timeout(SAY);
            }
        });
        let made = outcome(&progress, || {
            compute(
                &job.kind,
                job.detector.as_deref(),
                &task,
                &slide,
                &tools,
                &|| Err("this step needs a server".into()),
                &progress,
            )
        });
        over.store(true, Ordering::Relaxed);
        saying.thread().unpark();
        made
    });
    match made {
        Some(Outcome::Cells(d)) => Ok(Outcome::Cells(stamped(&d, |run| {
            run.insert("device".into(), json!(patina_analysis::device::describe()));
        })?)),
        Some(o) => Ok(o),
        None => Err(patina_core::analysis::CANCELLED.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(dir: &Path, slides: &[&str]) {
        let slides = slides.iter().enumerate().map(|(i, uri)| JobSlide {
            task: SlideTask {
                slide: i.to_string(),
                uri: (*uri).to_owned(),
                at: String::new(),
                record: None,
            },
            data: Tag::STRICTEST,
        });
        let job = JobFile {
            format: FORMAT,
            kind: crate::steps::DETECT.into(),
            detector: Some("nuclei-threshold".into()),
            params: json!({}),
            region: Some(patina_core::Region::rect(700.0, 700.0, 1300.0, 1300.0)),
            project: "library".into(),
            models: None,
            device: None,
            slides: slides.collect(),
        };
        std::fs::write(dir.join("job.json"), json!(job).to_string()).unwrap();
    }

    #[test]
    fn a_folder_gets_a_result_for_every_slide_and_keeps_those_it_has() {
        let base = tempfile::tempdir().unwrap();
        let dir = base.path().join("runs/r1");
        std::fs::create_dir_all(dir.join("out")).unwrap();
        job(
            &dir,
            &["patina:synthetic?size=2000x2000", "in/1.svs", "patina:demo"],
        );
        std::fs::write(dir.join("out/2"), b"kept").unwrap();
        exec(&dir).unwrap();
        let read = |n: &str| std::fs::read(dir.join("out").join(n)).unwrap();
        let Outcome::Cells(cells) = Outcome::decode(&read("0")).unwrap() else {
            panic!("no cells");
        };
        let cells = patina_core::Detections::decode(&cells).unwrap();
        assert!(!cells.is_empty());
        // Only in the region asked for.
        assert!((0..cells.len()).all(|i| {
            let c = cells.centroid(i);
            c.iter().all(|v| (700.0..1300.0).contains(v))
        }));
        assert!(matches!(
            Outcome::decode(&read("1")).unwrap(),
            Outcome::Failed(_)
        ));
        assert_eq!(read("2"), b"kept");
        assert!(dir.join("done").exists());
        let said: Said =
            serde_json::from_slice(&std::fs::read(dir.join("progress.json")).unwrap()).unwrap();
        assert_eq!(said.slides, 1);
    }

    #[test]
    fn another_format_is_refused_whole() {
        let base = tempfile::tempdir().unwrap();
        let dir = base.path().join("runs/r1");
        std::fs::create_dir_all(&dir).unwrap();
        job(&dir, &["patina:demo"]);
        let text = std::fs::read_to_string(dir.join("job.json")).unwrap();
        std::fs::write(
            dir.join("job.json"),
            text.replace("\"format\":1", "\"format\":9"),
        )
        .unwrap();
        assert!(exec(&dir).unwrap_err().contains("same version"));
        assert!(!dir.join("done").exists());
    }
}
