//! Sharing a project with people and groups, asking for access, and finding
//! people, on a running server.

use std::sync::Arc;

use patina_core::{GroupRole, PermissionLevel};
use patina_server::{Background, Config, Server, auth, wait};
use serde_json::{Value, json};

const PASSWORD: &str = "a good password";

struct T {
    s: Background,
    st: Arc<Server>,
    /// Alice's project in the private group `lab`.
    p: String,
    _data: tempfile::TempDir,
}

/// alice owns a project in `lab` (private), which pi owns and bob is in;
/// carol is in `clinic` and dave in no group. root is the administrator.
fn start(change: impl FnOnce(&mut Config)) -> T {
    let data = tempfile::tempdir().unwrap();
    let mut cfg = Config {
        data_dir: data.path().to_path_buf(),
        ..Config::default()
    };
    change(&mut cfg);
    let st = Arc::new(Server::new(cfg).unwrap());
    let hash = auth::hash_password(PASSWORD).unwrap();
    let mut ids = std::collections::HashMap::new();
    for who in ["alice", "bob", "carol", "dave", "pi", "root"] {
        let name = format!("{}{} Example", who[..1].to_uppercase(), &who[1..]);
        let u = wait(st.db.create_user(who, &name, Some(&hash), who == "root")).unwrap();
        ids.insert(who, u.id);
    }
    let group = |name: &str, all: &[(&str, GroupRole)]| {
        let g = wait(st.db.create_group(name, "", PermissionLevel::Private)).unwrap();
        for (who, role) in all {
            wait(st.db.set_member(g.id, ids[who], *role)).unwrap();
        }
    };
    use GroupRole::{Member, Owner};
    group("lab", &[("alice", Member), ("bob", Member), ("pi", Owner)]);
    group("clinic", &[("carol", Owner), ("alice", Member)]);
    let s = patina_server::spawn(st.clone()).unwrap();
    let mut t = T {
        s,
        st,
        p: String::new(),
        _data: data,
    };
    let (code, made) = t.call(
        "alice",
        "POST",
        "/projects",
        json!({ "name": "Biopsies", "group": "lab" }),
    );
    assert_eq!(code, 200, "{made}");
    t.p = made["id"].as_str().unwrap().to_owned();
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

    fn share(&self, who: &str, body: Value) -> (u16, Value) {
        self.call(who, "PUT", &format!("/projects/{}/shares", self.p), body)
    }

    fn unshare(&self, who: &str, body: Value) -> u16 {
        let path = format!("/projects/{}/shares/remove", self.p);
        self.call(who, "POST", &path, body).0
    }

    fn sees(&self, who: &str) -> bool {
        let (code, _) = self.call(who, "GET", &format!("/projects/{}", self.p), Value::Null);
        let (_, list) = self.call(who, "GET", "/projects", Value::Null);
        let (_, home) = self.call(who, "GET", "/home", Value::Null);
        let seen = code == 200;
        let listed = |v: &Value| v.as_array().unwrap().iter().any(|p| p["id"] == *self.p);
        assert_eq!(listed(&list), seen, "{who}: the list says the same");
        assert_eq!(listed(&home["projects"]), seen, "{who}: so does Home");
        seen
    }

    fn sharing(&self, who: &str) -> Value {
        let path = format!("/projects/{}/shares", self.p);
        let (code, v) = self.call(who, "GET", &path, Value::Null);
        assert_eq!(code, 200, "{who}: {v}");
        v
    }
}

#[track_caller]
fn refused(r: (u16, Value), code: u16, says: &str) {
    let text = r.1["message"].as_str().unwrap_or_default().to_owned();
    assert_eq!(r.0, code, "{}", r.1);
    assert!(text.contains(says), "{text}");
}

