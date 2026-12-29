//! Who is on a slide now, where they look and where they point.

use std::net::TcpStream;
use std::time::{Duration, Instant};

use patina_core::project::{NewSlide, ProjectStore};
use patina_remote::{ConnectOptions, ServerStore};
use patina_server::{auth, wait};
use serde_json::{Value, json};
use tungstenite::client::IntoClientRequest;
use tungstenite::{Message, WebSocket};

use crate::copies::two;
use crate::reading::{T, start};

/// A window that shows the slide.
struct Window {
    ws: WebSocket<TcpStream>,
    now: Value,
}

fn open(url: &str, path: &str, headers: &[(&str, &str)]) -> Result<Window, u16> {
    let at = format!("{}/api/v1{path}", url.replace("http://", "ws://"));
    let mut req = at.as_str().into_client_request().unwrap();
    for (k, v) in headers {
        let name: tungstenite::http::HeaderName = k.parse().unwrap();
        req.headers_mut().insert(name, v.parse().unwrap());
    }
    let stream = TcpStream::connect(url.trim_start_matches("http://")).unwrap();
    match tungstenite::client(req, stream) {
        Ok((ws, _)) => {
            let every = Some(Duration::from_millis(50));
            ws.get_ref().set_read_timeout(every).unwrap();
            Ok(Window {
                ws,
                now: Value::Null,
            })
        }
        Err(tungstenite::HandshakeError::Failure(tungstenite::Error::Http(r))) => {
            Err(r.status().as_u16())
        }
        Err(e) => panic!("{e}"),
    }
}

fn join(t: &T, who: &str) -> Window {
    // Makes the token, too.
    t.ok(who, "GET", &t.on(""), Value::Null);
    let token = format!("Bearer token-of-{who}");
    open(&t.s.url, &t.on("/here"), &[("authorization", &token)]).unwrap()
}

impl Window {
    fn send(&mut self, look: Value) {
        self.ws
            .send(Message::Text(look.to_string().into()))
            .unwrap();
    }

    /// Read until what it was told last fits `f`.
    fn until(&mut self, what: &str, f: impl Fn(&Value) -> bool) {
        let end = Instant::now() + Duration::from_secs(10);
        while Instant::now() < end {
            if let Ok(Message::Text(t)) = self.ws.read() {
                self.now = serde_json::from_str(&t).unwrap();
            }
            if !self.now.is_null() && f(&self.now) {
                return;
            }
        }
        panic!("{what}: {}", self.now);
    }

    fn sees(&mut self, who: &[&str]) {
        self.until(&format!("{who:?} are here"), |v| names(v) == who);
    }
}

fn names(v: &Value) -> Vec<&str> {
    let all = v["windows"].as_array().unwrap();
    let mut l: Vec<&str> = all
        .iter()
        .map(|w| w["user"]["login"].as_str().unwrap())
        .collect();
    l.sort_unstable();
    l
}

fn of<'a>(v: &'a Value, who: &str) -> &'a Value {
    let all = v["windows"].as_array().unwrap();
    all.iter().find(|w| w["user"]["login"] == who).unwrap()
}

#[test]
fn people_on_a_slide_see_each_other_come_look_and_go() {
    let t = start();
    let mut bob = join(&t, "bob");
    bob.sees(&[]);
    let mut dave = join(&t, "dave");
    dave.sees(&["bob"]);
    bob.sees(&["dave"]);

    dave.send(json!({ "view": [0, 0, 400, 300], "pointer": [20.5, 30] }));
    bob.until("dave's screen", |v| {
        of(v, "dave")["pointer"] == json!([20.5, 30.0])
    });
    assert_eq!(
        of(&bob.now, "dave")["view"],
        json!([0.0, 0.0, 400.0, 300.0])
    );
    // What isn't a place on a slide is left out.
    dave.send(json!({ "view": [400, 0, 0, 300] }));
    bob.until("no view", |v| of(v, "dave")["view"].is_null());
    let id = dave.now["you"].clone();
    bob.send(json!({ "following": id }));
    dave.until("bob follows", |v| of(v, "bob")["following"] == id);

    // Many moves arrive as few messages, the last of them the newest.
    for x in 0..200 {
        dave.send(json!({ "pointer": [x, 0] }));
    }
    bob.until("the last move", |v| {
        of(v, "dave")["pointer"] == json!([199.0, 0.0])
    });

    drop(dave);
    bob.sees(&[]);
}

