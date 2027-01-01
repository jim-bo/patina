//! Findings: one entry with a mark on a CT slice and on a slide, who may
//! change it, and what is refused.

use std::sync::Arc;

use patina_core::project::{NewSlide, ProjectStore};
use patina_core::{GroupRole, PermissionLevel};
use patina_remote::{ConnectOptions, ServerStore};
use patina_server::{Background, Config, Server, auth};
use serde_json::{Value, json};

const PASSWORD: &str = "a good password";

struct Lab {
    server: Background,
    alice: ServerStore,
    project: String,
    slide: String,
    _data: tempfile::TempDir,
}

fn token(login: &str) -> String {
    format!("token-for-{login}-0123456789")
}

/// alice and bob annotate in group `lab`, whose project holds a slide and
/// the scan 1.2.3; carol is in no group.
fn lab() -> Lab {
    let data = tempfile::tempdir().unwrap();
    let server = Arc::new(
        Server::new(Config {
            data_dir: data.path().to_path_buf(),
            ..Config::default()
        })
        .unwrap(),
    );
    let hash = auth::hash_password(PASSWORD).unwrap();
    let group = patina_server::wait(server.db.create_group(
        "lab",
        "",
        PermissionLevel::ReadAnnotate,
    ))
    .unwrap();
    for login in ["alice", "bob", "carol"] {
        let u =
            patina_server::wait(server.db.create_user(login, login, Some(&hash), false)).unwrap();
        patina_server::wait(
            server
                .db
                .add_token(u.id, &auth::token_hash(&token(login)), "test"),
        )
        .unwrap();
        if login != "carol" {
            patina_server::wait(server.db.set_member(group.id, u.id, GroupRole::Member)).unwrap();
        }
    }
    let held = server.clone();
    let server = patina_server::spawn(server).unwrap();
    let alice =
        ServerStore::login(&server.url, "alice", PASSWORD, &ConnectOptions::default()).unwrap();
    let p = alice.create_project("Kidney", "", Some("lab")).unwrap();
    patina_server::wait(held.db.claim_dicom_study(&p.info.id, "1.2.3", "alice")).unwrap();
    let slide = pollster::block_on(alice.add_slide(
        &p.info.id,
        NewSlide {
            name: "H&E".into(),
            uri: "patina:demo".into(),
            ..Default::default()
        },
    ))
    .unwrap();
    Lab {
        server,
        alice,
        project: p.info.id,
        slide,
        _data: data,
    }
}

impl Lab {
    /// `(status, body)` of a call as `login` on the findings, or on one.
    fn call(&self, login: &str, method: &str, id: &str, body: Option<Value>) -> (u16, Value) {
        let sep = if id.is_empty() { "" } else { "/" };
        let req = ureq::http::Request::builder()
            .method(method)
            .uri(format!(
                "{}/api/v1/projects/{}/findings{sep}{id}",
                self.server.url, self.project
            ))
            .header("authorization", format!("Bearer {}", token(login)))
            .header("content-type", "application/json")
            .body(body.map(|b| b.to_string()).unwrap_or_default())
            .unwrap();
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .allow_non_standard_methods(true)
            .build()
            .into();
        let mut r = agent.run(req).unwrap();
        let status = r.status().as_u16();
        let text = r.body_mut().read_to_string().unwrap();
        (status, serde_json::from_str(&text).unwrap_or(Value::Null))
    }
}

fn on_scan(scan: &str) -> Value {
    json!({"on": "scan", "scan": scan, "series": "1.2.3.4", "instance": "1.2.3.4.5", "slice": 44,
           "closed": true, "points": [[10.0, 10.0], [30.0, 10.0], [30.0, 25.5]], "spacing": [0.7, 0.7]})
}

fn finding(marks: Value) -> Value {
    json!({"name": " Kidney mass ", "color": "#ffb224", "marks": marks})
}

