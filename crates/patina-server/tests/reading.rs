//! Reading a project independently: others' annotations and notes stay
//! hidden on the server until both have finished the slide.

use std::sync::Arc;

use patina_core::{GroupRole, PermissionLevel};
use patina_server::{Background, Config, Server, auth, wait};
use serde_json::{Value, json};

const PASSWORD: &str = "a good password";

pub(crate) struct T {
    pub(crate) s: Background,
    pub(crate) st: Arc<Server>,
    /// Alice's project, which bob and carol may annotate and dave may view.
    pub(crate) p: String,
    pub(crate) slide: String,
    _data: tempfile::TempDir,
}

pub(crate) fn start() -> T {
    let data = tempfile::tempdir().unwrap();
    let cfg = Config {
        data_dir: data.path().to_path_buf(),
        ..Config::default()
    };
    let st = Arc::new(Server::new(cfg).unwrap());
    let hash = auth::hash_password(PASSWORD).unwrap();
    let lab = wait(st.db.create_group("lab", "", PermissionLevel::ReadAnnotate)).unwrap();
    let out = wait(st.db.create_group("visitors", "", PermissionLevel::Private)).unwrap();
    for who in ["alice", "bob", "carol", "dave"] {
        let u = wait(st.db.create_user(who, who, Some(&hash), false)).unwrap();
        let g = if who == "dave" { out.id } else { lab.id };
        wait(st.db.set_member(g, u.id, GroupRole::Member)).unwrap();
    }
    let s = patina_server::spawn(st.clone()).unwrap();
    let mut t = T {
        s,
        st,
        p: String::new(),
        slide: String::new(),
        _data: data,
    };
    let project = json!({ "name": "Biopsies", "group": "lab" });
    t.p = t.ok("alice", "POST", "/projects", project)["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let share = json!({ "user": "dave", "level": "read-only" });
    t.ok("alice", "PUT", &t.at("/shares"), share);
    let slide = json!({ "name": "A1", "uri": "patina:demo" });
    t.slide = t.ok("alice", "POST", &t.at("/slides"), slide)["id"]
        .as_str()
        .unwrap()
        .to_owned();
    t
}

impl T {
    fn call(&self, who: &str, method: &str, path: &str, body: Value) -> (u16, Value) {
        self.call_as(who, method, path, body, &[])
    }

    fn call_as(
        &self,
        who: &str,
        method: &str,
        path: &str,
        body: Value,
        headers: &[(&str, &str)],
    ) -> (u16, Value) {
        let a: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .build()
            .into();
        let token = format!("token-of-{who}");
        let u = wait(self.st.db.user_by_login(who)).unwrap();
        let hash = auth::token_hash(&token);
        if wait(self.st.db.user_for_token(&hash)).unwrap().is_none() {
            wait(self.st.db.add_token(u.id, &hash, "test")).unwrap();
        }
        let mut req = ureq::http::Request::builder()
            .method(method)
            .uri(format!("{}/api/v1{path}", self.s.url))
            .header("content-type", "application/json")
            .header("authorization", format!("Bearer {token}"));
        for (k, v) in headers {
            req = req.header(*k, *v);
        }
        let mut r = a.run(req.body(body.to_string()).unwrap()).unwrap();
        let text = r.body_mut().read_to_string().unwrap();
        (
            r.status().as_u16(),
            serde_json::from_str(&text).unwrap_or(Value::Null),
        )
    }

    pub(crate) fn at(&self, rest: &str) -> String {
        format!("/projects/{}{rest}", self.p)
    }

    pub(crate) fn on(&self, rest: &str) -> String {
        self.at(&format!("/slides/{}{rest}", self.slide))
    }

    pub(crate) fn ok(&self, who: &str, method: &str, path: &str, body: Value) -> Value {
        let (code, v) = self.call(who, method, path, body);
        assert!(code < 300, "{who} {method} {path}: {code} {v}");
        v
    }

    fn get(&self, who: &str, path: &str) -> Value {
        self.ok(who, "GET", path, Value::Null)
    }

    /// The ids of the shapes `who` is sent.
    fn shapes(&self, who: &str) -> Vec<String> {
        ids(&self.get(who, &self.on("/annotations")))
    }

    /// `who` saves what they see and these too.
    fn draw(&self, who: &str, more: &[Value]) -> (u16, Value) {
        let mut now = self.get(who, &self.on("/annotations"));
        let list = now["features"]["features"].as_array_mut().unwrap();
        list.extend(more.iter().cloned());
        self.save(who, &now)
    }

    fn save(&self, who: &str, set: &Value) -> (u16, Value) {
        let body = json!({ "features": set["features"], "base_revision": set["revision"] });
        self.call(who, "PUT", &self.on("/annotations"), body)
    }

    fn write(&self, who: &str, text: &str, more: Value) {
        let mut op = json!({ "op": "post", "text": text, "kind": "observation" });
        op.as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        self.ok(who, "POST", &self.on("/notes"), op);
    }

    fn notes(&self, who: &str) -> Vec<String> {
        let v = self.get(who, &self.on("/notes"));
        let all = v["notes"].as_array().cloned().unwrap_or_default();
        all.iter()
            .map(|n| n["text"].as_str().unwrap().to_owned())
            .collect()
    }

    pub(crate) fn read_independently(&self, on: bool) -> Value {
        self.ok("alice", "PUT", &self.at("/reading"), json!({ "on": on }))
    }

    pub(crate) fn finish(&self, who: &str) -> Value {
        self.ok(who, "POST", &self.on("/finish"), json!({}))
    }
}

fn ids(set: &Value) -> Vec<String> {
    let list = set["features"]["features"].as_array().unwrap();
    let mut out: Vec<String> = list
        .iter()
        .map(|f| f["id"].as_str().unwrap().to_owned())
        .collect();
    out.sort();
    out
}

fn square(id: &str) -> Value {
    json!({
        "type": "Feature", "id": id,
        "geometry": {"type": "Polygon", "coordinates": [[[0, 0], [9, 0], [9, 9], [0, 9], [0, 0]]]},
        "properties": {"objectType": "annotation"}
    })
}

/// The server's times are whole seconds.
fn later() {
    std::thread::sleep(std::time::Duration::from_millis(1100));
}

#[test]
fn others_work_is_hidden_until_both_have_finished() {
    let t = start();
    assert_eq!(t.draw("alice", &[square("where")]).0, 200);
    t.write("alice", "Please outline the tumour", json!({}));
    later();
    let r = t.read_independently(true);
    assert_eq!((&r["on"], &r["by"]), (&json!(true), &json!("alice")));

    assert_eq!(t.draw("bob", &[square("b1")]).0, 200);
    assert_eq!(t.draw("carol", &[square("c1")]).0, 200);
    t.write("bob", "Tumour on the left", json!({}));

    // Each sees what was there before and their own; so does who set it up.
    assert_eq!(t.shapes("bob"), ["b1", "where"]);
    assert_eq!(t.shapes("carol"), ["c1", "where"]);
    assert_eq!(t.shapes("alice"), ["where"]);
    assert_eq!(t.notes("carol"), ["Please outline the tumour"]);
    assert_eq!(t.notes("bob").len(), 2);
    // Who only looks reads nothing, and sees all.
    assert_eq!(t.shapes("dave"), ["b1", "c1", "where"]);
    assert_eq!(
        t.get("dave", &t.on("/annotations"))["others_hidden"],
        Value::Null
    );
    assert_eq!(t.get("carol", &t.on("/annotations"))["others_hidden"], true);

    // One has finished: the other's work is still out of sight.
    t.finish("bob");
    assert_eq!(t.shapes("bob"), ["b1", "where"]);
    assert_eq!(t.shapes("carol"), ["c1", "where"]);
    let before = t.get("bob", &t.on("/annotations"))["revision"].clone();
    let r = t.finish("carol");
    assert_eq!(r["finished"][&t.slide].as_array().unwrap().len(), 2);
    for who in ["bob", "carol"] {
        assert_eq!(t.shapes(who), ["b1", "c1", "where"], "{who}");
        assert_eq!(t.notes(who).len(), 2, "{who}");
    }
    assert_eq!(t.shapes("alice"), ["where"], "she has not finished");
    // An open window is told there is something new to load.
    let after = t.get("bob", &t.on("/annotations"))["revision"].clone();
    assert!(after.as_u64() > before.as_u64(), "{before} {after}");
    let history = t.get("bob", &t.on("/annotations/revisions"));
    assert_eq!(history[0]["revision"], after);

    // Off again, everyone sees everything.
    t.read_independently(false);
    assert_eq!(t.shapes("alice"), ["b1", "c1", "where"]);
    let last = t.get("alice", &t.on("/annotations"))["revision"].clone();
    assert!(last.as_u64() > after.as_u64(), "{after} {last}");
}

#[test]
fn nothing_gives_the_others_work_away() {
    let t = start();
    assert_eq!(t.draw("alice", &[square("where")]).0, 200);
    // Both have been here, so what is new would be marked.
    for who in ["bob", "carol"] {
        t.ok(who, "POST", &t.on("/opened"), json!({}));
    }
    later();
    t.read_independently(true);
    let mention = json!({ "mentions": [{ "login": "carol" }] });
    // An old date in a file does not show the shape to everyone.
    let mut old = square("b1");
    old["properties"]["patina"] = json!({ "created": "2001-01-01T00:00:00Z" });
    assert_eq!(t.draw("bob", &[old]).0, 200);
    t.write("bob", "Look here, @carol", mention);
    assert_eq!(t.shapes("carol"), ["where"]);

    let slide = t.get("carol", &t.on(""));
    assert_eq!(slide["annotation_counts"], json!({}), "{slide}");
    assert_eq!(slide["notes"], Value::Null, "{slide}");
    let list = t.get("carol", &t.at("/slides/query"));
    assert_eq!(list[0]["annotation_counts"], json!({}), "{list}");
    let revisions = t.get("carol", &t.on("/annotations/revisions"));
    let by: Vec<_> = revisions
        .as_array()
        .unwrap()
        .iter()
        .map(|r| &r["saved_by"])
        .collect();
    assert_eq!(by, ["alice"]);
    let at = t.get("bob", &t.on("/annotations"))["revision"].clone();
    let that = t.get("carol", &t.on(&format!("/annotations/revisions/{at}")));
    assert_eq!(ids(&that), ["where"]);
    assert_eq!(t.get("carol", "/news")["projects"], json!({}));
    assert_eq!(t.get("carol", "/my-work")["mentions"], Value::Null);
    let waited = t.get("carol", &t.on("/notes/changes?since=0&timeout=0"));
    assert_eq!(waited["notes"], json!([]));
    let region = json!({ "annotation": "b1" });
    assert_eq!(t.call("carol", "POST", &t.on("/region"), region).0, 404);
    let run = json!({ "kind": "detect", "detector": "nuclei-threshold", "annotation": "b1" });
    let (code, why) = t.call("carol", "POST", &t.on("/analysis"), run);
    assert_eq!(code, 400, "{why}");
    let reply = json!({ "op": "post", "text": "Mine", "kind": "observation" });
    let sent = t.ok("carol", "POST", &t.on("/notes"), reply);
    assert_eq!(
        sent["notes"]["notes"].as_array().unwrap().len(),
        1,
        "{sent}"
    );

    // What she saves leaves his as it was, and can't replace it either.
    assert_eq!(t.draw("carol", &[square("c1"), square("b1")]).0, 200);
    assert_eq!(t.shapes("carol"), ["c1", "where"]);
    assert_eq!(t.shapes("bob"), ["b1", "where"]);
    let mut mine = t.get("carol", &t.on("/annotations"));
    let list = mine["features"]["features"].as_array_mut().unwrap();
    list.retain(|f| f["id"] != "c1");
    assert_eq!(t.save("carol", &mine).0, 200);
    assert_eq!(t.shapes("dave"), ["b1", "where"]);

    t.finish("bob");
    t.finish("carol");
    assert_eq!(
        t.get("carol", "/my-work")["mentions"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert!(t.get("carol", "/news")["projects"][&t.p].is_object());
}

#[test]
fn who_decides_and_who_finishes() {
    let t = start();
    let on = json!({ "on": true });
    for who in ["bob", "dave"] {
        assert_eq!(
            t.call(who, "PUT", &t.at("/reading"), on.clone()).0,
            403,
            "{who}"
        );
    }
    let agent = [("x-patina-agent", "1")];
    let path = t.at("/reading");
    assert_eq!(t.call_as("alice", "PUT", &path, on, &agent).0, 403);
    assert_eq!(
        t.call("bob", "POST", &t.on("/finish"), json!({})).0,
        400,
        "it is off"
    );
    let first = t.read_independently(true);
    assert_eq!(first["may_change"], true);
    later();
    assert_eq!(
        t.read_independently(true)["since"],
        first["since"],
        "it was on"
    );
    assert_eq!(
        t.call_as("bob", "POST", &t.on("/finish"), json!({}), &agent)
            .0,
        403
    );
    assert_eq!(t.call("dave", "POST", &t.on("/finish"), json!({})).0, 403);
    let missing = t.at("/slides/nope/finish");
    assert_eq!(t.call("bob", "POST", &missing, json!({})).0, 404);
    let r = t.finish("bob");
    assert_eq!(
        (&r["may_change"], &r["reads"]),
        (&json!(false), &json!(true))
    );
    // Twice is once.
    let again = t.finish("bob");
    assert_eq!(again["finished"], r["finished"]);
}
