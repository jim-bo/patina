//! The access log over HTTP: who opened what is written once, by person and
//! by agent; exports each time; and every route that shows data has a rule.

use std::sync::Arc;

use axum::http::Method;
use patina_core::{GroupRole, PermissionLevel};
use patina_remote::{ConnectOptions, ServerStore};
use patina_server::access_log::{AccessEntry, AccessLogConfig, Filter, Rule, rule};
use patina_server::{Background, Config, Server, auth, wait};
use serde_json::{Value, json};

const PASSWORD: &str = "a good password";
const SLIDE: &str = "patina:synthetic?size=2048x2048";

struct Lab {
    server: Background,
    state: Arc<Server>,
    project: String,
    slide: String,
    _data: tempfile::TempDir,
}

fn token(login: &str) -> String {
    format!("token-for-{login}-0123456789")
}

fn lab(access_log: AccessLogConfig) -> Lab {
    let data = tempfile::tempdir().unwrap();
    let state = Arc::new(
        Server::new(Config {
            data_dir: data.path().to_path_buf(),
            name: "Lab".into(),
            access_log,
            ..Config::default()
        })
        .unwrap(),
    );
    let hash = auth::hash_password(PASSWORD).unwrap();
    let g =
        patina_server::wait(state.db.create_group("lab", "", PermissionLevel::ReadOnly)).unwrap();
    for login in ["alice", "bob", "root"] {
        let u = patina_server::wait(state.db.create_user(
            login,
            login,
            Some(&hash),
            login == "root",
        ))
        .unwrap();
        patina_server::wait(
            state
                .db
                .add_token(u.id, &auth::token_hash(&token(login)), "test"),
        )
        .unwrap();
        patina_server::wait(state.db.set_member(g.id, u.id, GroupRole::Member)).unwrap();
    }
    let server = patina_server::spawn(state.clone()).unwrap();
    let alice =
        ServerStore::login(&server.url, "alice", PASSWORD, &ConnectOptions::default()).unwrap();
    let project = alice
        .create_project("Lung", "", Some("lab"))
        .unwrap()
        .info
        .id;
    let (status, added) = call(
        &server.url,
        "alice",
        "POST",
        &format!("/api/v1/projects/{project}/slides/register"),
        &json!({ "slides": [{ "path": SLIDE, "name": "Doe slide", "case": "JANE DOE S24-0001" }] }),
    );
    assert_eq!(status, 200, "{added}");
    let (_, slides) = call(
        &server.url,
        "alice",
        "GET",
        &format!("/api/v1/projects/{project}/slides"),
        &Value::Null,
    );
    let slide = slides[0]["id"].as_str().unwrap().to_owned();
    Lab {
        server,
        state,
        project,
        slide,
        _data: data,
    }
}

fn call(url: &str, who: &str, method: &str, path: &str, body: &Value) -> (u16, Value) {
    let a: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .user_agent("test-client/1")
        .build()
        .into();
    let req = ureq::http::Request::builder()
        .method(method)
        .uri(format!("{url}{path}"))
        .header("authorization", format!("Bearer {}", token(who)))
        .header("content-type", "application/json")
        .body(if body.is_null() {
            String::new()
        } else {
            body.to_string()
        })
        .unwrap();
    let mut r = a.run(req).unwrap();
    let bytes = r.body_mut().read_to_vec().unwrap();
    (
        r.status().as_u16(),
        serde_json::from_slice(&bytes).unwrap_or_else(|_| match bytes.is_empty() {
            true => Value::Null,
            false => String::from_utf8_lossy(&bytes).into(),
        }),
    )
}

impl Lab {
    fn get(&self, who: &str, path: &str) -> (u16, Value) {
        call(&self.server.url, who, "GET", path, &Value::Null)
    }

    fn slide_path(&self, rest: &str) -> String {
        format!(
            "/api/v1/projects/{}/slides/{}{rest}",
            self.project, self.slide
        )
    }

    fn log(&self, actor: &str, action: &str) -> Vec<AccessEntry> {
        let f = Filter {
            actor: Some(actor.into()),
            action: Some(action.into()),
            ..Filter::default()
        };
        wait(self.state.access.as_ref().unwrap().list(&f, 100)).unwrap()
    }
}

