//! Cell detection and measuring on the server, end to end: jobs started
//! through `patina-remote` (as the desktop and browser start them) and
//! through remote MCP, results stored with the slide, permissions and the
//! audit log respected.
//!
//! CI never downloads real models, so detection runs a small stand-in
//! detector added with `Server::add_detector`; measuring runs the real
//! compartment code on the multiplex demo slide.

use std::sync::Arc;
use std::time::Duration;

use patina_core::analysis::CANCELLED;
use patina_core::project::{NewSlide, ProjectStore};
use patina_core::{
    Detection, Detections, Detector, DetectorOutput, GroupRole, JobStatus, PermissionLevel,
    Progress, Region, TileSource,
};
use patina_remote::{ConnectOptions, ServerStore};
use patina_server::{Config, Server, auth};
use serde_json::{Value, json};

const PASSWORD: &str = "a good password";

/// Squares on a 64-pixel grid inside the region: a nucleus 16 pixels
/// wide and a cell 32 wide around it, with one measurement.
struct Grid {
    id: &'static str,
    /// Wait for cancel instead of finishing.
    slow: bool,
}

fn square(cx: f32, cy: f32, r: f32) -> Vec<[f32; 2]> {
    vec![
        [cx - r, cy - r],
        [cx + r, cy - r],
        [cx + r, cy + r],
        [cx - r, cy + r],
    ]
}

impl Detector for Grid {
    fn id(&self) -> &str {
        self.id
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
        assert!(source.info().width() > 0);
        if self.slow {
            while !progress.cancelled() {
                std::thread::sleep(Duration::from_millis(5));
            }
            return Err(CANCELLED.into());
        }
        let b = region.bounds;
        let mut rows = Vec::new();
        let mut y = (b[1] / 64.0).ceil() * 64.0 + 32.0;
        while y < b[3] {
            let mut x = (b[0] / 64.0).ceil() * 64.0 + 32.0;
            while x < b[2] {
                if region.contains([x, y]) {
                    let d = Detection {
                        id: 0,
                        nucleus: square(x as f32, y as f32, 8.0),
                        cell: square(x as f32, y as f32, 16.0),
                        class: None,
                        parent: region.parent.clone(),
                    };
                    rows.push((d, vec![256.0]));
                }
                x += 64.0;
            }
            y += 64.0;
        }
        progress.set_total(1);
        progress.step();
        Ok(DetectorOutput {
            columns: vec!["Nucleus: Area px^2".into()],
            rows,
            run: json!({ "detector": self.id }),
        })
    }
}

struct T {
    url: String,
    server: Arc<Server>,
    _dir: tempfile::TempDir,
    _rt: tokio::runtime::Runtime,
}

fn start() -> T {
    let dir = tempfile::tempdir().unwrap();
    let server = Arc::new(
        Server::new(Config {
            data_dir: dir.path().to_path_buf(),
            name: "Test".into(),
            ..Config::default()
        })
        .unwrap(),
    );
    server.add_detector(Arc::new(Grid {
        id: "grid",
        slow: false,
    }));
    server.add_detector(Arc::new(Grid {
        id: "other",
        slow: false,
    }));
    server.add_detector(Arc::new(Grid {
        id: "slow",
        slow: true,
    }));
    let hash = auth::hash_password(PASSWORD).unwrap();
    patina_server::wait(server.db.create_user("admin", "Admin", Some(&hash), true)).unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let listener = rt
        .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
        .unwrap();
    let addr = listener.local_addr().unwrap();
    let app = patina_server::app(server.clone());
    rt.spawn(async move { axum::serve(listener, app).await.unwrap() });
    T {
        url: format!("http://{addr}"),
        server,
        _dir: dir,
        _rt: rt,
    }
}

fn login(t: &T, user: &str) -> ServerStore {
    ServerStore::login(&t.url, user, PASSWORD, &ConnectOptions::default()).unwrap()
}

