//! The launcher conformance tests: what every backend a worker hands jobs
//! to must do (see `src/launcher.rs` and `docs/compute.md`).
//!
//! 1. A claimed job runs on the backend, reads the slide from the
//!    backend's view of the storage, and its cells reach the server.
//! 2. The API token never lands in a file the launcher writes.
//! 3. A job the backend ends without results fails the Patina job, with
//!    the end of its log.
//! 4. For backends with a queue: a job cancelled while queued is cancelled
//!    on the backend too.
//!
//! 5. A run over several slides: each step does them all in one job, and
//!    says which it could not do.
//! 6. A batch of slides that is interrupted goes on where it stopped.
//! 7. Data tagged more strictly than a compute target allows is not handed to
//!    it, and the movement log says so.
//! 8. A worker far from the slides copies them nearer, where it may.
//! 9. One backend job goes on with the next Patina jobs, where it may stay.
//! 10. `patina-server compute check` reports what a cluster can do.
//! 11. A login node without a GPU can hand out jobs that use one.
//!
//! They run against the child-process launcher always, and against Slurm
//! when `PATINA_TEST_SLURM` is set (the test cluster from
//! `scripts/slurm-test-cluster.sh`). A new launcher adds a case here.
//!
//! Also here: `worker exec --job ID`, the way a cloud batch job with no
//! shared folder runs a claimed job, and compute targets
//! (`[[jobs.compute]]`) at the API. One test, in its own binary, because
//! the storage locations in use are process-wide.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use patina_core::project::{NewSlide, ProjectStore};
use patina_core::{GroupRole, JobStatus, PermissionLevel};
use patina_remote::{ConnectOptions, ServerStore};
use patina_server::launcher::LaunchOptions;
use patina_server::slurm::SlurmOptions;
use patina_server::worker::{Launch, WorkerOptions};
use patina_server::{Config, Server, auth};
use serde_json::{Value, json};

const PASSWORD: &str = "a good password";

/// A light slide with dark round nuclei every 32 pixels.
fn svs(path: &Path) {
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

/// An encoder with the shape of DINOv2, one layer deep, that knows nothing.
fn small_encoder(folder: &Path) {
    const DIM: usize = 64;
    let mut shapes: Vec<(String, Vec<usize>)> = vec![
        ("embeddings.cls_token".into(), vec![1, 1, DIM]),
        ("embeddings.position_embeddings".into(), vec![1, 257, DIM]),
        (
            "embeddings.patch_embeddings.projection.weight".into(),
            vec![DIM, 3, 14, 14],
        ),
        (
            "embeddings.patch_embeddings.projection.bias".into(),
            vec![DIM],
        ),
        ("layernorm.weight".into(), vec![DIM]),
        ("layernorm.bias".into(), vec![DIM]),
    ];
    let mut layer = |name: &str, out: usize, of: Option<usize>| {
        let p = format!("encoder.layer.0.{name}");
        let mut weight = vec![out];
        weight.extend(of);
        shapes.push((format!("{p}.weight"), weight));
        shapes.push((format!("{p}.bias"), vec![out]));
    };
    for name in ["norm1", "norm2"] {
        layer(name, DIM, None);
    }
    for name in ["query", "key", "value"] {
        layer(&format!("attention.attention.{name}"), DIM, Some(DIM));
    }
    layer("attention.output.dense", DIM, Some(DIM));
    layer("mlp.fc1", 2 * DIM, Some(DIM));
    layer("mlp.fc2", DIM, Some(2 * DIM));
    for scale in ["layer_scale1", "layer_scale2"] {
        shapes.push((format!("encoder.layer.0.{scale}.lambda1"), vec![DIM]));
    }
    let (mut head, mut data) = (serde_json::Map::new(), Vec::new());
    for (name, shape) in shapes {
        let from = data.len();
        for i in 0..shape.iter().product::<usize>() {
            data.extend(((i * 7919 % 101) as f32 / 505.0 - 0.1).to_le_bytes());
        }
        let about = json!({ "dtype": "F32", "shape": shape, "data_offsets": [from, data.len()] });
        head.insert(name, about);
    }
    let mut head = Value::Object(head).to_string();
    head.push_str(&" ".repeat(head.len().next_multiple_of(8) - head.len()));
    let mut file = (head.len() as u64).to_le_bytes().to_vec();
    file.extend(head.as_bytes());
    file.extend(data);
    std::fs::create_dir_all(folder).unwrap();
    std::fs::write(folder.join("tiny.safetensors"), file).unwrap();
    let card = json!({
        "name": "tiny", "title": "Tiny", "kind": "dinov2", "file": "tiny.safetensors",
        "format": "safetensors", "input": "rgb", "channels_in": 3, "pixel_size_um": 0.5,
        "tile_size": 224, "tile_overlap": 0, "licence": "none", "training_data": "none",
        "training_data_licence": "none", "source": "made here", "citation": "",
    });
    std::fs::write(folder.join("tiny.json"), card.to_string()).unwrap();
}

struct Site {
    url: String,
    admin: ServerStore,
    alice: ServerStore,
    project: String,
    slide: String,
    storage: PathBuf,
    _dirs: Vec<tempfile::TempDir>,
    _rt: tokio::runtime::Runtime,
}

impl Site {
    fn start(compute: &str) -> Self {
        let share = tempfile::tempdir().unwrap();
        svs(&share.path().join("a.svs"));
        svs(&share.path().join("b.svs"));
        let toml = format!(
            "[[storage]]\nname = \"cluster\"\nkind = \"posix\"\nroot = {:?}\njobs = \"worker\"\ndata_class = \"deidentified\"\nresults_in = {:?}\n",
            share.path().display().to_string(),
            share.path().join("results").display().to_string()
        );
        small_encoder(&share.path().join("models"));
        let storage = share.path().join("storage.toml");
        std::fs::write(&storage, &toml).unwrap();
        let file: patina_server::oidc::ServerFile =
            toml::from_str(&format!("{toml}\n{compute}")).unwrap();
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
                jobs: file.jobs.clone(),
                ..Config::default()
            })
            .unwrap(),
        );
        let hash = auth::hash_password(PASSWORD).unwrap();
        patina_server::wait(server.db.create_user("admin", "Admin", Some(&hash), true)).unwrap();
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
        let slide = pollster::block_on(alice.add_slide(
            &p.info.id,
            NewSlide {
                name: "a".into(),
                uri: "loc://cluster/a.svs".into(),
                ..Default::default()
            },
        ))
        .unwrap();
        Site {
            url,
            admin,
            alice,
            project: p.info.id,
            slide,
            storage,
            _dirs: vec![share, data],
            _rt: rt,
        }
    }

    fn start_job(&self, rect: Option<[u32; 4]>) -> JobStatus {
        let body = match rect {
            Some(r) => json!({ "detector": "nuclei-threshold", "rect": r }),
            None => json!({ "detector": "nuclei-threshold", "whole_slide": true }),
        };
        let job = self
            .alice
            .start_analysis(&self.project, &self.slide, body)
            .unwrap();
        assert_eq!(job.state, "queued");
        job
    }

    fn worker(&self, launch: Option<Launch>) -> WorkerOptions {
        WorkerOptions {
            server: self.url.clone(),
            token: self.admin.token().into(),
            name: "login-1".into(),
            once: true,
            poll: Duration::from_millis(200),
            ca_cert: None,
            locations: Vec::new(),
            models: Vec::new(),
            device: "cpu".into(),
            target: None,
            launch,
        }
    }
}

