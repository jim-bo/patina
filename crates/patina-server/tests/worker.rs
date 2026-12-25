//! Jobs near the data: detection on a slide in a storage location set to
//! `jobs = "worker"` waits for a `patina-server worker`, which claims it,
//! reads the slide from its own view of the storage, and sends the
//! results back; the job and its outcome outlive a server restart.
//!
//! In its own test binary because the locations in use are process-wide.

use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use patina_core::project::{NewSlide, ProjectStore};
use patina_core::{
    Detection, Detections, Detector, DetectorOutput, GroupRole, JobStatus, PermissionLevel,
    Progress, Region, TileSource,
};
use patina_remote::{ConnectOptions, ServerStore};
use patina_server::worker::WorkerOptions;
use patina_server::{Config, Server, auth};
use serde_json::{Value, json};

const PASSWORD: &str = "a good password";

/// One square object on a 64-pixel grid inside the region.
struct Grid;

impl Detector for Grid {
    fn id(&self) -> &str {
        "grid"
    }

    fn label(&self) -> &str {
        "Grid cells"
    }

    fn detect(
        &self,
        source: &dyn TileSource,
        region: &Region,
        _params: &Value,
        progress: &Progress,
    ) -> Result<DetectorOutput, String> {
        // It really reads the slide, through the worker's own location.
        assert_eq!(source.info().width(), 512);
        let b = region.bounds;
        let mut rows = Vec::new();
        let mut y = (b[1] / 64.0).ceil() * 64.0 + 32.0;
        while y < b[3] {
            let mut x = (b[0] / 64.0).ceil() * 64.0 + 32.0;
            while x < b[2] {
                let (cx, cy) = (x as f32, y as f32);
                let ring = vec![
                    [cx - 8.0, cy - 8.0],
                    [cx + 8.0, cy - 8.0],
                    [cx + 8.0, cy + 8.0],
                    [cx - 8.0, cy + 8.0],
                ];
                rows.push((
                    Detection {
                        nucleus: ring,
                        ..Detection::default()
                    },
                    vec![256.0],
                ));
                x += 64.0;
            }
            y += 64.0;
        }
        progress.set_total(1);
        progress.step();
        Ok(DetectorOutput {
            columns: vec!["Nucleus: Area px^2".into()],
            rows,
            run: json!({ "detector": "grid" }),
        })
    }
}

fn svs(path: &std::path::Path) {
    use patina_phi::synth::{Page, write_tiff};
    let page = |w: u32, tile| Page {
        width: w,
        height: w,
        rgb: vec![180; (w * w * 3) as usize],
        tags: vec![],
        tile,
    };
    write_tiff(path, &[page(512, Some(256)), page(64, None)]).unwrap();
}

struct Running {
    url: String,
    server: Arc<Server>,
    _rt: tokio::runtime::Runtime,
}

fn serve(data: &std::path::Path) -> Running {
    let server = Arc::new(
        Server::new(Config {
            data_dir: data.to_path_buf(),
            name: "Test".into(),
            phi: patina_server::phi::PhiConfig {
                check_on_add: false,
                ..Default::default()
            },
            jobs: patina_server::worker::JobsConfig {
                workers: vec!["svc-worker".into()],
                ..Default::default()
            },
            ..Config::default()
        })
        .unwrap(),
    );
    let rt = tokio::runtime::Runtime::new().unwrap();
    let listener = rt
        .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
        .unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let app = patina_server::app(server.clone());
    rt.spawn(async move { axum::serve(listener, app).await.unwrap() });
    Running {
        url,
        server,
        _rt: rt,
    }
}