#[test]
fn a_finding_is_one_entry_for_scan_and_slide() {
    let lab = lab();
    let empty = lab.call("alice", "GET", "", None);
    assert_eq!(
        empty,
        (
            200,
            json!({"findings": [], "can_add": true, "can_carry": true})
        )
    );

    let (status, f) = lab.call(
        "alice",
        "POST",
        "",
        Some(finding(json!([on_scan("study:1.2.3")]))),
    );
    assert_eq!(status, 200, "{f}");
    assert_eq!(f["name"], "Kidney mass");
    assert_eq!((&f["owner"], &f["revision"]), (&json!("alice"), &json!(1)));
    let id = f["id"].as_str().unwrap();

    // The same finding on the slide.
    let slide = json!({"on": "slide", "slide": lab.slide, "annotation": "a-1"});
    let both = finding(json!([on_scan("study:1.2.3"), slide]));
    let change = |rev: u64, f: &Value| Some(json!({"base_revision": rev, "finding": f}));
    let (status, f) = lab.call("alice", "PUT", id, change(1, &both));
    assert_eq!(status, 200, "{f}");
    assert_eq!(f["marks"], both["marks"]);
    assert_eq!(f["revision"], 2);
    let (status, e) = lab.call("alice", "PUT", id, change(1, &both));
    assert_eq!(status, 409, "{e}");

    // bob sees it but may not change it; carol sees no such project.
    let (_, seen) = lab.call("bob", "GET", "", None);
    assert_eq!(seen["findings"][0]["editable"], false);
    assert_eq!(seen["can_add"], true);
    assert_eq!(lab.call("bob", "PUT", id, change(2, &both)).0, 403);
    assert_eq!(lab.call("bob", "DELETE", id, None).0, 403);
    assert_eq!(lab.call("carol", "GET", "", None).0, 404);
    assert_eq!(lab.call("carol", "POST", "", Some(both.clone())).0, 404);

    // A slide taken out of the project does not lock the finding.
    pollster::block_on(
        lab.alice
            .remove_slides(&lab.project, std::slice::from_ref(&lab.slide)),
    )
    .unwrap();
    let mut renamed = both.clone();
    renamed["name"] = "Mass".into();
    assert_eq!(lab.call("alice", "PUT", id, change(2, &renamed)).0, 200);

    assert_eq!(lab.call("alice", "DELETE", id, None).0, 204);
    assert_eq!(lab.call("alice", "DELETE", id, None).0, 404);
}

#[test]
fn an_outline_on_a_scan_can_be_the_place_of_a_slide() {
    let lab = lab();
    let mut place = on_scan("study:1.2.3");
    place["slide"] = json!(lab.slide);
    let (status, f) = lab.call("alice", "POST", "", Some(finding(json!([place]))));
    assert_eq!(status, 200, "{f}");
    assert_eq!(f["marks"][0], place);
    // An outline that is no slide's place says nothing of one.
    let (_, f) = lab.call(
        "alice",
        "POST",
        "",
        Some(finding(json!([on_scan("study:1.2.3")]))),
    );
    assert!(f["marks"][0].get("slide").is_none(), "{f}");
    // Another project's slide is refused, and so is a line.
    place["slide"] = json!("nope");
    let (status, _) = lab.call("alice", "POST", "", Some(finding(json!([place]))));
    assert_eq!(status, 404);
    place["slide"] = json!(lab.slide);
    place["closed"] = json!(false);
    let (status, _) = lab.call("alice", "POST", "", Some(finding(json!([place]))));
    assert_eq!(status, 400);
}

#[test]
fn bad_marks_are_refused() {
    let lab = lab();
    let post = |b: Value| lab.call("alice", "POST", "", Some(b)).0;
    assert_eq!(post(finding(json!([on_scan("study:9.9")]))), 404);
    assert_eq!(
        post(finding(
            json!([{"on": "slide", "slide": "nope", "annotation": "a"}])
        )),
        404
    );
    // A public scan is read from its archive, so no project holds it.
    assert_eq!(post(finding(json!([on_scan("idc:abc")]))), 200);
    let with = |k: &str, v: Value| {
        let mut m = on_scan("study:1.2.3");
        m[k] = v;
        finding(json!([m]))
    };
    for bad in [
        finding(json!([])),
        with("scan", json!("/etc/passwd")),
        with("points", json!([[1.0, 1.0], [2.0, 2.0]])),
        with("points", json!([[-1.0, 1.0], [2.0, 2.0], [3.0, 3.0]])),
        with("spacing", json!([0.0, 1.0])),
        with("slide", json!("")),
        json!({"name": "", "color": "#ffb224", "marks": [on_scan("study:1.2.3")]}),
        json!({"name": "x", "color": "red", "marks": [on_scan("study:1.2.3")]}),
    ] {
        assert_eq!(post(bad.clone()), 400, "{bad}");
    }
}
