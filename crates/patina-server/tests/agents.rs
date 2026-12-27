//! Which AI agents see slides that can hold patient data: approved
//! connections do, others get de-identified and public slides only.

use std::sync::Arc;

use axum::http::Method;
use patina_core::{GroupRole, PermissionLevel};
use patina_server::access_log::Filter;
use patina_server::agents::{AgentPhi, AgentsConfig, Scope, scope};
use patina_server::{Background, Config, Server, auth, wait};
use serde_json::{Value, json};

struct Lab {
    server: Background,
    state: Arc<Server>,
    project: String,
    slides: Vec<String>,
    _data: tempfile::TempDir,
}

fn lab(agents: AgentsConfig) -> Lab {
    let data = tempfile::tempdir().unwrap();
    let state = Arc::new(
        Server::new(Config {
            data_dir: data.path().to_path_buf(),
            name: "Lab".into(),
            agents,
            phi: patina_server::phi::PhiConfig {
                check_on_add: false,
                ..Default::default()
            },
            ..Config::default()
        })
        .unwrap(),
    );
    let g =
        patina_server::wait(state.db.create_group("lab", "", PermissionLevel::ReadOnly)).unwrap();
    for login in ["alice", "root"] {
        let u =
            patina_server::wait(state.db.create_user(login, login, None, login == "root")).unwrap();
        patina_server::wait(state.db.add_token(u.id, &auth::token_hash(login), "test")).unwrap();
        patina_server::wait(state.db.set_member(g.id, u.id, GroupRole::Member)).unwrap();
    }
    let server = patina_server::spawn(state.clone()).unwrap();
    let mut l = Lab {
        server,
        state,
        project: String::new(),
        slides: Vec::new(),
        _data: data,
    };
    let (s, p) = l.call(
        "alice",
        "POST",
        "/api/v1/projects",
        &json!({ "name": "Lung" }),
    );
    assert_eq!(s, 200, "{p}");
    l.project = p["id"].as_str().unwrap().to_owned();
    let (s, r) = l.call(
        "alice",
        "POST",
        &format!("/api/v1/projects/{}/slides/register", l.project),
        &json!({ "slides": [
            { "path": "patina:synthetic?size=2048x2048", "name": "Doe slide", "case": "JANE DOE" },
            { "path": "patina:synthetic?size=2048x1024", "name": "second", "case": "B" },
        ] }),
    );
    assert_eq!(s, 200, "{r}");
    let (_, all) = l.call(
        "alice",
        "GET",
        &format!("/api/v1/projects/{}/slides", l.project),
        &Value::Null,
    );
    l.slides = all
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["id"].as_str().unwrap().to_owned())
        .collect();
    l
}

fn approved_only() -> AgentsConfig {
    AgentsConfig {
        phi: AgentPhi::Approved,
        ..AgentsConfig::default()
    }
}

impl Lab {
    fn call(&self, token: &str, method: &str, path: &str, body: &Value) -> (u16, Value) {
        let a: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .build()
            .into();
        let req = ureq::http::Request::builder()
            .method(method)
            .uri(format!("{}{path}", self.server.url))
            .header("authorization", format!("Bearer {token}"))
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
            serde_json::from_slice(&bytes)
                .unwrap_or_else(|_| String::from_utf8_lossy(&bytes).into_owned().into()),
        )
    }

    /// An MCP tool's result: `Err` holds what the agent is told.
    fn tool(&self, token: &str, name: &str, args: Value) -> Result<Value, String> {
        let (s, v) = self.call(
            token,
            "POST",
            "/mcp",
            &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                     "params": { "name": name, "arguments": args } }),
        );
        if s != 200 {
            return Err(format!("{s} {v}"));
        }
        let r = v["result"].clone();
        if r["isError"] == true {
            return Err(r["content"][0]["text"].as_str().unwrap().to_owned());
        }
        Ok(r)
    }

    fn look(&self, token: &str, slide: &str) -> Result<Value, String> {
        self.tool(
            token,
            "get_region",
            json!({ "project": self.project, "slide": slide }),
        )
    }

    fn approve(&self) -> (i64, String) {
        let (s, c) = self.call(
            "root",
            "POST",
            "/api/v1/ai-connections",
            &json!({ "name": "Lab AI", "service": "A model on our own computers",
                     "agreement": "Made-up agreement 1", "approved_by": "Privacy office" }),
        );
        assert_eq!(s, 200, "{c}");
        assert_eq!(c["active"], true);
        let id = c["id"].as_i64().unwrap();
        let (s, t) = self.call(
            "root",
            "POST",
            &format!("/api/v1/ai-connections/{id}/tokens"),
            &json!({ "login": "alice" }),
        );
        assert_eq!(s, 200, "{t}");
        (id, t["token"].as_str().unwrap().to_owned())
    }
}