impl Site {
    /// A call as `who`, and its answer.
    fn call(&self, who: &ServerStore, path: &str, body: Option<serde_json::Value>) -> Value {
        let (url, auth) = (
            format!("{}/api/v1/{path}", self.url),
            format!("Bearer {}", who.token()),
        );
        let agent = ureq::Agent::new_with_defaults();
        let answer = match body {
            Some(b) => agent
                .post(url)
                .header("authorization", auth)
                .header("content-type", "application/json")
                .send(b.to_string()),
            None => agent.get(url).header("authorization", auth).call(),
        };
        let text = answer.unwrap().body_mut().read_to_string().unwrap();
        serde_json::from_str(&text).unwrap()
    }

    fn start_run(&self, body: Value) -> Value {
        self.call(
            &self.alice,
            &format!("projects/{}/runs", self.project),
            Some(body),
        )
    }

    fn run_status(&self, run: &Value) -> Value {
        let id = run["run"].as_str().unwrap();
        self.call(
            &self.alice,
            &format!("projects/{}/runs/{id}", self.project),
            None,
        )
    }

    /// Two more slides, one of whose files is not there.
    fn more_slides(&self) {
        let folder = self.storage.parent().unwrap();
        std::fs::copy(folder.join("b.svs"), folder.join("gone.svs")).unwrap();
        for f in ["b.svs", "gone.svs"] {
            let slide = NewSlide {
                name: f.into(),
                uri: format!("loc://cluster/{f}"),
                ..Default::default()
            };
            pollster::block_on(self.alice.add_slide(&self.project, slide)).unwrap();
        }
        std::fs::remove_file(folder.join("gone.svs")).unwrap();
    }
}

