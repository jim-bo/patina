//! Worker jobs as Slurm batch jobs, against a real Slurm: a `--slurm`
//! worker claims the job, submits `patina-server worker exec` with
//! `sbatch`, and the batch job reads the slide and sends the cells back.
//!
//! Needs a working `sbatch` whose compute nodes see this computer's
//! temporary folder and reach 127.0.0.1 (a one-node test cluster), so it
//! runs only when `PATINA_TEST_SLURM` is set. In its own test binary
//! because the locations in use are process-wide.

use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use patina_core::project::{NewSlide, ProjectStore};
use patina_core::{GroupRole, JobStatus, PermissionLevel};
use patina_remote::{ConnectOptions, ServerStore};
use patina_server::slurm::SlurmOptions;
use patina_server::worker::WorkerOptions;
use patina_server::{Config, Server, auth};
use serde_json::json;

const PASSWORD: &str = "a good password";

/// A light slide with dark round nuclei every 32 pixels.
fn svs(path: &std::path::Path) {
    use patina_phi::synth::{Page, Tag, aperio_description, write_tiff};
    let page = |w: u32, tile| {
        let mut rgb = vec![235u8; (w * w * 3) as usize];
        let step = (32 * w / 1024).max(4);
        for y in 0..w {
            for x in 0..w {
                let (dx, dy) = (
                    (x % step) as i32 - step as i32 / 2,
                    (y % step) as i32 - step as i32 / 2,
                );
                if dx * dx + dy * dy <= (step as i32 / 4).pow(2) {
                    let i = ((y * w + x) * 3) as usize;
                    rgb[i..i + 3].copy_from_slice(&[60, 40, 120]);
                }
            }
        }
        Page {
            width: w,
            height: w,
            rgb,
            tags: vec![Tag::Ascii(270, aperio_description(&[("MPP", "0.5")]))],
            tile,
        }
    };
    write_tiff(path, &[page(1024, Some(256)), page(128, None)]).unwrap();
}

fn wait(store: &ServerStore, job: &JobStatus) -> JobStatus {
    for _ in 0..600 {
        let s = store.job(&job.id).unwrap();
        if s.finished() {
            return s;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("job {} did not finish", job.id);
}

#[test]
fn slurm_runs_the_job_on_a_compute_node() {
    if std::env::var_os("PATINA_TEST_SLURM").is_none() {
        eprintln!("skipped: set PATINA_TEST_SLURM to run against the local Slurm");
        return;
    }
    let share = tempfile::tempdir().unwrap();
    svs(&share.path().join("a.svs"));
    let toml = format!(
        "[[storage]]\nname = \"cluster\"\nkind = \"posix\"\nroot = {:?}\njobs = \"worker\"\n",
        share.path().display().to_string()
    );
    let storage = share.path().join("storage.toml");
    std::fs::write(&storage, &toml).unwrap();
    let file: patina_server::oidc::ServerFile = toml::from_str(&toml).unwrap();
    patina_slide::locations::set(file.locations().unwrap());

    let data = tempfile::tempdir().unwrap();
    let server = Arc::new(
        Server::new(Config {
            data_dir: data.path().to_path_buf(),
            name: "Test".into(),
            phi: patina_server::phi::PhiConfig {
                check_on_add: false,
                ..Default::default()
            },
            ..Config::default()
        })
        .unwrap(),
    );
    let hash = auth::hash_password(PASSWORD).unwrap();
    server
        .db
        .create_user("admin", "Admin", Some(&hash), true)
        .unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let listener = rt
        .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
        .unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let app = patina_server::app(server.clone());
    rt.spawn(async move { axum::serve(listener, app).await.unwrap() });

    let opts = ConnectOptions::default();
    let admin = ServerStore::login(&url, "admin", PASSWORD, &opts).unwrap();
    admin.create_user("alice", PASSWORD, false).unwrap();
    let g = admin
        .create_group("lab", PermissionLevel::ReadAnnotate)
        .unwrap();
    admin.set_member(g.id, "alice", GroupRole::Member).unwrap();
    let alice = ServerStore::login(&url, "alice", PASSWORD, &opts).unwrap();
    let p = alice.create_project("Cluster", "", Some("lab")).unwrap();
    let s = pollster::block_on(alice.add_slide(
        &p.info.id,
        NewSlide {
            name: "a".into(),
            uri: "loc://cluster/a.svs".into(),
            ..Default::default()
        },
    ))
    .unwrap();
    let p = p.info.id;
    let job = alice
        .start_analysis(
            &p,
            &s,
            json!({ "detector": "nuclei-threshold", "whole_slide": true }),
        )
        .unwrap();
    assert_eq!(job.state, "queued");

    let spool = tempfile::tempdir().unwrap();
    let worker = WorkerOptions {
        server: url.clone(),
        token: admin.token().into(),
        name: "login-1".into(),
        once: true,
        poll: Duration::from_millis(200),
        ca_cert: None,
        locations: Vec::new(),
        device: "cpu".into(),
        slurm: Some(SlurmOptions {
            sbatch_args: vec!["--time=5".into()],
            wrap_with: vec!["env".into()],
            spool: spool.path().to_path_buf(),
            max_jobs: 2,
            exe: env!("CARGO_BIN_EXE_patina-server").into(),
            storage,
            models: None,
        }),
    };
    let detectors = patina_analysis::detectors_in(&[]);
    patina_server::worker::run(&worker, &detectors, &AtomicBool::new(false)).unwrap();
    let done = wait(&alice, &job);
    let log = std::fs::read_dir(spool.path())
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.path().extension().is_some_and(|x| x == "log"))
        .map(|e| std::fs::read_to_string(e.path()).unwrap_or_default())
        .collect::<String>();
    assert_eq!(done.state, "done", "{done:?}\n{log}");
    assert_eq!(done.worker.as_deref(), Some("admin/login-1"));
    assert!(done.result["objects"].as_u64().unwrap() > 100, "{done:?}");
    // The token never lands in the spool folder.
    for e in std::fs::read_dir(spool.path()).unwrap() {
        let text = std::fs::read_to_string(e.unwrap().path()).unwrap_or_default();
        assert!(!text.contains(admin.token()));
    }

    // A job held in Slurm's queue is cancelled there when the Patina job
    // is cancelled.
    let held = alice
        .start_analysis(
            &p,
            &s,
            json!({ "detector": "nuclei-threshold", "rect": [0, 0, 256, 256] }),
        )
        .unwrap();
    let mut w = worker;
    if let Some(sl) = &mut w.slurm {
        sl.sbatch_args.push("--hold".into());
    }
    let t = std::thread::spawn(move || {
        patina_server::worker::run(&w, &detectors, &AtomicBool::new(false)).unwrap();
    });
    let mut queued = alice.job(&held.id).unwrap();
    for _ in 0..100 {
        if queued.message.contains("Slurm queue") {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
        queued = alice.job(&held.id).unwrap();
    }
    assert!(queued.message.contains("Slurm queue"), "{queued:?}");
    let slurm_id = queued.message.rsplit(' ').next().unwrap().to_owned();
    alice.cancel_job(&held.id).unwrap();
    t.join().unwrap();
    assert_eq!(wait(&alice, &held).state, "cancelled");
    let left = std::process::Command::new("squeue")
        .args(["-h", "-j", &slurm_id, "-o", "%T"])
        .output()
        .unwrap();
    let left = String::from_utf8_lossy(&left.stdout);
    assert!(!left.contains("PENDING"), "still queued: {left}");
}
