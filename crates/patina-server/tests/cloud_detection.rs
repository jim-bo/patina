//! Cell detection for everyone on a small server in the cloud: each run gets
//! a machine of its own (`patina_server::cloud_run`), within the limits of
//! `[limits.detection]`. Google is a stand-in here, but the machine it starts
//! is the real `patina-server worker exec`, and it finds real cells.

use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use patina_core::JobStatus;
use patina_server::cloud_run::CloudRunConfig;
use patina_server::limits::{DetectionLimits, LimitsConfig};
use patina_server::worker::JobsConfig;
use patina_server::{Config, Server, auth};
use serde_json::{Value, json};

const PASSWORD: &str = "a good password";
const PROXY: &str = "the-site-in-front-adds-this-secret";
const MACHINES: &str = "the-machines-say-who-they-are-with-it";
const JOB: &str = "projects/p/locations/us-east4/jobs/cells";

/// What the stand-in for Google does when asked for a machine.
#[derive(Clone, Copy, PartialEq)]
enum Google {
    Starts,
    /// It says yes, and the machine never comes.
    Forgets,
    Refuses,
}

struct Site {
    url: String,
    google: Arc<Mutex<Google>>,
    machines: Arc<Mutex<Vec<Child>>>,
    slide: String,
    _dir: tempfile::TempDir,
    _rt: tokio::runtime::Runtime,
}

impl Drop for Site {
    fn drop(&mut self) {
        for m in self.machines.lock().unwrap().iter_mut() {
            let _ = m.kill();
            let _ = m.wait();
        }
    }
}

fn site(limits: DetectionLimits) -> Site {
    let dir = tempfile::tempdir().unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let bind = || rt.block_on(tokio::net::TcpListener::bind("127.0.0.1:0"));
    let (to_server, to_google) = (bind().unwrap(), bind().unwrap());
    let url = format!("http://{}", to_server.local_addr().unwrap());
    let api = format!("http://{}", to_google.local_addr().unwrap());

    let google = Arc::new(Mutex::new(Google::Starts));
    let machines: Arc<Mutex<Vec<Child>>> = Arc::default();
    let (does, started, server_url) = (google.clone(), machines.clone(), url.clone());
    let run = move |headers: axum::http::HeaderMap, axum::Json(body): axum::Json<Value>| {
        let (does, started, url) = (does.clone(), started.clone(), server_url.clone());
        async move {
            assert_eq!(headers["authorization"], "Bearer googles-token");
            let env = &body["overrides"]["containerOverrides"][0]["env"][0];
            assert_eq!(env["name"], "PATINA_JOB");
            let does = *does.lock().unwrap();
            if does == Google::Refuses {
                let why = json!({ "error": { "message": "Quota exceeded" } });
                return (axum::http::StatusCode::TOO_MANY_REQUESTS, axum::Json(why));
            }
            if does == Google::Starts {
                let machine = Command::new(env!("CARGO_BIN_EXE_patina-server"))
                    .args(["worker", "exec"])
                    .env("PATINA_JOB", env["value"].as_str().unwrap())
                    .env("PATINA_SERVER", &url)
                    .env("PATINA_WORKER_NAME", "detect")
                    .env("PATINA_TOKEN", MACHINES)
                    .env("PATINA_PROXY_SECRET", PROXY)
                    .stdin(Stdio::null())
                    .spawn();
                started.lock().unwrap().push(machine.unwrap());
            }
            (
                axum::http::StatusCode::OK,
                axum::Json(json!({ "name": "an-operation" })),
            )
        }
    };
    let token = || async { axum::Json(json!({ "access_token": "googles-token" })) };
    // The path ends in `:run`, which the router would take for a parameter.
    let app = axum::Router::new()
        .route("/token", axum::routing::get(token))
        .fallback(axum::routing::post(run));
    rt.spawn(async move { axum::serve(to_google, app).await.unwrap() });

    let secret = |name: &str, value: &str| {
        let file = dir.path().join(name);
        std::fs::write(&file, value).unwrap();
        Some(file)
    };
    let cfg = Config {
        data_dir: dir.path().to_path_buf(),
        trusted_proxy: Some("worker".into()),
        proxy_secret_file: secret("proxy", PROXY),
        limits: LimitsConfig {
            analysis_admins_only: true,
            detection: Some(limits),
            ..Default::default()
        },
        jobs: JobsConfig {
            token_file: secret("machines", MACHINES),
            cloud_run: Some(CloudRunConfig {
                job: JOB.into(),
                token_url: Some(format!("{api}/token")),
                api: Some(api),
            }),
            ..Default::default()
        },
        phi: patina_server::phi::PhiConfig {
            check_on_add: false,
            ..Default::default()
        },
        ..Config::default()
    };
    let server = Arc::new(Server::new(cfg).unwrap());
    let hash = auth::hash_password(PASSWORD).unwrap();
    for (who, admin) in [("admin", true), ("ann", false), ("bob", false)] {
        patina_server::wait(server.db.create_user(who, who, Some(&hash), admin)).unwrap();
    }
    let app = rt.block_on(async { patina_server::app(server.clone()) });
    rt.spawn(async move { axum::serve(to_server, app).await.unwrap() });
    let mut s = Site {
        url,
        google,
        machines,
        slide: String::new(),
        _dir: dir,
        _rt: rt,
    };
    let admin = s.sign_in("admin");
    let lab = json!({ "name": "lab", "level": "read-annotate" });
    let group = s.ok("POST", "/groups", &admin, lab);
    for who in ["ann", "bob"] {
        let member = json!({ "role": "member" });
        s.ok(
            "PUT",
            &format!("/groups/{}/members/{who}", group["id"]),
            &admin,
            member,
        );
    }
    let project = json!({ "name": "P", "group": "lab" });
    let project = s.ok("POST", "/projects", &admin, project);
    let p = project["id"].as_str().or(project["info"]["id"].as_str());
    let at = format!("/projects/{}/slides", p.unwrap());
    let new = json!({ "name": "Demo", "uri": "patina:demo" });
    let slide = s.ok("POST", &at, &admin, new);
    s.slide = format!("{at}/{}", slide["id"].as_str().unwrap());
    s
}