/// 5. A run of each step over several slides: on the backend, with every
///    slide's result kept, and a slide that cannot be read reported as such.
fn many_slides(site: &Site, backend: &str, launch: &dyn Fn() -> Launch) {
    let steps = [
        json!({ "step": "detect", "detector": "nuclei-threshold", "again": true }),
        json!({ "step": "measure", "params": { "stats": ["mean"] } }),
        json!({ "step": "slide_qc", "again": true }),
        json!({ "step": "phi_check", "again": true }),
        json!({ "step": "embed", "detector": "tiny", "again": true }),
    ];
    for body in steps {
        let step = body["step"].as_str().unwrap().to_owned();
        let started = site.start_run(body);
        assert_eq!(started["slides"], 3, "{backend} {step}: {started}");
        let mut w = site.worker(Some(launch()));
        w.models = vec![site.storage.with_file_name("models")];
        run(&w);
        let r = site.run_status(&started);
        eprintln!("{backend} {step}: {} s", r["jobs"][0]["seconds"]);
        assert_eq!(r["state"], "done", "{backend} {step}: {r}");
        assert_eq!(r["done"], 3, "{backend} {step}: {r}");
        assert_eq!(r["jobs"][0]["worker"], "admin/login-1", "{r}");
        let errors = r["errors"].as_array().unwrap();
        // The PHI check reports a file it cannot open as a finding.
        let expected = usize::from(step != "phi_check");
        assert_eq!(errors.len(), expected, "{backend} {step}: {r}");
    }
    let slides = pollster::block_on(
        site.alice
            .query_slides(&site.project, &patina_core::project::SlideQuery::default()),
    )
    .unwrap();
    let whole: Vec<_> = slides.iter().filter(|s| s.name != "gone.svs").collect();
    assert_eq!(whole.len(), 2);
    for s in whole {
        let cells = pollster::block_on(site.alice.load_detections(&site.project, &s.id))
            .unwrap()
            .expect("cells stored");
        let cells = patina_core::Detections::decode(&cells).unwrap();
        assert!(cells.len() > 900, "{}", cells.len());
        assert_eq!(cells.runs.last().unwrap()["worker"], "login-1");
        let measured = |c: &String| c.contains("Cell: ") || c.contains("Nucleus: ");
        assert!(
            cells.columns().iter().any(measured),
            "{:?}",
            cells.columns()
        );
        // The numbers are in a file that says what it holds; the server has
        // where it is.
        let kv = |kv: &&patina_core::project::KeyValue| kv.key == "Embedding record: tiny";
        let record: Value =
            serde_json::from_str(&s.metadata.iter().find(kv).unwrap().value).unwrap();
        let path = Path::new(record["path"].as_str().unwrap());
        assert!(path.starts_with(site.storage.with_file_name("results")));
        assert!(path.ends_with(format!("{}.h5", s.id)), "{}", path.display());
        let bytes = std::fs::read(path).unwrap();
        assert_eq!(record["bytes"], bytes.len());
        assert_eq!(&bytes[..4], b"\x89HDF");
        assert_eq!(
            (&record["dim"], &record["data"]["class"]),
            (&json!(64), &json!("deidentified"))
        );
        assert!(
            (1..=16).contains(&record["tiles"].as_u64().unwrap()),
            "{record}"
        );
        for source in ["qc", "phi", "embedding"] {
            assert!(s.metadata.iter().any(|kv| kv.source == source), "{source}");
        }
    }
}

/// 9. One backend job does several Patina jobs when it may stay.
fn one_job_does_many(site: &Site, backend: &str, make: &dyn Fn(LaunchOptions) -> Launch) {
    let steps = ["slide_qc", "phi_check", "measure"];
    let start = |step| site.start_run(json!({ "step": step, "again": true }));
    let started: Vec<Value> = steps.map(start).into();
    let spool = tempfile::tempdir().unwrap();
    run(&site.worker(Some(make(LaunchOptions {
        wrap_with: vec![],
        spool: spool.path().to_path_buf(),
        max_jobs: 1,
        exe: env!("CARGO_BIN_EXE_patina-server").into(),
        storage: site.storage.clone(),
        models: None,
        stay: Some(Duration::from_secs(300)),
    }))));
    for (r, step) in started.iter().zip(steps) {
        let r = site.run_status(r);
        assert_eq!(r["state"], "done", "{backend} {step}: {r}");
        assert_eq!(r["jobs"][0]["worker"], "admin/login-1", "{r}");
    }
    let files = std::fs::read_dir(spool.path()).unwrap();
    let logs = files.filter(|f| f.as_ref().unwrap().path().extension() == Some("log".as_ref()));
    assert_eq!(logs.count(), 1, "{backend}: one job did it all");
}

