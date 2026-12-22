//! Worker jobs as Slurm batch jobs: `patina-server worker --slurm` on a
//! cluster login node claims the server's jobs like any worker, but runs
//! each one with `sbatch` on a compute node, which reads the slide from the
//! cluster's own storage and sends the results back itself.
//!
//! For each job the worker writes the job's details to a spool folder the
//! compute nodes also see (never the token: the batch job inherits
//! `PATINA_TOKEN` from the worker's environment, as `sbatch` passes it on),
//! and submits `patina-server worker exec <file>`, wrapped in a container
//! command if one is given (`--wrap-with "apptainer exec --nv image.sif"`).
//! While Slurm holds the job in its queue, the worker reports for it, so its
//! claim on the server does not run out, and cancels it with `scancel` when
//! someone cancels the Patina job. Once it runs, the batch job reports for
//! itself. A batch job that ends without sending results fails the Patina
//! job, with the end of its log.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::{Value, json};

use crate::worker::{Client, WorkerOptions};

/// How the worker submits jobs to Slurm.
#[derive(Debug, Clone)]
pub struct SlurmOptions {
    /// More `sbatch` options, such as `--partition gpu --gres gpu:1`.
    pub sbatch_args: Vec<String>,
    /// A command the job runs inside, such as `apptainer exec --nv x.sif`.
    pub wrap_with: Vec<String>,
    /// A folder the compute nodes also see: each job's details and log.
    pub spool: PathBuf,
    /// Batch jobs submitted at once.
    pub max_jobs: usize,
    /// The `patina-server` the compute nodes run.
    pub exe: PathBuf,
    /// The storage locations file, as the compute nodes see it.
    pub storage: PathBuf,
    /// The models folder, as the compute nodes see it.
    pub models: Option<PathBuf>,
}

/// A Patina job submitted to Slurm.
struct Batch {
    id: String,
    slurm: String,
    file: PathBuf,
    /// Seen running: the batch job reports for itself from then on.
    started: bool,
}

fn done_file(file: &Path) -> PathBuf {
    file.with_extension("done")
}

fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// Claim jobs and submit them until `stop` is set (with `once`: one job,
/// waited for).
pub(crate) fn run(
    client: &Client,
    opts: &WorkerOptions,
    slurm: &SlurmOptions,
    locations: &[String],
    detectors: &[String],
    stop: &AtomicBool,
) -> Result<(), String> {
    std::fs::create_dir_all(&slurm.spool).map_err(|e| format!("{}: {e}", slurm.spool.display()))?;
    let mut live: Vec<Batch> = Vec::new();
    let mut claimed = 0usize;
    while !stop.load(Ordering::Relaxed) {
        if live.len() < slurm.max_jobs && !(opts.once && claimed > 0) {
            let got = client.post_json(
                "/api/v1/worker/claim",
                &json!({ "name": opts.name, "locations": locations, "kinds": ["detect"], "detectors": detectors, "device": opts.device }),
            )?;
            let job = &got["job"];
            if !job.is_null() {
                claimed += 1;
                let id = job["id"].as_str().unwrap_or_default().to_owned();
                match submit(opts, slurm, job) {
                    Ok(b) => {
                        log::info!("job {id}: Slurm job {}", b.slurm);
                        report(
                            client,
                            &opts.name,
                            &b,
                            &format!("Waiting in the Slurm queue as job {}", b.slurm),
                        );
                        live.push(b);
                    }
                    Err(e) => fail(
                        client,
                        &opts.name,
                        &id,
                        &format!("could not submit it to Slurm: {e}"),
                    ),
                }
                // Ask again at once while there may be more.
                continue;
            } else if opts.once && claimed == 0 && live.is_empty() {
                return Ok(());
            }
        }
        live.retain_mut(|b| watch(client, opts, b));
        if opts.once && claimed > 0 && live.is_empty() {
            return Ok(());
        }
        std::thread::sleep(opts.poll);
    }
    Ok(())
}

