//! PHI mode on a running server, and passwords that end old sign-ins.

use std::sync::Arc;

use patina_server::{Background, Config, Server, auth, phi_mode};
use serde_json::{Value, json};

const PASSWORD: &str = "a good password";

fn server(phi: bool) -> (Background, Arc<Server>, tempfile::TempDir) {
    let data = tempfile::tempdir().unwrap();
    let mut cfg = Config {
        data_dir: data.path().to_path_buf(),
        ..Config::default()
    };
    if phi {
        phi_mode::apply(&mut cfg);
    }
    let st = Arc::new(Server::new(cfg).unwrap());
    let hash = auth::hash_password(PASSWORD).unwrap();
    patina_server::wait(st.db.create_user("alice", "", Some(&hash), false)).unwrap();
    patina_server::wait(st.db.create_user("root", "", Some(&hash), true)).unwrap();
    (patina_server::spawn(st.clone()).unwrap(), st, data)
}

fn call(s: &Background, token: &str, method: &str, path: &str, body: &Value) -> (u16, Value) {
    let a: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .build()
        .into();
    let mut req = ureq::http::Request::builder()
        .method(method)
        .uri(format!("{}/api/v1{path}", s.url))
        .header("content-type", "application/json");
    if !token.is_empty() {
        req = req.header("authorization", format!("Bearer {token}"));
    }
    let body = if body.is_null() {
        String::new()
    } else {
        body.to_string()
    };
    let mut r = a.run(req.body(body).unwrap()).unwrap();
    let text = r.body_mut().read_to_string().unwrap();
    (
        r.status().as_u16(),
        serde_json::from_str(&text).unwrap_or(Value::Null),
    )
}

fn sign_in(s: &Background, login: &str, password: &str) -> (u16, String) {
    let (code, v) = call(
        s,
        "",
        "POST",
        "/auth/login",
        &json!({ "login": login, "password": password, "client": "test" }),
    );
    (code, v["token"].as_str().unwrap_or_default().to_owned())
}

#[test]
fn passwords_are_for_administrators_and_their_sign_ins_end() {
    let (s, st, _d) = server(true);
    let (_, info) = call(&s, "", "GET", "/server", &Value::Null);
    assert_eq!(info["phi_mode"], true);
    assert_eq!(info["agents"], "approved");
    assert_eq!(sign_in(&s, "alice", PASSWORD).0, 401);
    let (code, token) = sign_in(&s, "root", PASSWORD);
    assert_eq!(code, 200);
    // Nothing endless is left to end: this sign-in ends by itself.
    assert_eq!(patina_server::wait(st.db.end_endless_tokens()).unwrap(), 0);
    assert_eq!(call(&s, &token, "GET", "/me", &Value::Null).0, 200);
}

#[test]
fn turning_it_on_ends_the_sign_ins_that_never_would() {
    let (s, st, _d) = server(false);
    let (_, token) = sign_in(&s, "alice", PASSWORD);
    assert_eq!(call(&s, &token, "GET", "/me", &Value::Null).0, 200);
    assert_eq!(patina_server::wait(st.db.end_endless_tokens()).unwrap(), 1);
    assert_eq!(call(&s, &token, "GET", "/me", &Value::Null).0, 401);
}

#[test]
fn a_new_password_ends_the_other_sign_ins() {
    let (s, _st, _d) = server(false);
    let (_, here) = sign_in(&s, "alice", PASSWORD);
    let (_, elsewhere) = sign_in(&s, "alice", PASSWORD);
    let (_, root) = sign_in(&s, "root", PASSWORD);
    let me = |t: &str| call(&s, t, "GET", "/me", &Value::Null).0;
    let set = |t: &str| {
        let new = json!({ "password": "another good password" });
        assert_eq!(call(&s, t, "PATCH", "/users/alice", &new).0, 200);
    };
    set(&here);
    assert_eq!((me(&here), me(&elsewhere), me(&root)), (200, 401, 200));
    // Set by an administrator: every one of them.
    set(&root);
    assert_eq!((me(&here), me(&root)), (401, 200));
}