#[test]
fn opening_a_slide_is_written_once_a_person() {
    let l = lab(AccessLogConfig::default());
    assert_eq!(l.get("bob", &l.slide_path("/info")).0, 200);
    for col in 0..3 {
        assert_eq!(
            l.get("bob", &l.slide_path(&format!("/tiles/0/{col}/0"))).0,
            200
        );
    }
    let seen = l.log("bob", "slide.view");
    assert_eq!(seen.len(), 1, "{seen:?}");
    let e = &seen[0];
    assert_eq!(e.project.as_deref(), Some(l.project.as_str()));
    assert_eq!(e.target.as_deref(), Some(l.slide.as_str()));
    assert_eq!(e.address.as_deref(), Some("127.0.0.1"));
    assert_eq!(e.client.as_deref(), Some("test-client/1"));
    assert!(!e.agent && e.image.is_some() && e.session.len() == 16);

    // By the image's own address: the same slide, named the same way.
    let image = e.image.clone().unwrap();
    assert_eq!(
        l.get("root", &format!("/api/v1/images/{image}/info")).0,
        200
    );
    let e = &l.log("root", "slide.view")[0];
    assert_eq!(e.target.as_deref(), Some(l.slide.as_str()));
    assert_eq!(e.image.as_deref(), Some(image.as_str()));

    // A refused read is not a view, and no name is ever written.
    let (status, _) = l.get("bob", "/api/v1/projects/none/slides/none/info");
    assert_eq!(status, 404);
    assert_eq!(l.log("bob", "slide.view").len(), 1);
    assert_eq!(
        l.get("bob", &format!("/api/v1/projects/{}/slides", l.project))
            .0,
        200
    );
    let log = l.state.access.as_ref().unwrap();
    let all = wait(log.list(&Filter::default(), 1000)).unwrap();
    assert!(!format!("{all:?}").contains("JANE") && !format!("{all:?}").contains("Doe"));
}

#[test]
fn an_agents_read_says_so() {
    let l = lab(AccessLogConfig::default());
    let msg = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {
        "name": "get_region", "arguments": {"project": l.project, "slide": l.slide, "max_size": 64}}});
    let (status, r) = call(&l.server.url, "bob", "POST", "/mcp", &msg);
    assert_eq!(status, 200);
    assert_ne!(r["result"]["isError"], true, "{r}");
    let seen = l.log("bob", "slide.view");
    assert_eq!(seen.len(), 1);
    assert!(seen[0].agent);
    assert_eq!(seen[0].address.as_deref(), Some("127.0.0.1"));
    assert_eq!(seen[0].client.as_deref(), Some("test-client/1"));
}

#[test]
fn every_export_is_written() {
    let l = lab(AccessLogConfig::default());
    for _ in 0..2 {
        let path = format!("/api/v1/projects/{}/review/export", l.project);
        assert_eq!(l.get("bob", &path).0, 200);
    }
    assert_eq!(l.log("bob", "export").len(), 2);
}

#[test]
fn owners_read_their_projects_entries_and_administrators_all() {
    let l = lab(AccessLogConfig::default());
    l.get("bob", &l.slide_path("/info"));
    let mine = format!("/api/v1/access-log?project={}", l.project);
    assert_eq!(l.get("bob", &mine).0, 403);
    assert_eq!(l.get("bob", "/api/v1/access-log").0, 403);
    assert_eq!(l.get("alice", "/api/v1/access-log").0, 403);
    let (status, r) = l.get("alice", &format!("{mine}&actor=bob&action=slide.view"));
    assert_eq!((status, r.as_array().map(Vec::len)), (200, Some(1)), "{r}");
    let (_, r) = l.get("root", "/api/v1/access-log?since=2100-01-01");
    assert_eq!(r, json!([]));
    assert_eq!(l.get("root", "/api/v1/access-log?since=soon").0, 400);
    let (status, r) = l.get("root", "/api/v1/access-log/verify");
    assert_eq!((status, &r["ok"]), (200, &json!(true)), "{r}");
    assert_eq!(l.get("alice", "/api/v1/access-log/verify").0, 403);
}

#[test]
fn when_required_a_read_that_cannot_be_logged_is_refused() {
    for required in [true, false] {
        let l = lab(AccessLogConfig {
            required,
            ..AccessLogConfig::default()
        });
        let c = rusqlite::Connection::open(l._data.path().join("access.db")).unwrap();
        c.execute_batch(
            "CREATE TRIGGER full BEFORE INSERT ON access
             BEGIN SELECT RAISE(ABORT, 'disk full'); END;",
        )
        .unwrap();
        let (status, r) = l.get("bob", &l.slide_path("/info"));
        assert_eq!(status, if required { 503 } else { 200 }, "{r}");
        // What shows no slide still works, so the server can be mended.
        assert_eq!(l.get("bob", "/api/v1/me").0, 200);
    }
}