/// 10. `compute check` finds what works here and what does not, and its
///     report gives away no names.
fn the_check_tells(site: &Site) {
    let dir = tempfile::tempdir().unwrap();
    let storage = dir.path().join("storage.toml");
    let missing = "[[storage]]\nname = \"attic\"\nkind = \"posix\"\nroot = \"/not/there\"\n";
    let there = std::fs::read_to_string(&site.storage).unwrap();
    std::fs::write(&storage, format!("{there}\n{missing}")).unwrap();
    // Slurm waits two minutes before it runs a job a second time.
    let done = Arc::new(AtomicBool::new(false));
    let stop = done.clone();
    let hurry = std::thread::spawn(move || {
        let queued = ["-h", "-n", "patina-check-stop", "-t", "PD", "-o", "%i"];
        while !stop.load(Ordering::Relaxed) {
            let ids = std::process::Command::new("squeue").args(queued).output();
            for id in String::from_utf8_lossy(&ids.unwrap().stdout).lines() {
                let _ = std::process::Command::new("scontrol")
                    .args(["update", &format!("jobid={id}"), "StartTime=now"])
                    .status();
            }
            std::thread::sleep(Duration::from_secs(1));
        }
    });
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_patina-server"))
        .args(["compute", "check", "--slurm", "--wait", "4", "--server"])
        .arg(&site.url)
        .arg("--spool")
        .arg(dir.path().join("spool"))
        .arg("--storage")
        .arg(&storage)
        .arg("--out")
        .arg(dir.path().join("report.md"))
        .output()
        .unwrap();
    done.store(true, Ordering::Relaxed);
    hurry.join().unwrap();
    let said = String::from_utf8_lossy(&out.stderr);
    let report = std::fs::read_to_string(dir.path().join("report.md")).expect(&said);
    let line = |what: &str| {
        let line = report.lines().find(|l| l.contains(what));
        line.unwrap_or_else(|| panic!("{what}: {report}"))
    };
    for works in [
        "Submit a job",
        "Cancel a job",
        "Run a job on a machine",
        "The machine calculates",
        "reaches the Patina server",
        "storage place 1 (posix)",
        "go on later",
        "Two machines talk",
    ] {
        assert!(line(works).starts_with("| yes |"), "{report}\n{said}");
    }
    assert!(
        line("storage place 2").starts_with("| **no** |"),
        "{report}"
    );
    assert!(!out.status.success(), "one thing did not work");
    assert!(said.contains("attic"), "the screen says which: {said}");
    let folder = dir.path().display().to_string();
    for private in [
        "attic",
        "cluster:",
        "/not/there",
        "127.0.0.1",
        "node1",
        &folder,
    ] {
        assert!(!report.contains(private), "{private}: {report}");
    }
}

/// 11. A login node has no GPU: the device is the batch jobs' (issue 549).
fn the_login_node_needs_no_gpu(site: &Site) {
    let start = |device: &str| {
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_patina-server"))
            .args(["worker", "--slurm", "--once", "--device", device])
            .args(["--server", "http://127.0.0.1:9", "--storage"])
            .arg(&site.storage)
            .env("PATINA_TOKEN", "none")
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stderr).into_owned()
    };
    // As far as asking the server for a job, which is not there.
    let said = start("cuda");
    assert!(said.contains("/worker/claim"), "{said}");
    let said = start("tpu");
    assert!(said.contains("use cpu, cuda"), "{said}");
}

/// 6. A worker that stops half-way loses one slide's work: the next one is
///    told which slides are finished. And a run leaves out what is done.
fn a_batch_goes_on(site: &Site) {
    let started = site.start_run(json!({ "step": "slide_qc", "again": true }));
    let id = started["jobs"][0]["id"].as_str().unwrap().to_owned();
    let claim = |name: &str| {
        let body = json!({ "name": name, "locations": ["cluster"] });
        site.call(&site.admin, "worker/claim", Some(body))["job"].clone()
    };
    let job = claim("w1");
    assert_eq!(job["id"], id.as_str());
    assert_eq!(job["finished"], json!([]));
    let slides = job["task"]["slides"].as_array().unwrap();
    let first = slides[0]["slide"].as_str().unwrap();
    let send = |slide: &str, name: &str, body: &str| {
        ureq::Agent::new_with_defaults()
            .post(format!(
                "{}/api/v1/worker/jobs/{id}/slides/{slide}?name={name}",
                site.url
            ))
            .header("authorization", auth_of(site))
            .config()
            .http_status_as_error(false)
            .build()
            .send(body)
            .unwrap()
            .status()
            .as_u16()
    };
    let failed = "{\"kind\":\"failed\",\"error\":\"no light\"}\n";
    assert_eq!(send(first, "w2", failed), 409, "not its job");
    assert_eq!(send("another", "w1", failed), 400, "not in the job");
    let cells = "{\"kind\":\"detect\"}\n";
    assert_eq!(send(first, "w1", cells), 400, "another step's result");
    assert_eq!(send(first, "w1", failed), 200);
    assert_eq!(send(first, "w1", failed), 200, "sent twice");
    let half = site.run_status(&started);
    assert_eq!(
        (&half["state"], &half["done"]),
        (&json!("running"), &json!(1))
    );

    // Its batch job ends; the launcher that took over runs the rest.
    let held = site.call(&site.admin, &format!("worker/jobs/{id}?name=w1"), None);
    assert_eq!(held["job"]["finished"], json!([first]));
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_patina-server"))
        .args(["worker", "exec", "--job", &id])
        .env("PATINA_SERVER", &site.url)
        .env("PATINA_TOKEN", site.admin.token())
        .env("PATINA_WORKER_NAME", "w1")
        .env("PATINA_STORAGE", &site.storage)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("results of 2 slides"), "{text}");
    let r = site.run_status(&started);
    assert_eq!(
        (&r["state"], &r["done"]),
        (&json!("done"), &json!(3)),
        "{r}"
    );
    let first_error = r["errors"][0]["error"].as_str().unwrap();
    assert_eq!(
        first_error, "no light",
        "the first slide was not done again"
    );

    // Two slides have a result made with these settings; other settings are
    // other work.
    let same = site.start_run(json!({ "step": "slide_qc" }));
    assert_eq!(same["slides"], 1, "only the one with no file: {same}");
    assert_eq!(same["unchanged"].as_array().unwrap().len(), 2);
    let other = site.start_run(json!({ "step": "slide_qc", "params": { "min_part_mm2": 0.5 } }));
    assert_eq!(other["slides"], 3);
    for r in [same, other] {
        let path = format!(
            "projects/{}/runs/{}/cancel",
            site.project,
            r["run"].as_str().unwrap()
        );
        let c = site.call(&site.alice, &path, Some(json!({})));
        assert_eq!(c["state"], "cancelled");
    }
}