/// alice and bob in group `lab` at `level`; alice's project holds the
/// slide at `uri`. Returns (alice, bob, project, slide).
fn lab(t: &T, level: PermissionLevel, uri: &str) -> (ServerStore, ServerStore, String, String) {
    let admin = login(t, "admin");
    admin.create_user("alice", PASSWORD, false).unwrap();
    admin.create_user("bob", PASSWORD, false).unwrap();
    let g = admin.create_group("lab", level).unwrap();
    admin.set_member(g.id, "alice", GroupRole::Member).unwrap();
    admin.set_member(g.id, "bob", GroupRole::Member).unwrap();
    let alice = login(t, "alice");
    let bob = login(t, "bob");
    let p = alice.create_project("Biopsies", "", Some("lab")).unwrap();
    let slide = pollster::block_on(alice.add_slide(
        &p.info.id,
        NewSlide {
            name: "demo".into(),
            uri: uri.into(),
            ..Default::default()
        },
    ))
    .unwrap();
    (alice, bob, p.info.id, slide)
}

fn wait(store: &ServerStore, job: &JobStatus) -> JobStatus {
    for _ in 0..3000 {
        let s = store.job(&job.id).unwrap();
        if s.finished() {
            return s;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("job {} did not finish", job.id);
}

/// Whether the audit log comes to hold `actor`'s `action`: a job says it is
/// finished a moment before the server writes that down.
fn audited(store: &ServerStore, p: &str, actor: &str, action: &str) -> bool {
    (0..500).any(|i| {
        if i > 0 {
            std::thread::sleep(Duration::from_millis(10));
        }
        let log = store.audit_log(Some(p), 50).unwrap();
        log.iter().any(|e| e.actor == actor && e.action == action)
    })
}

fn stored(store: &ServerStore, p: &str, s: &str) -> Detections {
    let bytes = pollster::block_on(store.load_detections(&p.to_owned(), &s.to_owned()))
        .unwrap()
        .expect("detections stored");
    Detections::decode(&bytes).unwrap()
}

#[test]
fn detection_runs_in_the_background_and_is_stored_with_the_slide() {
    let t = start();
    let (alice, bob, p, s) = lab(&t, PermissionLevel::ReadAnnotate, "patina:demo");
    let ids: Vec<String> = alice
        .detectors()
        .unwrap()
        .iter()
        .map(|d| d["id"].as_str().unwrap().to_owned())
        .collect();
    assert!(ids.contains(&"grid".to_owned()), "{ids:?}");

    // As the desktop sends it: an explicit region.
    let region = Region::rect(0.0, 0.0, 640.0, 640.0);
    let job = alice
        .start_analysis(
            &p,
            &s,
            json!({ "kind": "detect", "detector": "grid", "region": region }),
        )
        .unwrap();
    assert_eq!(job.kind, "detect");
    assert_eq!(job.user, "alice");
    let done = wait(&alice, &job);
    assert_eq!(done.state, "done", "{done:?}");
    assert_eq!(done.result["objects"], 100);
    let d = stored(&alice, &p, &s);
    assert_eq!(d.len(), 100);
    assert_eq!(d.runs.len(), 1);

    // Again, overlapping: objects inside the new region are replaced, not
    // doubled. As an agent sends it: a rectangle.
    let job = bob
        .start_analysis(
            &p,
            &s,
            json!({ "detector": "grid", "rect": [320, 0, 640, 640] }),
        )
        .unwrap();
    assert_eq!(wait(&bob, &job).state, "done");
    let d = stored(&alice, &p, &s);
    assert_eq!(d.len(), 50 + 100);

    // Jobs are private to their user; the summary is for all who may see.
    assert!(bob.job(&done.id).is_err());
    assert_eq!(bob.jobs(false).unwrap().len(), 1);
    let summary = bob.detections_summary(&p, &s).unwrap();
    assert_eq!(summary["count"], 150);
    assert_eq!(summary["cells"], 150);

    // The audit log records who ran what.
    assert!(audited(&alice, &p, "bob", "analysis_done"));
    let log = alice.audit_log(Some(&p), 50).unwrap();
    let actions: Vec<(&str, &str)> = log
        .iter()
        .map(|e| (e.actor.as_str(), e.action.as_str()))
        .collect();
    assert!(
        actions.contains(&("alice", "analysis_start")),
        "{actions:?}"
    );
}

#[test]
fn another_models_run_keeps_the_cells_from_before() {
    let t = start();
    let (alice, bob, p, s) = lab(&t, PermissionLevel::ReadAnnotate, "patina:demo");
    let kept = || pollster::block_on(alice.list_predictions(&p, &s)).unwrap();
    let detect = |by: &ServerStore, detector: &str, rect: Value| {
        let args = json!({ "detector": detector, "rect": rect });
        let done = wait(by, &by.start_analysis(&p, &s, args).unwrap());
        assert_eq!(done.state, "done", "{done:?}");
        done.result
    };
    let r = detect(&alice, "grid", json!([0, 0, 640, 640]));
    assert!(r["kept"].is_null(), "{r}");
    let first = stored(&alice, &p, &s);
    let r = detect(&bob, "other", json!([0, 0, 320, 320]));
    assert_eq!(r["kept"], json!({ "id": "grid", "name": "grid" }));
    assert_eq!((r["objects"].as_u64(), kept().len()), (Some(25), 1));
    let set = &kept()[0];
    assert_eq!((&*set.kind, set.count), ("cells", 100));
    assert_eq!(set.provenance.created_by, "bob");
    let bytes = pollster::block_on(alice.load_prediction(&p, &s, "grid")).unwrap();
    let layer = patina_core::PredictionLayer::decode(&bytes.unwrap()).unwrap();
    let cells = patina_core::cell_sets::cells_of(layer).unwrap();
    assert_eq!(cells.items(), first.items());

    // Beside it: those of `grid` are kept already, and `other` ran here.
    detect(&bob, "other", json!([320, 320, 320, 320]));
    detect(&bob, "other", json!([0, 0, 640, 640]));
    assert_eq!(kept().len(), 1);
    detect(&alice, "grid", json!([0, 0, 640, 640]));
    assert_eq!(kept().len(), 2, "now those of `other`");
}

#[test]
fn detection_follows_an_annotation_outline() {
    let t = start();
    let (alice, _, p, s) = lab(&t, PermissionLevel::Private, "patina:demo");
    // A triangle: half of the 640 x 640 square.
    let tri = json!({"type": "FeatureCollection", "features": [{
        "type": "Feature", "id": "tumour",
        "geometry": {"type": "Polygon", "coordinates": [[[0, 0], [640, 0], [0, 640], [0, 0]]]},
        "properties": {"objectType": "annotation", "name": "Tumour"}
    }]});
    pollster::block_on(alice.save_annotations(&p, &s, tri, 0)).unwrap();
    let job = alice
        .start_analysis(
            &p,
            &s,
            json!({ "detector": "grid", "annotation": "tumour" }),
        )
        .unwrap();
    assert_eq!(wait(&alice, &job).state, "done");
    let d = stored(&alice, &p, &s);
    assert!(d.len() > 30 && d.len() < 70, "{}", d.len());
    assert!(
        d.items()
            .iter()
            .all(|x| x.parent.as_deref() == Some("tumour"))
    );
    let bad = alice.start_analysis(&p, &s, json!({ "detector": "grid", "annotation": "nope" }));
    assert!(bad.is_err());
}

#[test]
fn analysis_needs_the_right_to_annotate() {
    let t = start();
    let (_, bob, p, s) = lab(&t, PermissionLevel::ReadOnly, "patina:demo");
    let e = bob
        .start_analysis(&p, &s, json!({ "detector": "grid", "whole_slide": true }))
        .unwrap_err();
    assert!(matches!(e, patina_core::PatinaError::Forbidden(_)), "{e}");
    let e = bob
        .start_analysis(&p, &s, json!({ "kind": "measure" }))
        .unwrap_err();
    assert!(matches!(e, patina_core::PatinaError::Forbidden(_)), "{e}");
    // Unknown detectors and empty regions fail before anything runs.
    let admin = login(&t, "admin");
    assert!(
        admin
            .start_analysis(&p, &s, json!({ "detector": "nope", "whole_slide": true }))
            .is_err()
    );
    assert!(
        admin
            .start_analysis(&p, &s, json!({ "detector": "grid", "rect": [0, 0, 0, 10] }))
            .is_err()
    );
    // Only administrators put models on the server.
    let e = bob.download_models(&[]).unwrap_err();
    assert!(matches!(e, patina_core::PatinaError::Forbidden(_)), "{e}");
}

#[test]
fn cancelling_leaves_detections_as_they_were() {
    let t = start();
    let (alice, _, p, s) = lab(&t, PermissionLevel::Private, "patina:demo");
    let job = alice
        .start_analysis(&p, &s, json!({ "detector": "slow", "whole_slide": true }))
        .unwrap();
    // A second job waits in the queue behind it.
    let queued = alice
        .start_analysis(
            &p,
            &s,
            json!({ "detector": "grid", "rect": [0, 0, 64, 64] }),
        )
        .unwrap();
    assert_eq!(alice.job(&queued.id).unwrap().state, "queued");
    alice.cancel_job(&queued.id).unwrap();
    alice.cancel_job(&job.id).unwrap();
    assert_eq!(wait(&alice, &job).state, "cancelled");
    assert_eq!(wait(&alice, &queued).state, "cancelled");
    let none = pollster::block_on(alice.load_detections(&p, &s)).unwrap();
    assert!(none.is_none());
    assert!(audited(&alice, &p, "alice", "analysis_cancelled"));
}

#[test]
fn measuring_multiplex_compartments_on_the_server() {
    let t = start();
    let (alice, _, p, s) = lab(&t, PermissionLevel::Private, "patina:demo-multiplex");
    let job = alice
        .start_analysis(
            &p,
            &s,
            json!({ "detector": "grid", "rect": [0, 0, 512, 512] }),
        )
        .unwrap();
    assert_eq!(wait(&alice, &job).state, "done");
    let job = alice
        .start_analysis(
            &p,
            &s,
            json!({ "kind": "measure", "params": { "compartments": ["nucleus", "cell"], "channels": [0, 1] } }),
        )
        .unwrap();
    assert_eq!(job.kind, "measure");
    let done = wait(&alice, &job);
    assert_eq!(done.state, "done", "{done:?}");
    assert_eq!(done.result["cells"], 64);
    assert_eq!(done.result["columns"], 4);
    let d = stored(&alice, &p, &s);
    let names = alice.detections_summary(&p, &s).unwrap()["measurements"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["name"].as_str().unwrap().to_owned())
        .collect::<Vec<_>>();
    assert!(
        names
            .iter()
            .any(|n| n.starts_with("Nucleus: ") && n.ends_with(" mean")),
        "{names:?}"
    );
    let col = d
        .columns()
        .iter()
        .position(|c| c.starts_with("Cell: ") && c.ends_with(" mean"))
        .unwrap();
    assert!((0..d.len()).all(|i| d.value(i, col).is_finite()));
    // Bad parameters fail at once.
    assert!(
        alice
            .start_analysis(
                &p,
                &s,
                json!({ "kind": "measure", "params": { "channels": ["nope"] } })
            )
            .is_err()
    );
}

/// The slide's Stain value says which colours are measured.
#[test]
fn an_ihc_slide_is_measured_in_dab() {
    let t = start();
    let (alice, _, p, s) = lab(&t, PermissionLevel::Private, "patina:demo");
    let pairs = [("Stain".to_owned(), "IHC: Ki-67".to_owned())];
    let of = patina_core::SOURCE_USER;
    pollster::block_on(alice.set_metadata(&p, std::slice::from_ref(&s), of, &pairs)).unwrap();
    for body in [
        json!({ "detector": "grid", "rect": [0, 0, 256, 256] }),
        json!({ "kind": "measure", "params": { "compartments": ["cell"] } }),
    ] {
        let job = alice.start_analysis(&p, &s, body).unwrap();
        let done = wait(&alice, &job);
        assert_eq!(done.state, "done", "{done:?}");
    }
    let d = stored(&alice, &p, &s);
    let has = |what: &str| d.columns().iter().any(|c| c.contains(what));
    assert!(has("DAB OD") && !has("Eosin OD"), "{:?}", d.columns());
}

fn mcp(t: &T, token: &str, name: &str, args: Value) -> Value {
    let body = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                      "params": {"name": name, "arguments": args}});
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .build()
        .into();
    let mut r = agent
        .post(&format!("{}/mcp", t.url))
        .header("authorization", &format!("Bearer {token}"))
        .header("content-type", "application/json")
        .send(body.to_string())
        .unwrap();
    assert_eq!(r.status().as_u16(), 200);
    let v: Value = serde_json::from_slice(&r.body_mut().read_to_vec().unwrap()).unwrap();
    let res = &v["result"];
    assert_ne!(res["isError"], true, "{name}: {res}");
    let text = res["content"][0]["text"].as_str().unwrap_or("null");
    serde_json::from_str(text).unwrap_or(Value::Null)
}