impl Site {
    /// The status and answer of a request that comes through the site.
    fn ask(&self, method: &str, path: &str, token: &str, body: Value) -> (u16, Value) {
        let agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .allow_non_standard_methods(true)
            .build()
            .new_agent();
        let r = ureq::http::Request::builder()
            .method(method)
            .uri(format!("{}/api/v1{path}", self.url))
            .header("x-patina-proxy-secret", PROXY)
            .header("authorization", format!("Bearer {token}"))
            .header("content-type", "application/json")
            .body(body.to_string())
            .unwrap();
        let mut r = agent.run(r).unwrap();
        let text = r.body_mut().read_to_string().unwrap();
        let v = serde_json::from_str(&text).unwrap_or(Value::String(text));
        (r.status().as_u16(), v)
    }

    #[track_caller]
    fn ok(&self, method: &str, path: &str, token: &str, body: Value) -> Value {
        let (status, v) = self.ask(method, path, token, body);
        assert!(
            (200..300).contains(&status),
            "{method} {path}: {status}: {v}"
        );
        v
    }

    fn sign_in(&self, who: &str) -> String {
        let body = json!({ "login": who, "password": PASSWORD, "client": "test" });
        let v = self.ok("POST", "/auth/login", "", body);
        v["token"].as_str().unwrap().to_owned()
    }

    fn detect(&self, who: &str, side: f64) -> (u16, Value) {
        let body = json!({
            "kind": "detect", "detector": "nuclei-threshold", "rect": [2000.0, 2000.0, side, side],
        });
        self.ask("POST", &format!("{}/analysis", self.slide), who, body)
    }

    fn left(&self, who: &str) -> Value {
        self.ok("GET", "/analysis/detectors", who, Value::Null)["detection"].clone()
    }