fn run(w: &WorkerOptions) {
    let detectors = patina_analysis::detectors_in(&[]);
    patina_server::worker::run(w, &detectors, &AtomicBool::new(false)).unwrap();
}

fn files(dir: &Path, ext: &str) -> String {
    std::fs::read_dir(dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.path().extension().is_some_and(|x| x == ext))
        .map(|e| std::fs::read_to_string(e.path()).unwrap_or_default())
        .collect()
}

/// Cases 1 to 3 for one launcher; `make` builds it from the spool
/// options.
fn conformance(site: &Site, backend: &str, make: &dyn Fn(LaunchOptions) -> Launch) {
    let spool = tempfile::tempdir().unwrap();
    let launch = |wrap_with: Vec<String>| LaunchOptions {
        wrap_with,
        spool: spool.path().to_path_buf(),
        max_jobs: 2,
        exe: env!("CARGO_BIN_EXE_patina-server").into(),
        storage: site.storage.clone(),
        models: None,
        stay: None,
    };

    // 1. The job runs there and its cells come back.
    let job = site.start_job(None);
    run(&site.worker(Some(make(launch(vec!["env".into()])))));
    let done = wait(&site.alice, &job);
    assert_eq!(
        done.state,
        "done",
        "{backend}: {done:?}\n{}",
        files(spool.path(), "log")
    );
    assert_eq!(done.worker.as_deref(), Some("admin/login-1"));
    assert!(done.result["objects"].as_u64().unwrap() > 100, "{done:?}");

    // 2. The token never lands in the spool folder.
    for e in std::fs::read_dir(spool.path()).unwrap() {
        let text = std::fs::read_to_string(e.unwrap().path()).unwrap_or_default();
        assert!(
            !text.contains(site.admin.token()),
            "{backend}: token in a file"
        );
    }

    // 3. A job that ends without results fails, with its log's last words.
    let job = site.start_job(Some([0, 0, 256, 256]));
    let broken = vec![
        "sh".into(),
        "-c".into(),
        "echo the-node-said-no >&2; exit 3".into(),
        "sh".into(),
    ];
    run(&site.worker(Some(make(launch(broken)))));
    let failed = wait(&site.alice, &job);
    assert_eq!(failed.state, "failed", "{backend}: {failed:?}");
    let error = failed.error.unwrap_or_default();
    assert!(
        error.contains(&format!("{backend} job")) && error.contains("the-node-said-no"),
        "{backend}: {error}"
    );
}