#[test]
fn by_default_an_agent_sees_what_its_user_may() {
    let l = lab(AgentsConfig::default());
    l.look("alice", &l.slides[0]).unwrap();
    let (_, info) = l.call("alice", "GET", "/api/v1/server", &Value::Null);
    assert_eq!(info["agents"], "any");
}

#[test]
fn an_unapproved_agent_gets_only_cleared_slides() {
    let l = lab(approved_only());
    let (_, info) = l.call("alice", "GET", "/api/v1/server", &Value::Null);
    assert_eq!(info["agents"], "approved");

    // It may see that projects exist, not what is in this one.
    l.tool("alice", "list_projects", json!({})).unwrap();
    let e = l.look("alice", &l.slides[0]).unwrap_err();
    assert!(e.contains("PHI status: unknown"), "{e}");
    let list = || l.tool("alice", "list_slides", json!({ "project": l.project }));
    let e = list().unwrap_err();
    assert!(e.contains("2 of this project's 2 slides"), "{e}");
    assert!(!e.contains("DOE"), "{e}");
    for (tool, args) in [
        ("audit_log", json!({ "project": l.project })),
        ("list_server_files", json!({})),
        ("list_viewers", json!({})),
        ("my_work", json!({})),
    ] {
        l.tool("alice", tool, args).unwrap_err();
    }

    // The person is not an agent.
    let slides = format!("/api/v1/projects/{}/slides", l.project);
    assert_eq!(l.call("alice", "GET", &slides, &Value::Null).0, 200);

    // One slide cleared: that slide. All of them: the project.
    let set = |s: &str, phi: &str| {
        patina_server::wait(l.state.db.set_phi(&l.project, &[s.to_owned()], phi, "test")).unwrap();
    };
    set(&l.slides[0], "deidentified");
    l.look("alice", &l.slides[0]).unwrap();
    l.look("alice", &l.slides[1]).unwrap_err();
    list().unwrap_err();
    // The automatic check alone does not clear a slide.
    set(&l.slides[1], "no_findings");
    l.look("alice", &l.slides[1]).unwrap_err();
    set(&l.slides[1], "public_source");
    list().unwrap();
    set(&l.slides[0], "contains_phi");
    l.look("alice", &l.slides[0]).unwrap_err();

    let f = Filter {
        action: Some("agent.refused".into()),
        target: Some(l.slides[0].clone()),
        ..Filter::default()
    };
    let refused = wait(l.state.access.as_ref().unwrap().list(&f, 10)).unwrap();
    assert_eq!(refused.len(), 1, "{refused:?}");
    assert_eq!(refused[0].actor, "alice");
    assert!(refused[0].agent);
}

#[test]
fn the_automatic_check_can_be_made_enough() {
    let l = lab(AgentsConfig {
        checked_is_enough: true,
        ..approved_only()
    });
    patina_server::wait(
        l.state
            .db
            .set_phi(&l.project, &l.slides, "no_findings", "test"),
    )
    .unwrap();
    l.look("alice", &l.slides[0]).unwrap();
}