fn wait(store: &ServerStore, job: &JobStatus, state: &str) -> JobStatus {
    for _ in 0..1000 {
        let s = store.job(&job.id).unwrap();
        if s.state == state {
            return s;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("job {} is {:?}, not {state}", job.id, store.job(&job.id));
}

#[test]
fn a_worker_near_the_data_runs_the_job() {
    let share = tempfile::tempdir().unwrap();
    std::fs::create_dir(share.path().join("case 1")).unwrap();
    svs(&share.path().join("case 1/a.svs"));
    let toml = format!(
        "[[storage]]\nname = \"archive\"\nkind = \"posix\"\nroot = {:?}\njobs = \"worker\"\n\
         [[storage]]\nname = \"share\"\nkind = \"posix\"\nroot = {:?}\njobs = \"auto\"\n",
        share.path().display().to_string(),
        share.path().display().to_string()
    );
    let file: patina_server::oidc::ServerFile = toml::from_str(&toml).unwrap();
    // The server and the worker share this process, so they share one
    // set of locations; on a cluster each has its own file.
    patina_slide::locations::set(file.locations().unwrap());

    let data = tempfile::tempdir().unwrap();
    let run = serve(data.path());
    let hash = auth::hash_password(PASSWORD).unwrap();
    patina_server::wait(
        run.server
            .db
            .create_user("admin", "Admin", Some(&hash), true),
    )
    .unwrap();
    let opts = ConnectOptions::default();
    let login = |url: &str, u: &str| ServerStore::login(url, u, PASSWORD, &opts).unwrap();
    let admin = login(&run.url, "admin");
    admin.create_user("alice", PASSWORD, false).unwrap();
    admin.create_user("svc-worker", PASSWORD, false).unwrap();
    admin.create_user("bob", PASSWORD, false).unwrap();
    let g = admin
        .create_group("lab", PermissionLevel::ReadAnnotate)
        .unwrap();
    admin.set_member(g.id, "alice", GroupRole::Member).unwrap();
    let alice = login(&run.url, "alice");
    let p = alice.create_project("Biopsies", "", Some("lab")).unwrap();
    let s = pollster::block_on(alice.add_slide(
        &p.info.id,
        NewSlide {
            name: "a".into(),
            uri: "loc://archive/case 1/a.svs".into(),
            ..Default::default()
        },
    ))
    .unwrap();
    let p = p.info.id;

    // The server has no "grid" detector: the worker does.
    let job = alice
        .start_analysis(
            &p,
            &s,
            json!({ "detector": "grid", "rect": [0, 0, 256, 256] }),
        )
        .unwrap();
    assert_eq!(job.state, "queued");
    assert_eq!(job.location.as_deref(), Some("archive"));
    assert!(job.message.contains("archive"), "{}", job.message);

    // Not anyone may claim jobs.
    let bob = login(&run.url, "bob");
    let worker_opts = |url: &str, token: String, name: &str| WorkerOptions {
        server: url.to_owned(),
        token,
        name: name.into(),
        once: true,
        poll: Duration::from_millis(50),
        ca_cert: None,
        locations: Vec::new(),
        models: Vec::new(),
        device: "cpu".into(),
        target: None,
        launch: None,
    };
    let grid: Vec<Arc<dyn Detector>> = vec![Arc::new(Grid)];
    let stop = AtomicBool::new(false);
    let refused = patina_server::worker::run(
        &worker_opts(&run.url, bob.token().into(), "b"),
        &grid,
        &stop,
    );
    assert!(refused.unwrap_err().contains("403"));
    // A worker for other storage leaves it alone.
    let other = WorkerOptions {
        locations: vec!["elsewhere".into()],
        ..worker_opts(&run.url, admin.token().into(), "x")
    };
    patina_server::worker::run(&other, &grid, &stop).unwrap();
    assert_eq!(alice.job(&job.id).unwrap().state, "queued");

    // The worker account takes it, runs it and sends the cells back.
    let svc = login(&run.url, "svc-worker");
    patina_server::worker::run(
        &worker_opts(&run.url, svc.token().into(), "gpu-1"),
        &grid,
        &stop,
    )
    .unwrap();
    let done = wait(&alice, &job, "done");
    assert_eq!(done.result["objects"], 16, "{done:?}");
    assert_eq!(done.worker.as_deref(), Some("svc-worker/gpu-1"));
    let bytes = pollster::block_on(alice.load_detections(&p, &s))
        .unwrap()
        .expect("detections stored");
    let d = Detections::decode(&bytes).unwrap();
    assert_eq!(d.len(), 16);
    assert_eq!(d.runs[0]["worker"], "gpu-1");
    assert_eq!(d.runs[0]["device"], "cpu", "the run says where it ran");

    // A second job waits, and is still there after a restart.
    let queued = alice
        .start_analysis(&p, &s, json!({ "detector": "grid", "whole_slide": true }))
        .unwrap();
    drop(run);
    let run = serve(data.path());
    let alice = login(&run.url, "alice");
    let before = alice.job(&done.id).unwrap();
    assert_eq!(
        (before.state.as_str(), &before.result),
        ("done", &done.result)
    );
    assert_eq!(alice.job(&queued.id).unwrap().state, "queued");

    // A location set to auto: with no worker heard from since the
    // restart, detection runs on the server (which has the detector too).
    run.server.add_detector(Arc::new(Grid));
    let s2 = pollster::block_on(alice.add_slide(
        &p,
        NewSlide {
            name: "a again".into(),
            uri: "loc://share/case 1/a.svs".into(),
            ..Default::default()
        },
    ))
    .unwrap();
    let here = alice
        .start_analysis(
            &p,
            &s2,
            json!({ "detector": "grid", "rect": [0, 0, 128, 128] }),
        )
        .unwrap();
    let here = wait(&alice, &here, "done");
    assert_eq!(here.worker, None);
    assert!(
        here.placement.as_deref().unwrap().contains("no worker"),
        "{here:?}"
    );
    let svc = login(&run.url, "svc-worker");
    patina_server::worker::run(
        &worker_opts(&run.url, svc.token().into(), "gpu-1"),
        &grid,
        &stop,
    )
    .unwrap();
    let again = wait(&alice, &queued, "done");
    assert_eq!(again.result["objects"], 64);
    assert_eq!(
        again.result["total"], 64,
        "the whole slide replaced the first region"
    );

    // Now a worker that reaches it has asked, so the next job goes to it.
    let admin = login(&run.url, "admin");
    let workers: serde_json::Value = serde_json::from_str(
        &ureq::get(format!("{}/api/v1/workers", run.url))
            .header("authorization", format!("Bearer {}", admin.token()))
            .call()
            .unwrap()
            .body_mut()
            .read_to_string()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(workers["workers"][0]["name"], "svc-worker/gpu-1");
    assert_eq!(workers["workers"][0]["live"], true);
    assert_eq!(workers["workers"][0]["device"], "cpu");
    let there = alice
        .start_analysis(
            &p,
            &s2,
            json!({ "detector": "grid", "rect": [0, 0, 128, 128] }),
        )
        .unwrap();
    assert_eq!(there.state, "queued");
    assert!(
        there
            .placement
            .as_deref()
            .unwrap()
            .contains("svc-worker/gpu-1"),
        "{there:?}"
    );
    patina_server::worker::run(
        &worker_opts(&run.url, svc.token().into(), "gpu-1"),
        &grid,
        &stop,
    )
    .unwrap();
    let there = wait(&alice, &there, "done");
    assert_eq!(there.worker.as_deref(), Some("svc-worker/gpu-1"));
}