#[test]
fn launchers_conform() {
    let site = Site::start("");

    // Child processes: always.
    conformance(&site, "process", &|l| Launch::Processes(l));

    site.more_slides();
    let spool = tempfile::tempdir().unwrap();
    let launch = || LaunchOptions {
        wrap_with: vec![],
        spool: spool.path().to_path_buf(),
        max_jobs: 2,
        exe: env!("CARGO_BIN_EXE_patina-server").into(),
        storage: site.storage.clone(),
        models: Some(site.storage.with_file_name("models")),
        stay: None,
    };
    many_slides(&site, "process", &|| Launch::Processes(launch()));
    one_job_does_many(&site, "process", &Launch::Processes);
    a_batch_goes_on(&site);
    the_login_node_needs_no_gpu(&site);

    // `worker exec --job ID`: a claimed job run with only the environment,
    // as a cloud batch job runs it.
    let job = site.start_job(Some([0, 0, 512, 512]));
    let client = ureq::Agent::new_with_defaults();
    let auth = format!("Bearer {}", site.admin.token());
    let claimed: serde_json::Value = client
        .post(format!("{}/api/v1/worker/claim", site.url))
        .header("authorization", &auth)
        .header("content-type", "application/json")
        .send(json!({ "name": "cloud-1", "locations": ["cluster"] }).to_string())
        .unwrap()
        .body_mut()
        .read_to_string()
        .map(|t| serde_json::from_str(&t).unwrap())
        .unwrap();
    assert_eq!(claimed["job"]["id"], job.id.as_str());
    // Another worker cannot read it.
    let other = client
        .get(format!(
            "{}/api/v1/worker/jobs/{}?name=someone-else",
            site.url, job.id
        ))
        .header("authorization", &auth)
        .config()
        .http_status_as_error(false)
        .build()
        .call()
        .unwrap();
    assert_eq!(other.status(), 409);
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_patina-server"))
        .args(["worker", "exec", "--job", &job.id])
        .env("PATINA_SERVER", &site.url)
        .env("PATINA_TOKEN", site.admin.token())
        .env("PATINA_WORKER_NAME", "cloud-1")
        .env(
            "PATINA_STORAGE_TOML",
            std::fs::read_to_string(&site.storage).unwrap(),
        )
        .env_remove("PATINA_STORAGE")
        .output()
        .unwrap();
    let done = wait(&site.alice, &job);
    assert_eq!(
        done.state,
        "done",
        "{done:?}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(done.worker.as_deref(), Some("admin/cloud-1"));

    // Slurm: with a test cluster.
    if std::env::var_os("PATINA_TEST_SLURM").is_none() {
        eprintln!("Slurm skipped: set PATINA_TEST_SLURM to run against the local Slurm");
    } else {
        conformance(&site, "Slurm", &|l| {
            Launch::Slurm(SlurmOptions {
                sbatch_args: vec!["--time=5".into()],
                launch: l,
            })
        });
        many_slides(&site, "Slurm", &|| {
            Launch::Slurm(SlurmOptions {
                sbatch_args: vec!["--time=5".into()],
                launch: launch(),
            })
        });
        one_job_does_many(&site, "Slurm", &|l| {
            Launch::Slurm(SlurmOptions {
                sbatch_args: vec!["--time=5".into()],
                launch: l,
            })
        });
        the_check_tells(&site);
        // 4. A job held in Slurm's queue is cancelled there when the Patina
        // job is cancelled.
        let spool = tempfile::tempdir().unwrap();
        let held = site.start_job(Some([0, 0, 256, 256]));
        let w = site.worker(Some(Launch::Slurm(SlurmOptions {
            sbatch_args: vec!["--time=5".into(), "--hold".into()],
            launch: LaunchOptions {
                wrap_with: vec!["env".into()],
                spool: spool.path().to_path_buf(),
                max_jobs: 2,
                exe: env!("CARGO_BIN_EXE_patina-server").into(),
                storage: site.storage.clone(),
                models: None,
                stay: None,
            },
        })));
        let t = std::thread::spawn(move || run(&w));
        let mut queued = site.alice.job(&held.id).unwrap();
        for _ in 0..100 {
            if queued.message.contains("Slurm queue") {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
            queued = site.alice.job(&held.id).unwrap();
        }
        assert!(queued.message.contains("Slurm queue"), "{queued:?}");
        let slurm_id = queued.message.rsplit(' ').next().unwrap().to_owned();
        site.alice.cancel_job(&held.id).unwrap();
        t.join().unwrap();
        assert_eq!(wait(&site.alice, &held).state, "cancelled");
        let left = std::process::Command::new("squeue")
            .args(["-h", "-j", &slurm_id, "-o", "%T"])
            .output()
            .unwrap();
        let left = String::from_utf8_lossy(&left.stdout);
        assert!(!left.contains("PENDING"), "still queued: {left}");
    }
    drop(site);

    // Compute targets at the API: a worker must say which it serves, and a
    // job on data no target may touch is refused at the start.
    let site = Site::start(
        "[[jobs.compute]]\nname = \"cloud\"\nreaches = [\"cluster\"]\nallows = [\"identified\"]\n",
    );
    let body = json!({ "detector": "nuclei-threshold", "whole_slide": true });
    let refused = site
        .alice
        .start_analysis(&site.project, &site.slide, body)
        .unwrap_err()
        .to_string();
    assert!(refused.contains("no compute target"), "{refused}");
    let answer = client
        .post(format!("{}/api/v1/worker/claim", site.url))
        .header("authorization", &auth_of(&site))
        .config()
        .http_status_as_error(false)
        .build()
        .header("content-type", "application/json")
        .send(json!({ "name": "w", "locations": ["cluster"] }).to_string())
        .unwrap();
    assert_eq!(answer.status(), 400);
    drop(site);

    let site = Site::start(
        "[[jobs.compute]]\nname = \"cloud\"\nreaches = [\"cluster\"]\nallows = [\"deidentified\"]\n",
    );
    let job = site.start_job(Some([0, 0, 256, 256]));
    let mut w = site.worker(Some(Launch::Processes(LaunchOptions {
        wrap_with: vec![],
        spool: tempfile::tempdir().unwrap().keep(),
        max_jobs: 1,
        exe: env!("CARGO_BIN_EXE_patina-server").into(),
        storage: site.storage.clone(),
        models: None,
        stay: None,
    })));
    w.target = Some("cloud".into());
    run(&w);
    assert_eq!(wait(&site.alice, &job).state, "done");
    tagged_slides_stay(&site, &w);
    drop(site);
    slides_come_nearer();
}

/// A store with the files of `folder` at `/slides/...`, which answers range
/// requests. Returns its address, and counts the bytes it gave.
fn store(folder: PathBuf, rt: &tokio::runtime::Runtime) -> (String, Arc<AtomicU64>) {
    use axum::http::{HeaderMap, StatusCode};
    let given = Arc::new(AtomicU64::new(0));
    let count = given.clone();
    let get = move |axum::extract::Path(f): axum::extract::Path<String>, h: HeaderMap| {
        let (folder, count) = (folder.clone(), count.clone());
        async move {
            let Ok(all) = std::fs::read(folder.join(f)) else {
                return Err(StatusCode::NOT_FOUND);
            };
            let range = h["range"].to_str().unwrap().strip_prefix("bytes=").unwrap();
            let (a, b) = range.split_once('-').unwrap();
            let (a, b): (usize, usize) = (a.parse().unwrap(), b.parse().unwrap());
            let b = b.min(all.len() - 1);
            count.fetch_add((b - a + 1) as u64, Ordering::Relaxed);
            let of = format!("bytes {a}-{b}/{}", all.len());
            let headers = [("content-range", of), ("etag", "\"v1\"".to_owned())];
            Ok((StatusCode::PARTIAL_CONTENT, headers, all[a..=b].to_vec()))
        }
    };
    let app = axum::Router::new().route("/slides/{*f}", axum::routing::get(get));
    let listener = rt
        .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
        .unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    rt.spawn(async move { axum::serve(listener, app).await.unwrap() });
    (url, given)
}

/// 8. A worker that only has the slides on a store copies them nearer once,
///    if the folder takes such data, and the movement log has it.
fn slides_come_nearer() {
    let site = Site::start("");
    let folder = site.storage.parent().unwrap().to_owned();
    let (url, given) = store(folder.clone(), &site._rt);
    let scratch = tempfile::tempdir().unwrap();
    let kept = scratch.path().join("kept");
    let work = |allows: &str| {
        let storage = folder.join("far.toml");
        let toml = format!(
            "[[storage]]\nname = \"cluster\"\nkind = \"s3\"\nendpoint = {url:?}\nbucket = \"slides\"\nkeep_in = {kept:?}\nkeep_allows = [{allows:?}]\n"
        );
        std::fs::write(&storage, toml).unwrap();
        let started = site.start_run(json!({
            "step": "detect", "detector": "nuclei-threshold", "again": true,
        }));
        run(&site.worker(Some(Launch::Processes(LaunchOptions {
            wrap_with: vec![],
            spool: tempfile::tempdir().unwrap().keep(),
            max_jobs: 1,
            exe: env!("CARGO_BIN_EXE_patina-server").into(),
            storage,
            models: None,
            stay: None,
        }))));
        let r = site.run_status(&started);
        assert_eq!(
            (&r["state"], &r["errors"]),
            (&json!("done"), &json!([])),
            "{r}"
        );
    };
    let moves = || {
        let path = format!("movements?project={}", site.project);
        let all = site.call(&site.admin, &path, None)["movements"].clone();
        let list = all.as_array().unwrap().iter();
        list.map(|m| m["detail"].clone()).collect::<Vec<_>>()
    };
    let what = |m: &[Value]| {
        let list = m
            .iter()
            .rev()
            .map(|m| m["what"].as_str().unwrap().to_owned());
        list.collect::<Vec<_>>()
    };

    // The slide is de-identified, and the folder takes public data only: the
    // work is done, without a copy.
    work("public");
    assert!(!kept.exists());
    assert_eq!(what(&moves()), ["hand_out", "refused"]);

    work("deidentified");
    let m = moves();
    assert_eq!(what(&m)[2..], ["hand_out", "copy", "copied"]);
    let size = std::fs::metadata(folder.join("a.svs")).unwrap().len();
    assert_eq!(m[0]["bytes"], size);
    assert_eq!(m[0]["sha256"].as_str().unwrap().len(), 64);
    assert_eq!(m[0]["slides"], json!([site.slide]));

    // The copy is used: the store is only asked whether the slide changed.
    let before = given.load(Ordering::Relaxed);
    work("deidentified");
    assert_eq!(what(&moves())[5..], ["hand_out"]);
    let asked = given.load(Ordering::Relaxed) - before;
    assert!(asked < 10, "{asked} bytes from the store");
}

/// A slide tagged more strictly than the target allows goes nowhere, whether
/// it is tagged before the job starts, while it waits or while it runs.
fn tagged_slides_stay(site: &Site, w: &WorkerOptions) {
    let tags = format!("projects/{}/data-tags", site.project);
    let send = |who: &ServerStore, method: &str, path: &str, body: Value, agent: bool| {
        let mut r = ureq::http::Request::builder()
            .method(method)
            .uri(format!("{}/api/v1/{path}", site.url))
            .header("authorization", format!("Bearer {}", who.token()))
            .header("content-type", "application/json");
        if agent {
            r = r.header("x-patina-agent", "1");
        }
        let http = ureq::Agent::new_with_defaults();
        let r = http.configure_request(r.body(body.to_string()).unwrap());
        let mut answer = http.run(r.http_status_as_error(false).build()).unwrap();
        let text = answer.body_mut().read_to_string().unwrap();
        (answer.status().as_u16(), text)
    };
    let tag = |class: &str, sensitive: bool, reason: &str| json!({ "slides": [site.slide], "class": class, "sensitive": sensitive, "reason": reason });
    let set = |b: Value| {
        let (status, text) = send(&site.admin, "PUT", &tags, b, false);
        assert_eq!(status, 200, "{text}");
        serde_json::from_str::<Value>(&text).unwrap()
    };
    let moves = |slide: &str| {
        let path = format!("movements?project={}&slide={slide}", site.project);
        site.call(&site.admin, &path, None)["movements"].clone()
    };
    let first = &moves(&site.slide)[0];
    assert_eq!(first["detail"]["what"], "hand_out");
    assert_eq!(first["detail"]["from"], "cluster");
    assert_eq!(first["detail"]["to"], "cloud (admin/login-1)");
    assert_eq!(first["detail"]["data"]["class"], "deidentified");

    // While it waits: the worker does not get it.
    let waiting = site.start_job(Some([0, 0, 256, 256]));
    set(tag("identified", false, ""));
    run(w);
    let failed = wait(&site.alice, &waiting);
    assert_eq!(failed.state, "failed");
    let why = failed.error.unwrap();
    assert!(why.contains("cloud may not have identified data"), "{why}");
    let last = &moves(&site.slide)[0];
    assert_eq!(last["detail"]["what"], "refused");
    assert_eq!(last["detail"]["job"], waiting.id.as_str());

    // Before it starts: refused at once, alone and in a run.
    let body = json!({ "detector": "nuclei-threshold", "whole_slide": true });
    let refused = site
        .alice
        .start_analysis(&site.project, &site.slide, body)
        .unwrap_err()
        .to_string();
    assert!(refused.contains("identified data in cluster"), "{refused}");
    let r = site.start_run(json!({ "step": "slide_qc", "again": true }));
    std::thread::sleep(Duration::from_millis(300));
    let r = site.run_status(&r);
    assert_eq!(r["state"], "failed", "{r}");

    // Who may loosen it.
    let loose = tag("deidentified", false, "a checked copy");
    let (status, _) = send(&site.admin, "PUT", &tags, loose.clone(), true);
    assert_eq!(status, 403, "an agent");
    let (status, _) = send(&site.alice, "PUT", &tags, loose.clone(), false);
    assert_eq!(status, 403, "not an administrator");
    let (status, _) = send(
        &site.admin,
        "PUT",
        &tags,
        tag("deidentified", false, " "),
        false,
    );
    assert_eq!(status, 400, "no reason");
    // Not around it either, as plain key-value pairs.
    for (path, body) in [
        (
            "set",
            json!({ "slides": [site.slide], "source": "governance", "pairs": [["Data class", "public"]] }),
        ),
        (
            "remove",
            json!({ "slides": [site.slide], "keys": ["data class"] }),
        ),
    ] {
        let path = format!("projects/{}/metadata/{path}", site.project);
        let (status, text) = send(&site.admin, "POST", &path, body, false);
        assert_eq!(status, 400, "{text}");
    }
    let source = format!("projects/{}/metadata/sources/governance", site.project);
    let (status, _) = send(&site.admin, "PUT", &source, json!({ "rows": [] }), false);
    assert_eq!(status, 400);
    let now = set(loose);
    assert_eq!(now["slides"][0]["tag"]["class"], "deidentified");

    // While it runs: it is stopped.
    let running = site.start_job(Some([0, 0, 256, 256]));
    let claim = json!({ "name": "login-1", "locations": ["cluster"], "target": "cloud" });
    let job = site.call(&site.admin, "worker/claim", Some(claim));
    assert_eq!(job["job"]["id"], running.id.as_str());
    let now = set(tag("deidentified", true, ""));
    assert_eq!(now["stopped"], json!([running.id]));
    let report = json!({ "name": "login-1", "done": 0, "total": 1 });
    let path = format!("worker/jobs/{}/report", running.id);
    let told = site.call(&site.admin, &path, Some(report));
    assert_eq!(told["cancel"], true);
}

fn auth_of(site: &Site) -> String {
    format!("Bearer {}", site.admin.token())
}
