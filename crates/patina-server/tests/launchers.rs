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
//! They run against the child-process launcher always, and against Slurm
//! when `PATINA_TEST_SLURM` is set (a one-node test cluster from
//! `scripts/slurm-test-cluster.sh`). A new launcher adds a case here.
//!
//! Also here: `worker exec --job ID`, the way a cloud batch job with no
//! shared folder runs a claimed job, and compute targets
//! (`[[jobs.compute]]`) at the API. One test, in its own binary, because
//! the storage locations in use are process-wide.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use patina_core::project::{NewSlide, ProjectStore};
use patina_core::{GroupRole, JobStatus, PermissionLevel};
use patina_remote::{ConnectOptions, ServerStore};
use patina_server::launcher::LaunchOptions;
use patina_server::slurm::SlurmOptions;
use patina_server::worker::{Launch, WorkerOptions};
use patina_server::{Config, Server, auth};
use serde_json::json;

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
        let toml = format!(
            "[[storage]]\nname = \"cluster\"\nkind = \"posix\"\nroot = {:?}\njobs = \"worker\"\ndata_class = \"deidentified\"\n",
            share.path().display().to_string()
        );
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
            device: "cpu".into(),
            target: None,
            launch,
        }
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
    })));
    w.target = Some("cloud".into());
    run(&w);
    assert_eq!(wait(&site.alice, &job).state, "done");
}

fn auth_of(site: &Site) -> String {
    format!("Bearer {}", site.admin.token())
}