#[test]
fn agents_detect_cells_over_remote_mcp() {
    let t = start();
    let (alice, _, p, s) = lab(&t, PermissionLevel::Private, "patina:demo");
    let token = alice.token().to_owned();
    let list = mcp(&t, &token, "list_detectors", json!({}));
    assert!(
        list["detectors"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["id"] == "grid")
    );
    let job = mcp(
        &t,
        &token,
        "detect_cells",
        json!({ "project": p, "slide": s, "detector": "grid", "rect": [0, 0, 256, 256] }),
    );
    let id = job["id"].as_str().unwrap().to_owned();
    let mut state = String::new();
    for _ in 0..1000 {
        let st = mcp(&t, &token, "job_status", json!({ "job": id }));
        state = st["state"].as_str().unwrap().to_owned();
        if state == "done" {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(state, "done");
    let summary = mcp(
        &t,
        &token,
        "detections_summary",
        json!({ "project": p, "slide": s }),
    );
    assert_eq!(summary["count"], 16);
    // The slide's PHI check (run when it was added) is a job too.
    let jobs = mcp(&t, &token, "list_jobs", json!({ "slide": s }));
    let kinds: Vec<&str> = jobs
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|j| j["kind"].as_str())
        .filter(|k| *k != "phi_check")
        .collect();
    assert_eq!(kinds, ["detect"], "{jobs}");
    let models = mcp(&t, &token, "list_models", json!({}));
    assert!(
        models["models"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["name"] == "stardist-he")
    );
    // Not an administrator: no model folder path.
    assert!(models.get("folder").is_none());
    let _ = &t.server;
}

#[test]
fn a_body_nobody_reads_leaves_the_connection_open() {
    use std::io::{Read, Write};
    let t = start();
    let host = t.url.strip_prefix("http://").unwrap();
    let mut c = std::net::TcpStream::connect(host).unwrap();
    c.set_nodelay(true).unwrap();
    c.set_read_timeout(Some(std::time::Duration::from_secs(20)))
        .unwrap();
    // Refused before its body matters, and the body comes a moment after the
    // headers; then the next request on the same connection.
    for turn in 1..=2 {
        let head = format!(
            "POST /api/v1/jobs/1/cancel HTTP/1.1\r\nHost: {host}\r\nContent-Type: application/json\r\nContent-Length: 2\r\n\r\n"
        );
        c.write_all(head.as_bytes()).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(200));
        let sent = c.write_all(b"{}");
        let mut buf = [0; 4096];
        let n = c.read(&mut buf).unwrap_or(0);
        let reply = String::from_utf8_lossy(&buf[..n]).to_lowercase();
        assert!(
            sent.is_ok() && reply.starts_with("http/1.1 401"),
            "request {turn}: {sent:?}, {reply:?}"
        );
        assert!(!reply.contains("connection: close"), "{reply}");
    }
}