#[test]
fn an_approved_connection_sees_them_until_its_approval_ends() {
    let l = lab(approved_only());
    let (id, token) = l.approve();
    l.look(&token, &l.slides[0]).unwrap();
    l.tool(&token, "list_slides", json!({ "project": l.project }))
        .unwrap();
    let log = l.state.access.as_ref().unwrap();
    let seen = wait(log.list(&Filter::default(), 50)).unwrap();
    let view = seen.iter().find(|e| e.action == "slide.view").unwrap();
    assert_eq!(view.actor, "alice");
    assert!(view.agent);
    assert_eq!(view.detail["ai"], id);

    // The token is the AI's, not alice's: it cannot sign in as her, use the
    // API past the tools, or see that it was approved.
    let slide = format!("/api/v1/projects/{}/slides/{}", l.project, l.slides[0]);
    for (method, path) in [
        ("POST", "/api/v1/auth/sign-in-link"),
        ("GET", "/api/v1/ai-connections"),
        ("GET", "/api/v1/home"),
        ("PATCH", slide.as_str()),
    ] {
        let (s, v) = l.call(&token, method, path, &json!({}));
        assert_eq!(s, 403, "{method} {path}: {v}");
    }

    let (_, all) = l.call("root", "GET", "/api/v1/ai-connections", &Value::Null);
    assert_eq!(all[0]["tokens"][0]["login"], "alice");
    let (s, c) = l.call(
        "root",
        "POST",
        &format!("/api/v1/ai-connections/{id}/end"),
        &Value::Null,
    );
    assert_eq!((s, &c["active"]), (200, &json!(false)));
    assert!(l.look(&token, &l.slides[0]).unwrap_err().starts_with("401"));
    let (s, _) = l.call(
        "root",
        "POST",
        &format!("/api/v1/ai-connections/{id}/tokens"),
        &json!({ "login": "alice" }),
    );
    assert_eq!(s, 400, "no tokens after the approval ended");
}

#[test]
fn only_administrators_approve_and_every_part_is_needed() {
    let l = lab(approved_only());
    let full = json!({ "name": "a", "service": "b", "agreement": "c", "approved_by": "d" });
    let post = |who: &str, b: &Value| l.call(who, "POST", "/api/v1/ai-connections", b);
    assert_eq!(post("alice", &full).0, 403);
    let mut no_agreement = full.clone();
    no_agreement["agreement"] = " ".into();
    assert_eq!(post("root", &no_agreement).0, 400);
    let mut past = full.clone();
    past["expires_at"] = "2020-01-01".into();
    assert_eq!(post("root", &past).0, 400);
    assert_eq!(post("root", &full).0, 200);
}

#[test]
fn agents_can_be_turned_off() {
    let l = lab(AgentsConfig {
        enabled: false,
        ..AgentsConfig::default()
    });
    let (_, token) = l.approve();
    for t in ["alice", &token] {
        let e = l.tool(t, "list_projects", json!({})).unwrap_err();
        assert!(e.contains("turned off"), "{e}");
    }
    assert_eq!(l.call("alice", "GET", "/api/v1/me", &Value::Null).0, 200);
}

/// What an unapproved agent may read without a look at any PHI status. A
/// new route is refused until it is put in `agents::scope`; one added here
/// must show no slide, study or person's data.
#[test]
fn few_routes_are_open_to_every_agent() {
    let doc: Value = serde_json::from_str(include_str!("../../../docs/openapi.json")).unwrap();
    let open: Vec<&str> = doc["paths"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .filter(|p| scope(&Method::GET, p) == Scope::Open)
        .filter(|p| !p.starts_with("/api/v1/catalog") && !p.starts_with("/api/v1/idc/"))
        .collect();
    let mut open = open;
    open.sort_unstable();
    assert_eq!(
        open,
        [
            "/api/v1/analysis/detectors",
            "/api/v1/analysis/models",
            "/api/v1/analysis/models/download",
            "/api/v1/groups",
            "/api/v1/me",
            "/api/v1/patient-fields",
            "/api/v1/projects",
            "/api/v1/projects/{p}/access",
            "/api/v1/server",
            "/api/v1/terms",
            "/api/v1/workflow-templates",
            "/api/v1/workflow-templates/check",
            "/api/v1/workflow-templates/{t}",
        ]
    );
    let dicom = "/api/v1/projects/{p}/dicomweb/studies/{study}/metadata";
    assert_eq!(scope(&Method::GET, dicom), Scope::Closed);
    let findings = "/api/v1/projects/{p}/findings";
    assert_eq!(scope(&Method::GET, findings), Scope::Closed);
    let summary = "/api/v1/projects/{p}/patient-data/summary";
    assert_eq!(scope(&Method::POST, summary), Scope::Patients);
    // Of many projects, some of which may hold PHI.
    let across = "/api/v1/patient-data/summary";
    assert_eq!(scope(&Method::POST, across), Scope::Closed);
    assert_eq!(scope(&Method::GET, "/api/v1/new"), Scope::Closed);
}