#[test]
fn only_people_who_may_see_the_slide() {
    let t = start();
    let mut bob = join(&t, "bob");
    let token = [("authorization", "Bearer token-of-bob")];
    let code = |headers: &[(&str, &str)], path: &str| {
        let mut all = token.to_vec();
        all.extend(headers);
        open(&t.s.url, path, &all).err()
    };
    let here = t.on("/here");
    assert_eq!(code(&[("x-patina-agent", "1")], &here), Some(403));
    assert_eq!(
        code(&[("origin", "https://elsewhere.org")], &here),
        Some(403)
    );
    assert_eq!(code(&[], &t.at("/slides/nope/here")), Some(404));
    let anyone = open(&t.s.url, &here, &[]).err();
    assert_eq!(anyone, Some(401));

    t.ok("dave", "GET", &t.on(""), Value::Null);
    let mut dave = join(&t, "dave");
    bob.sees(&["dave"]);
    // Nobody hears of people on another slide.
    let other = json!({ "name": "A2", "uri": "patina:demo-multiplex" });
    let other = t.ok("alice", "POST", &t.at("/slides"), other)["id"].clone();
    let path = t.at(&format!("/slides/{}/here", other.as_str().unwrap()));
    let mut alone = open(&t.s.url, &path, &token).unwrap();
    alone.sees(&[]);
    dave.sees(&["bob"]);

    // Taken out of the project: asked for again, it is not there.
    let who = json!({ "user": "dave" });
    t.ok("alice", "POST", &t.at("/shares/remove"), who);
    bob.sees(&[]);
    let dave = [("authorization", "Bearer token-of-dave")];
    assert_eq!(open(&t.s.url, &here, &dave).err(), Some(404));
}

#[test]
fn where_someone_looks_is_hidden_while_reading_independently() {
    let t = start();
    let (mut bob, mut carol) = (join(&t, "bob"), join(&t, "carol"));
    let look = json!({ "view": [0, 0, 400, 300], "pointer": [20, 30] });
    bob.send(look.clone());
    carol.until("bob's screen", |v| of(v, "bob")["pointer"].is_array());
    t.read_independently(true);
    carol.until("it is hidden", |v| of(v, "bob")["pointer"].is_null());
    assert!(of(&carol.now, "bob")["view"].is_null());
    t.finish("bob");
    carol.send(look);
    bob.sees(&["carol"]);
    assert!(of(&bob.now, "carol")["view"].is_null());
    t.finish("carol");
    carol.until("both have finished", |v| of(v, "bob")["view"].is_array());
    bob.until("both have finished", |v| of(v, "carol")["view"].is_array());
}

#[test]
fn windows_on_two_copies_of_the_server_see_each_other() {
    let t = two();
    let opts = ConnectOptions::default();
    let a = ServerStore::login(&t.at[0].url, "alice", "a good password", &opts).unwrap();
    let p = a.create_project("Biopsies", "", Some("lab")).unwrap();
    let p = p.info.id;
    let new = NewSlide {
        name: "Demo slide".into(),
        uri: "patina:demo".into(),
        ..Default::default()
    };
    let slide = wait(a.add_slide(&p, new)).unwrap();
    let db = &t.servers[0].db;
    let alice = wait(db.user_by_login("alice")).unwrap();
    wait(db.add_token(alice.id, &auth::token_hash("hers"), "test")).unwrap();
    let path = format!("/projects/{p}/slides/{slide}/here");
    let [mut one, mut other] =
        [0, 1].map(|i| open(&t.at[i].url, &path, &[("authorization", "Bearer hers")]).unwrap());
    one.sees(&["alice"]);
    other.sees(&["alice"]);
    one.send(json!({ "pointer": [1, 2] }));
    other.until("the pointer", |v| {
        of(v, "alice")["pointer"] == json!([1.0, 2.0])
    });
    drop(one);
    other.sees(&[]);
}

fn some_cells(n: u64) -> Vec<u8> {
    let mut d = patina_core::Detections::new();
    let cell = |id: u64| {
        let x = id as f32 * 30.0;
        let cell = patina_core::Detection {
            id,
            nucleus: vec![[x, 10.0], [x + 10.0, 10.0], [x + 10.0, 20.0]],
            ..Default::default()
        };
        (cell, Vec::new())
    };
    d.append(&[], (1..=n).map(cell).collect());
    d.encode()
}

/// #814: whoever has the slide open is told when its cells are saved, also
/// through another copy of the server.
#[test]
fn windows_are_told_when_the_cells_were_saved() {
    let t = two();
    let opts = ConnectOptions::default();
    let a = ServerStore::login(&t.at[0].url, "alice", "a good password", &opts).unwrap();
    let p = a.create_project("Biopsies", "", Some("lab")).unwrap();
    let p = p.info.id;
    let new = NewSlide {
        name: "Demo slide".into(),
        uri: "patina:demo".into(),
        ..Default::default()
    };
    let slide = wait(a.add_slide(&p, new)).unwrap();
    let db = &t.servers[0].db;
    let alice = wait(db.user_by_login("alice")).unwrap();
    wait(db.add_token(alice.id, &auth::token_hash("hers"), "test")).unwrap();
    let path = format!("/projects/{p}/slides/{slide}/here");
    let mut windows =
        [0, 1].map(|i| open(&t.at[i].url, &path, &[("authorization", "Bearer hers")]).unwrap());
    for w in &mut windows {
        w.until("here", |v| v["windows"].is_array());
    }
    for n in [2, 3] {
        let cells = some_cells(n);
        wait(a.save_detections(&p, &slide, Some(cells.clone()))).unwrap();
        let print = patina_core::Detections::fingerprint(&cells);
        for w in &mut windows {
            w.until("told of the cells", |v| {
                v["changed"] == json!({ "what": "detections", "fingerprint": print })
            });
        }
    }
    wait(a.save_detections(&p, &slide, None)).unwrap();
    for w in &mut windows {
        w.until("told that they are gone", |v| {
            v["changed"] == json!({ "what": "detections", "fingerprint": null })
        });
    }
}