#[test]
fn new_entries_are_copied_to_a_folder() {
    let out = tempfile::tempdir().unwrap();
    let l = lab(AccessLogConfig {
        export_dir: Some(out.path().to_owned()),
        export_secs: 1,
        ..AccessLogConfig::default()
    });
    l.get("bob", &l.slide_path("/info"));
    let end = std::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        let text: String = std::fs::read_dir(out.path())
            .unwrap()
            .map(|f| f.unwrap().path())
            .filter(|p| p.extension().is_some_and(|e| e == "jsonl"))
            .map(|p| std::fs::read_to_string(p).unwrap())
            .collect();
        if text.contains("\"slide.view\"") && text.contains("\"log\":\"audit\"") {
            break;
        }
        assert!(std::time::Instant::now() < end, "not copied: {text}");
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

/// A new route must be sorted in `access_log::rule`: either it is logged, or
/// it says it shows no slide, study or person's data.
#[test]
fn every_route_has_a_rule() {
    let doc: Value = serde_json::from_str(include_str!("../../../docs/openapi.json")).unwrap();
    let missing: Vec<&String> = doc["paths"]
        .as_object()
        .unwrap()
        .iter()
        .filter(|(p, ops)| ops.get("get").is_some() && rule(&Method::GET, p) == Rule::Unknown)
        .map(|(p, _)| p)
        .collect();
    assert!(
        missing.is_empty(),
        "no rule in access_log::rule for {missing:?}"
    );
}

/// Finding patients asks with a body, and is a read all the same.
#[test]
fn reading_patients_is_logged() {
    let p = "/api/v1/projects/{p}/patient-data";
    let action = |method: &Method, path: &str| match rule(method, path) {
        Rule::Log { action, .. } => action,
        r => panic!("{path} is not logged: {r:?}"),
    };
    assert_eq!(action(&Method::GET, p), "patients.data");
    for read in ["find", "summary", "patient"] {
        let path = format!("{p}/{read}");
        assert_eq!(action(&Method::POST, &path), "patients.data");
    }
    for change in ["import", "published"] {
        let path = format!("{p}/{change}");
        assert_eq!(action(&Method::POST, &path), "project.browse");
    }
}

/// A search over every project shows only those the person may see, and is
/// written down for each project it showed patients of.
#[test]
fn a_search_across_projects_is_written_for_each_it_read() {
    let l = lab(AccessLogConfig::default());
    let hidden = wait(
        l.state
            .db
            .create_group("elsewhere", "", PermissionLevel::Private),
    )
    .unwrap();
    let root = wait(l.state.db.user_by_login("root")).unwrap();
    wait(l.state.db.set_member(hidden.id, root.id, GroupRole::Member)).unwrap();
    let add = |who: &str, group: &str, name: &str, age: Option<u32>| {
        let made = call(
            &l.server.url,
            who,
            "POST",
            "/api/v1/projects",
            &json!({ "name": name, "group": group }),
        )
        .1;
        let p = made["id"].as_str().unwrap().to_owned();
        let slide = json!({ "path": SLIDE, "name": "A slide", "case": "P1" });
        let at = format!("/api/v1/projects/{p}");
        let to = format!("{at}/slides/register");
        let r = call(
            &l.server.url,
            who,
            "POST",
            &to,
            &json!({ "slides": [slide] }),
        );
        assert_eq!(r.0, 200, "{}", r.1);
        if let Some(age) = age {
            let table = json!({ "name": "Ages", "text": format!("id,Age\nP1,{age}\n"),
                "columns": [{ "source": "Age", "field": "age" }] });
            let to = format!("{at}/patient-data/import");
            let r = call(&l.server.url, who, "POST", &to, &table);
            assert_eq!(r.0, 200, "{}", r.1);
        }
        p
    };
    let skin = add("alice", "lab", "Skin", Some(61));
    let colon = add("alice", "lab", "Colon", Some(48));
    add("root", "elsewhere", "Hidden", Some(70));

    let ask = |what: &str, body: Value| {
        let to = format!("/api/v1/patient-data/{what}");
        call(&l.server.url, "bob", "POST", &to, &body)
    };
    let (s, r) = ask("find", json!({ "sort": "age" }));
    assert_eq!(s, 200, "{r}");
    // P1 of one project need not be P1 of the other.
    assert_eq!(r["found"], 2, "{r}");
    assert_eq!(r["shown"][0]["projects"][0]["name"], "Colon", "{r}");
    assert_eq!(r["projects"]["read"].as_array().unwrap().len(), 2, "{r}");
    // The lab's own project has no patient data.
    assert_eq!(r["projects"]["without"], 1, "{r}");
    let older = json!({ "filters": [{ "field": "age", "from": 60 }] });
    let (s, r) = ask("summary", older);
    assert_eq!(
        (s, &r["patients"]),
        (200, &json!({ "all": 2, "fit": 1 })),
        "{r}"
    );
    assert_eq!(r["projects"]["failed"], json!([]), "{r}");
    assert_eq!(
        ask("find", json!({ "filters": [{ "field": "shoe" }] })).0,
        400
    );

    let mut read: Vec<String> = l
        .log("bob", "patients.data")
        .into_iter()
        .map(|e| e.project.unwrap())
        .collect();
    read.sort_unstable();
    let mut both = vec![skin, colon];
    both.sort_unstable();
    assert_eq!(read, both, "each project once, however often it is asked");

    // A file of them is an export, from each project it has patients of.
    let (s, r) = ask("export", json!({}));
    assert_eq!(s, 200, "{r}");
    let text = r.as_str().unwrap();
    assert!(text.starts_with("Patient,Projects,Slides,Scans,Age"), "{r}");
    assert_eq!(l.log("bob", "export").len(), 2);
}