#[test]
fn a_person_gets_one_project_and_what_they_were_given() {
    let t = start(|_| {});
    assert!(!t.sees("dave"));
    let (code, v) = t.share("alice", json!({ "user": "dave", "level": "read-annotate" }));
    assert_eq!(code, 200, "{v}");
    assert_eq!(v["shares"][0]["user"]["display_name"], "Dave Example");
    assert!(t.sees("dave"));
    let me = |who: &str| {
        t.call(
            who,
            "GET",
            &format!("/projects/{}/access", t.p),
            Value::Null,
        )
        .1
    };
    assert_eq!(me("dave")["shared"], "read-annotate");
    let home = t.call("dave", "GET", "/home", Value::Null).1;
    assert_eq!(home["projects"][0]["level"], "read-annotate");
    assert_eq!(home["projects"][0]["shared"], true);

    // Annotating and organising follow it; another project stays closed.
    let tag = |who: &str| {
        t.call(
            who,
            "PATCH",
            &format!("/projects/{}", t.p),
            json!({ "description": "x" }),
        )
    };
    refused(
        tag("dave"),
        403,
        "shared with you for viewing and annotating",
    );
    let (_, other) = t.call(
        "alice",
        "POST",
        "/projects",
        json!({ "name": "Other", "group": "lab" }),
    );
    let path = format!("/projects/{}", other["id"].as_str().unwrap());
    assert_eq!(t.call("dave", "GET", &path, Value::Null).0, 404);

    t.share("pi", json!({ "user": "dave", "level": "read-write" }));
    assert_eq!(tag("dave").0, 200);
    // They may not share it on, nor see who is in the group.
    refused(
        t.share("dave", json!({ "user": "carol", "level": "read-only" })),
        403,
        "Only alice or an owner of the group lab",
    );
    let theirs = t.sharing("dave");
    assert_eq!(theirs["may_share"], false);
    assert_eq!(
        (
            theirs["members"].as_array().unwrap().len(),
            &theirs["group_size"]
        ),
        (0, &json!(3))
    );

    // They may leave it.
    assert_eq!(t.unshare("dave", json!({ "user": "dave" })), 204);
    assert!(!t.sees("dave"));

    let log = t
        .call(
            "alice",
            "GET",
            &format!("/audit?project={}", t.p),
            Value::Null,
        )
        .1;
    let said: Vec<_> = log
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["target"] == "dave")
        .map(|e| (e["action"].as_str().unwrap(), e["actor"].as_str().unwrap()))
        .collect();
    assert_eq!(
        said,
        [
            ("project_unshare", "dave"),
            ("project_share", "pi"),
            ("project_share", "alice")
        ]
    );
}

#[test]
fn a_group_gets_it_and_a_private_group_can_have_one_project() {
    let t = start(|_| {});
    assert_eq!(
        t.share("alice", json!({ "group": "clinic", "level": "read-only" }))
            .0,
        200
    );
    assert!(t.sees("carol"));
    // bob is in the project's own group, which is private.
    assert!(!t.sees("bob"));
    assert_eq!(
        t.share("alice", json!({ "group": "lab", "level": "read-annotate" }))
            .0,
        200
    );
    assert!(t.sees("bob"));
    assert_eq!(
        t.unshare("pi", json!({ "group": "clinic" })),
        204,
        "pi is not in it"
    );
    assert!(!t.sees("carol"));
    // A group is only named by who is in it.
    refused(
        t.share("pi", json!({ "group": "clinic", "level": "read-only" })),
        404,
        "clinic",
    );
}

#[test]
fn what_would_change_nothing_is_refused_with_the_reason() {
    let t = start(|_| {});
    for (body, says) in [
        (
            json!({ "user": "alice", "level": "read-only" }),
            "alice owns this project",
        ),
        (
            json!({ "user": "pi", "level": "read-only" }),
            "as an owner of the group lab",
        ),
        (json!({ "user": "dave", "level": "private" }), "to view"),
        (json!({ "level": "read-only" }), "one of user and group"),
        (
            json!({ "user": "dave", "group": "lab", "level": "read-only" }),
            "one of user and group",
        ),
    ] {
        refused(t.share("alice", body), 400, says);
    }
    refused(
        t.share("alice", json!({ "user": "nobody", "level": "read-only" })),
        404,
        "nobody",
    );
    // Someone who can't open it learns nothing.
    assert_eq!(
        t.share("bob", json!({ "user": "dave", "level": "read-only" }))
            .0,
        404
    );
}

#[test]
fn an_agent_can_not_share() {
    let t = start(|_| {});
    let path = format!("/projects/{}/shares", t.p);
    let body = json!({ "user": "dave", "level": "read-only" });
    let r = t.call_as("alice", "PUT", &path, body, &[("x-patina-agent", "1")]);
    refused(r, 403, "a person does that");
    assert!(!t.sees("dave"));
}