    fn ended(&self, who: &str, job: &Value) -> JobStatus {
        let path = format!("/jobs/{}", job["id"].as_str().unwrap());
        for _ in 0..600 {
            let v = self.ok("GET", &path, who, Value::Null);
            let s: JobStatus = serde_json::from_value(v).unwrap();
            if s.finished() {
                return s;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        panic!("the job never ended");
    }
}

fn limits() -> DetectionLimits {
    DetectionLimits {
        max_area_mm2: 1.0,
        runs_per_day: 2,
        runs_per_day_everyone: 3,
    }
}

#[test]
fn a_machine_started_for_the_run_finds_the_cells() {
    let s = site(limits());
    let ann = s.sign_in("ann");
    let open = s.left(&ann);
    assert_eq!(
        open,
        json!({ "open": true, "max_area_mm2": 1.0, "runs_per_day": 2, "runs_left": 2 })
    );

    let (status, job) = s.detect(&ann, 1500.0);
    assert_eq!(status, 200, "{job}");
    assert_eq!(job["state"], "running", "nobody else can claim it");
    let end = s.ended(&ann, &job);
    assert_eq!(end.state, "done", "{:?}", end.error);
    let found = end.result["objects"].as_u64().unwrap();
    assert!(found > 0, "no cells");
    let kept = s.ok(
        "GET",
        &format!("{}/detections/summary", s.slide),
        &ann,
        Value::Null,
    );
    assert_eq!(kept["count"].as_u64(), Some(found), "{kept}");
    assert_eq!(s.left(&ann)["runs_left"], 1);

    // Someone else doesn't see the run.
    let bob = s.sign_in("bob");
    let path = format!("/jobs/{}", end.id);
    assert_eq!(s.ask("GET", &path, &bob, Value::Null).0, 404);
}

#[test]
fn a_day_has_only_so_many_runs_and_they_are_small() {
    let s = site(limits());
    *s.google.lock().unwrap() = Google::Forgets;
    let (ann, bob) = (s.sign_in("ann"), s.sign_in("bob"));

    // What is refused doesn't count.
    let (status, why) = s.detect(&ann, 6000.0);
    assert_eq!(status, 400, "{why}");
    assert!(
        why["message"].as_str().unwrap().contains("at most 1 mm²"),
        "{why}"
    );
    let whole = json!({ "detector": "nuclei-threshold", "whole_slide": true });
    let at = format!("{}/analysis", s.slide);
    assert_eq!(s.ask("POST", &at, &ann, whole).0, 400);
    *s.google.lock().unwrap() = Google::Refuses;
    let (status, why) = s.detect(&ann, 500.0);
    assert_eq!(status, 503, "{why}");
    assert!(
        !why.to_string().contains("Quota"),
        "it is not the person's: {why}"
    );
    assert_eq!(s.left(&ann)["runs_left"], 2);

    *s.google.lock().unwrap() = Google::Forgets;
    assert_eq!(s.detect(&ann, 500.0).0, 200);
    assert_eq!(s.detect(&ann, 500.0).0, 200);
    let (status, why) = s.detect(&ann, 500.0);
    assert_eq!(status, 429);
    assert!(
        why["message"].as_str().unwrap().contains("today's 2"),
        "{why}"
    );
    // Everyone's together: one is left, for administrators too.
    assert_eq!(s.left(&bob)["runs_left"], 1);
    assert_eq!(s.detect(&bob, 500.0).0, 200);
    assert_eq!(s.detect(&s.sign_in("admin"), 500.0).0, 429);
}

#[test]
fn only_detection_is_open_and_the_machines_can_do_nothing_else() {
    let s = site(limits());
    *s.google.lock().unwrap() = Google::Forgets;
    let ann = s.sign_in("ann");
    let at = format!("{}/analysis", s.slide);
    let measure = json!({ "kind": "measure" });
    assert_eq!(s.ask("POST", &at, &ann, measure).0, 403);

    // Their token opens the calls about their own jobs.
    let (_, job) = s.detect(&ann, 500.0);
    let at = format!("/worker/jobs/{}", job["id"].as_str().unwrap());
    let get = |token: &str| s.ask("GET", &format!("{at}?name=detect"), token, Value::Null);
    let (status, v) = get(MACHINES);
    assert_eq!(status, 200, "{v}");
    assert_eq!(v["job"]["detector"], "nuclei-threshold");
    assert_eq!(get(&ann).0, 403);
    // An administrator is a worker, but not this one.
    assert_eq!(get(&s.sign_in("admin")).0, 409);
    for (method, path, body) in [
        ("GET", "/projects", Value::Null),
        ("GET", "/me", Value::Null),
        ("POST", "/worker/claim", json!({ "locations": ["x"] })),
    ] {
        assert_eq!(s.ask(method, path, MACHINES, body).0, 401, "{path}");
    }

    // A person's Stop reaches the machine at its first report.
    let id = job["id"].as_str().unwrap();
    s.ok("POST", &format!("/jobs/{id}/cancel"), &ann, json!({}));
    let said = s.ok(
        "POST",
        &format!("{at}/report"),
        MACHINES,
        json!({ "name": "detect" }),
    );
    assert_eq!(said["cancel"], true);
}

#[test]
fn settings_that_leave_the_machines_shut_out_stop_the_server() {
    let dir = tempfile::tempdir().unwrap();
    let start = |job: &str, token_file: Option<std::path::PathBuf>| {
        let cloud_run = CloudRunConfig {
            job: job.into(),
            api: None,
            token_url: None,
        };
        let cfg = Config {
            data_dir: dir.path().to_path_buf(),
            jobs: JobsConfig {
                token_file,
                cloud_run: Some(cloud_run),
                ..Default::default()
            },
            ..Config::default()
        };
        Server::new(cfg).err().expect("it starts").to_string()
    };
    assert!(start(JOB, None).contains("token_file"));
    let short = dir.path().join("short");
    std::fs::write(&short, "guess").unwrap();
    assert!(start(JOB, Some(short.clone())).contains("32 characters"));
    assert!(start("cells", Some(short)).contains("projects/PROJECT"));
}
