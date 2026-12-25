//! Worker jobs as Slurm batch jobs: `patina-server worker --slurm` on a
//! cluster login node claims the server's jobs like any worker, but runs
//! each one with `sbatch` on a compute node, which reads the slide from the
//! cluster's own storage and sends the results back itself.
//!
//! This is one [`Launcher`]; [`crate::launcher`] has the part every backend
//! shares. For each job the worker writes the job's details to a spool
//! folder the compute nodes also see (never the token: the batch job
//! inherits `PATINA_TOKEN` from the worker's environment, as `sbatch` passes
//! it on), and submits `patina-server worker exec <file>`, wrapped in a
//! container command if one is given (`--wrap-with "apptainer exec --nv
//! image.sif"`). While Slurm holds the job in its queue, the worker reports
//! for it and cancels it with `scancel` when someone cancels the Patina job.

use std::process::Command;

use crate::launcher::{LaunchOptions, Launcher, Run, State};

/// How the worker submits jobs to Slurm.
#[derive(Debug, Clone)]
pub struct SlurmOptions {
    /// More `sbatch` options, such as `--partition gpu --gres gpu:1`.
    pub sbatch_args: Vec<String>,
    /// The spool folder, container and paths the compute nodes see.
    pub launch: LaunchOptions,
}

/// The Slurm launcher.
pub struct Slurm {
    pub opts: SlurmOptions,
}

pub(crate) fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

impl Launcher for Slurm {
    fn backend(&self) -> &str {
        "Slurm"
    }

    fn max_jobs(&self) -> usize {
        self.opts.launch.max_jobs
    }

    fn submit(&mut self, run: &Run, token: &str) -> Result<String, String> {
        let l = &self.opts.launch;
        let file = l.write(run)?;
        let inner: Vec<String> = l.command(&file).iter().map(|w| quote(w)).collect();
        // The batch job gets the token through its environment (sbatch passes
        // the environment on unless told --export=NONE), never through a file.
        let out = Command::new("sbatch")
            .env("PATINA_TOKEN", token)
            .arg("--parsable")
            .arg(format!("--job-name=patina-{}", run.id))
            .arg(format!("--output={}", l.log_file(run).display()))
            .args(&self.opts.sbatch_args)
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
        let id = text.trim().split(';').next().unwrap_or("").to_owned();
        if id.is_empty() {
            return Err("sbatch gave no job id".into());
        }
        Ok(id)
    }

    fn poll(&mut self, run: &Run, handle: &str) -> State {
        let l = &self.opts.launch;
        if l.finished(run) {
            return State::Done;
        }
        match state(handle).as_deref() {
            Some("PENDING" | "CONFIGURING" | "REQUEUED" | "SUSPENDED") => State::Queued,
            Some(_) => State::Running,
            None => {
                // It may have just written its marker.
                std::thread::sleep(std::time::Duration::from_millis(500));
                if l.finished(run) {
                    return State::Done;
                }
                let tail = l.log_tail(run, 5);
                State::Failed(if tail.is_empty() {
                    "no log either (was it cancelled in Slurm?)".into()
                } else {
                    tail
                })
            }
        }
    }

    fn cancel(&mut self, _run: &Run, handle: &str) {
        let _ = Command::new("scancel").arg(handle).status();
    }
}

/// Slurm's state for a job, or `None` once it has left the queue.
pub(crate) fn state(slurm: &str) -> Option<String> {
    let out = Command::new("squeue")
        .args(["-h", "-j", slurm, "-o", "%T"])
        .output()
        .ok()?;
    let s = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    (out.status.success() && !s.is_empty()).then_some(s)
}