#[test]
fn asking_says_nothing_and_is_answered_beside_the_project() {
    let t = start(|_| {});
    let ask = |who: &str, p: &str| {
        t.call(
            who,
            "POST",
            &format!("/projects/{p}/access-request"),
            json!({}),
        )
    };
    let there = ask("dave", &t.p);
    assert_eq!(there, (204, Value::Null));
    assert_eq!(ask("dave", "no-such-project"), there);
    assert_eq!(ask("dave", &t.p), there, "asking again");
    assert!(!t.sees("dave"));
    // Who can open it already has nothing to ask.
    ask("alice", &t.p);

    let v = t.sharing("alice");
    assert_eq!(v["requests"].as_array().unwrap().len(), 1);
    assert_eq!(v["requests"][0]["user"]["login"], "dave");
    let waiting = |who: &str| t.call(who, "GET", "/projects", Value::Null).1[0]["requests"].clone();
    assert_eq!(waiting("alice"), 1);

    let (_, v) = t.share("alice", json!({ "user": "dave", "level": "read-only" }));
    assert_eq!(v["requests"], json!([]));
    assert_eq!(waiting("alice"), Value::Null);
    assert!(t.sees("dave"));

    ask("carol", &t.p);
    assert_eq!(
        t.sharing("dave")["requests"],
        json!([]),
        "only for who may answer"
    );
    assert_eq!(t.unshare("alice", json!({ "user": "carol" })), 204);
    assert!(!t.sees("carol"));
}

#[test]
fn people_are_found_by_those_who_may_share_or_add_them() {
    let t = start(|_| {});
    let find = |who: &str, q: &str, to: &str| {
        t.call(who, "GET", &format!("/people?q={q}&{to}"), Value::Null)
    };
    let project = format!("project={}", t.p);
    let (_, v) = find("alice", "DAVE", &project);
    assert_eq!(
        v["people"],
        json!([{ "login": "dave", "display_name": "Dave Example" }])
    );
    assert_eq!(
        find("alice", "cli", &project).1["groups"],
        json!(["clinic"])
    );
    assert_eq!(find("alice", "%20", &project).1["people"], json!([]));
    let id = wait(t.st.db.user_by_login("dave")).unwrap().id;
    wait(t.st.db.set_disabled(id, true)).unwrap();
    assert_eq!(find("alice", "dave", &project).1["people"], json!([]));

    let lab = wait(t.st.db.group_by_name("lab")).unwrap().id;
    let group = format!("group={lab}");
    assert_eq!(find("pi", "carol", &group).1["people"][0]["login"], "carol");
    assert_eq!(find("alice", "carol", &group).0, 403);
    assert_eq!(find("bob", "carol", &project).0, 404);
    assert_eq!(find("pi", "carol", "").0, 400);
}

/// Turning it off stops what was shared before, without losing it.
#[test]
fn sharing_can_be_kept_inside_the_group() {
    let t = start(|c| c.sharing.outside_group = Some(false));
    let level = PermissionLevel::ReadOnly;
    let dave = wait(t.st.db.user_by_login("dave")).unwrap().id;
    let to = patina_server::db::ShareTo::User(dave);
    wait(t.st.db.set_share(&t.p, to, level, "alice")).unwrap();
    assert!(!t.sees("dave"));
    assert_eq!(t.sharing("alice")["shares"][0]["paused"], true);

    refused(
        t.share("alice", json!({ "user": "carol", "level": "read-only" })),
        403,
        "carol is not in lab",
    );
    assert_eq!(
        t.share("alice", json!({ "user": "bob", "level": "read-only" }))
            .0,
        200
    );
    assert!(t.sees("bob"));
    let path = format!("/people?q=a&project={}", t.p);
    let (_, v) = t.call("alice", "GET", &path, Value::Null);
    let logins: Vec<_> = v["people"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["login"].clone())
        .collect();
    assert_eq!(logins, ["bob", "pi"], "\"a\" is in everyone's surname");
    assert_eq!(v["groups"], json!(["lab"]));
}