/// Write the job's details and `sbatch` it.
fn submit(opts: &WorkerOptions, slurm: &SlurmOptions, job: &Value) -> Result<Batch, String> {
    let id = job["id"].as_str().ok_or("the job has no id")?.to_owned();
    if !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
        return Err(format!("unexpected job id {id:?}"));
    }
    let file = slurm.spool.join(format!("{id}.json"));
    let details = json!({
        "server": opts.server,
        "name": opts.name,
        "ca_cert": opts.ca_cert,
        "storage": slurm.storage,
        "models": slurm.models,
        "device": opts.device,
        "job": job,
    });
    write_private(&file, details.to_string().as_bytes())?;
    let _ = std::fs::remove_file(done_file(&file));
    let mut inner: Vec<String> = slurm.wrap_with.iter().map(|w| quote(w)).collect();
    inner.push(quote(&slurm.exe.display().to_string()));
    inner.extend(["worker".into(), "exec".into()]);
    inner.push(quote(&file.display().to_string()));
    // The batch job gets the token through its environment (sbatch passes
    // the environment on unless told --export=NONE), never through a file.
    let out = Command::new("sbatch")
        .env("PATINA_TOKEN", &opts.token)
        .arg("--parsable")
        .arg(format!("--job-name=patina-{id}"))
        .arg(format!(
            "--output={}",
            slurm.spool.join(format!("{id}.log")).display()
        ))
        .args(&slurm.sbatch_args)
        .arg(format!("--wrap={}", inner.join(" ")))
        .output()
        .map_err(|e| format!("sbatch: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "sbatch: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let slurm_id = text.trim().split(';').next().unwrap_or("").to_owned();
    if slurm_id.is_empty() {
        return Err("sbatch gave no job id".into());
    }
    Ok(Batch {
        id,
        slurm: slurm_id,
        file,
        started: false,
    })
}

fn write_private(path: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write;
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    o.open(path)
        .and_then(|mut f| f.write_all(bytes))
        .map_err(|e| format!("{}: {e}", path.display()))
}

/// Slurm's state for a job, or `None` once it has left the queue.
fn state(slurm: &str) -> Option<String> {
    let out = Command::new("squeue")
        .args(["-h", "-j", slurm, "-o", "%T"])
        .output()
        .ok()?;
    let s = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    (out.status.success() && !s.is_empty()).then_some(s)
}

/// Look at a submitted job; `false` once nothing more is to be done.
fn watch(client: &Client, opts: &WorkerOptions, b: &mut Batch) -> bool {
    if done_file(&b.file).exists() {
        log::info!("job {}: Slurm job {} finished", b.id, b.slurm);
        return false;
    }
    match state(&b.slurm).as_deref() {
        Some("PENDING" | "CONFIGURING" | "REQUEUED" | "SUSPENDED") if !b.started => {
            if report(
                client,
                &opts.name,
                b,
                &format!("Waiting in the Slurm queue as job {}", b.slurm),
            ) {
                let _ = Command::new("scancel").arg(&b.slurm).status();
                fail(client, &opts.name, &b.id, patina_core::analysis::CANCELLED);
                return false;
            }
            true
        }
        Some(_) => {
            b.started = true;
            true
        }
        None => {
            // It may have just written its marker.
            std::thread::sleep(std::time::Duration::from_millis(500));
            if done_file(&b.file).exists() {
                return false;
            }
            let log = std::fs::read_to_string(b.file.with_extension("log")).unwrap_or_default();
            let tail: Vec<&str> = log.lines().rev().take(5).collect();
            let tail: Vec<&str> = tail.into_iter().rev().collect();
            fail(
                client,
                &opts.name,
                &b.id,
                &if tail.is_empty() {
                    format!(
                        "Slurm job {} ended without sending results or writing a log (was it cancelled in Slurm?)",
                        b.slurm
                    )
                } else {
                    format!(
                        "Slurm job {} ended without sending results: {}",
                        b.slurm,
                        tail.join(" / ")
                    )
                },
            );
            false
        }
    }
}

/// Report for a queued batch job; returns whether to cancel it.
fn report(client: &Client, name: &str, b: &Batch, message: &str) -> bool {
    match client.post_json(
        &format!("/api/v1/worker/jobs/{}/report", b.id),
        &json!({ "name": name, "done": 0, "total": 0, "message": message }),
    ) {
        Ok(r) => r["cancel"] == true,
        Err(e) => {
            log::warn!("job {}: report: {e}", b.id);
            false
        }
    }
}

fn fail(client: &Client, name: &str, id: &str, error: &str) {
    if let Err(e) = client.post_json(
        &format!("/api/v1/worker/jobs/{id}/fail"),
        &json!({ "name": name, "error": error }),
    ) {
        log::warn!("job {id}: could not say it failed: {e}");
    }
}

/// `patina-server worker exec FILE`: run one job a `--slurm` worker
/// submitted, on the compute node, and send its results.
pub fn exec(file: &Path) -> Result<(), String> {
    let text = std::fs::read_to_string(file).map_err(|e| format!("{}: {e}", file.display()))?;
    let d: Value = serde_json::from_str(&text).map_err(|e| format!("{}: {e}", file.display()))?;
    let token = std::env::var("PATINA_TOKEN")
        .map_err(|_| "PATINA_TOKEN is not set in the batch job's environment".to_owned())?;
    let server = d["server"].as_str().ok_or("no server")?;
    let name = d["name"].as_str().ok_or("no worker name")?;
    let ca = d["ca_cert"].as_str().map(PathBuf::from);
    let client = Client::new(server, &token, ca.as_deref())?;
    let job = &d["job"];
    let id = job["id"].as_str().unwrap_or_default().to_owned();
    let result = (|| {
        if let Some(dev) = d["device"].as_str() {
            patina_analysis::device::choose(dev)?;
        }
        let storage = PathBuf::from(d["storage"].as_str().ok_or("no storage file")?);
        let locations = patina_slide::locations::load_file(&storage).map_err(|e| e.to_string())?;
        patina_slide::locations::set(locations);
        let mut dirs = Vec::new();
        if let Some(v) = std::env::var_os("PATINA_MODELS") {
            dirs.extend(std::env::split_paths(&v).filter(|p| !p.as_os_str().is_empty()));
        }
        if let Some(m) = d["models"].as_str() {
            dirs.push(PathBuf::from(m));
        }
        let detectors = patina_analysis::detectors_in(&dirs);
        crate::worker::run_detect(&client, name, job, &detectors)
    })();
    let outcome = match &result {
        Ok(n) => {
            println!("job {id}: sent {n} objects");
            Ok(())
        }
        Err(e) => {
            eprintln!("job {id}: {e}");
            fail(&client, name, &id, e);
            Err(e.clone())
        }
    };
    write_private(&done_file(file), b"")?;
    outcome
}