#[test]
fn servers_for_patient_data_or_the_public_keep_it_inside_unless_told() {
    use patina_server::shares::Sharing;
    let with = |change: &dyn Fn(&mut Config)| {
        let mut c = Config::default();
        change(&mut c);
        c.sharing()
    };
    assert_eq!(with(&|_| {}), Sharing::Anyone);
    assert_eq!(with(&patina_server::phi_mode::apply), Sharing::Group);
    assert_eq!(with(&|c| c.guests.enabled = true), Sharing::Group);
    assert_eq!(with(&|c| c.read_only = true), Sharing::Off);
    assert_eq!(with(&|c| c.single_user = Some("me".into())), Sharing::Off);
    let told = |c: &mut Config| {
        patina_server::phi_mode::apply(c);
        c.sharing.outside_group = Some(true);
    };
    assert_eq!(with(&told), Sharing::Anyone);
}

#[test]
fn a_mention_waits_in_the_work_of_who_can_open_the_project() {
    let t = start(|_| {});
    let slides = format!("/projects/{}/slides", t.p);
    let (code, made) = t.call(
        "alice",
        "POST",
        &slides,
        json!({ "name": "A1", "uri": "patina:demo" }),
    );
    assert_eq!(code, 200, "{made}");
    let slide = format!("{slides}/{}", made["id"].as_str().unwrap());
    let notes = format!("{slide}/notes");
    let ask = |who: &str| {
        json!({
            "op": "post", "text": "@Carol Example is this necrosis?",
            "mentions": [{ "login": who }],
        })
    };
    // Whoever couldn't read it can't be mentioned, whether or not they exist.
    for who in ["carol", "nobody"] {
        let (code, why) = t.call("alice", "POST", &notes, ask(who));
        assert_eq!(code, 400, "{why}");
        assert!(why.to_string().contains("can't open this project"), "{why}");
    }
    let share = json!({ "user": "carol", "level": "read-annotate" });
    let to = format!("/projects/{}/shares", t.p);
    assert_eq!(t.call("alice", "PUT", &to, share).0, 200);
    let (code, made) = t.call("alice", "POST", &notes, ask("carol"));
    assert_eq!(code, 200, "{made}");
    let note = &made["notes"]["notes"][0];
    assert_eq!(note["mentions"][0]["name"], "Carol Example", "{note}");

    let (_, work) = t.call("carol", "GET", "/my-work", Value::Null);
    let m = &work["mentions"][0];
    assert_eq!(m["by"], "Alice Example", "{work}");
    assert_eq!((&m["slide_name"], &m["note"]), (&json!("A1"), &note["id"]));
    // Nothing for anyone else, and alice's is not agent work.
    for who in ["alice", "bob", "pi"] {
        let (_, work) = t.call(who, "GET", "/my-work", Value::Null);
        assert!(work["mentions"].is_null() && work["notes"].is_null());
    }

    let answer = json!({ "op": "post", "text": "Yes", "reply_to": note["id"] });
    assert_eq!(t.call("carol", "POST", &notes, answer).0, 200);
    let (_, work) = t.call("carol", "GET", "/my-work", Value::Null);
    assert!(work["mentions"].is_null(), "{work}");

    // Alice has not had the slide open, so nothing is marked new yet.
    let news = |who: &str| t.call(who, "GET", "/news", Value::Null).1["projects"].clone();
    assert_eq!(news("alice"), json!({}));
    let (code, opened) = t.call("alice", "POST", &format!("{slide}/opened"), Value::Null);
    assert_eq!((code, &opened["before"]), (200, &Value::Null));
    std::thread::sleep(std::time::Duration::from_millis(1100));
    let more = json!({ "op": "post", "text": "And here", "reply_to": note["id"] });
    assert_eq!(t.call("carol", "POST", &notes, more).0, 200);
    let new = news("alice");
    let s = &new[&t.p].as_object().unwrap().values().next().unwrap();
    assert_eq!(s["people"][0]["display_name"], "Carol Example", "{new}");
    assert_eq!(s["what"], json!(["note"]));
    std::thread::sleep(std::time::Duration::from_millis(1100));
    let left = format!("{slide}/left");
    assert_eq!(t.call("alice", "POST", &left, Value::Null).0, 204);
    assert_eq!(news("alice"), json!({}));
}
