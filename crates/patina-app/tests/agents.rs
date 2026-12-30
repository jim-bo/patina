//! Which AI may see slides that can hold patient data in the desktop app:
//! commands sent through the queue `patina --mcp` and the viewer relay use,
//! with and without an approval.

use crate::common;

use std::path::Path;
use std::sync::Arc;

use egui_kittest::Harness;
use patina_app::{Approval, AutomationCmd, Reply, Source, StartOptions, ViewerApp};
use patina_core::project::{NewSlide, ProjectStore};
use patina_core::{GroupRole, PermissionLevel};
use patina_remote::{ConnectOptions, ServerStore};
use patina_server::access_log::{AccessLog, AccessLogConfig, Filter};
use patina_server::agents::{AgentPhi, AgentsConfig, Local};
use patina_server::{Config, Server, auth};
use serde_json::{Value, json};

struct App {
    h: Harness<'static, ViewerApp>,
    tx: patina_app::AgentSender,
}

fn app(config: &Path) -> App {
    let options = StartOptions {
        config_dir: Some(config.to_owned()),
        ..Default::default()
    };
    let mut h = Harness::builder()
        .with_size(egui::vec2(1024.0, 640.0))
        .with_pixels_per_point(1.0)
        .wgpu_setup(common::shared_gpu())
        .build_eframe(move |cc| ViewerApp::new(cc, options));
    let tx = h.state_mut().agent_channel();
    let mut a = App { h, tx };
    a.settle();
    a
}

impl App {
    fn settle(&mut self) {
        for _ in 0..4000 {
            self.h.step();
            if self.h.state().is_settled() && !self.h.state().automation_busy() {
                self.h.run_steps(4);
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("viewer did not settle");
    }

    fn person(&mut self, id: &str, args: Value) -> Value {
        let v = self
            .h
            .state_mut()
            .invoke(id, &args, Source::User)
            .unwrap_or_else(|e| panic!("{id}: {e}"));
        self.settle();
        v
    }

    fn send(&mut self, cmd: AutomationCmd, from: &Approval) -> Result<Value, String> {
        let (tx, rx) = std::sync::mpsc::channel();
        self.tx
            .send((cmd, Some(Reply::new(tx, from.clone()))))
            .unwrap();
        for _ in 0..4000 {
            self.h.step();
            if let Ok(r) = rx.try_recv() {
                let v: Value = serde_json::from_str(&r).unwrap();
                return match v["ok"] == true {
                    true => Ok(v["result"].clone()),
                    false => Err(v["error"].as_str().unwrap_or_default().to_owned()),
                };
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("no answer");
    }

    fn agent(&mut self, id: &str, args: Value, from: &Approval) -> Result<Value, String> {
        self.send(AutomationCmd::Run(id.to_owned(), args), from)
    }
}

/// A settings folder that shows patient data only to approved AI.
fn strict(more: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("server")).unwrap();
    std::fs::write(
        dir.path().join("server/server.toml"),
        format!("[agents]\nphi = \"approved\"\n{more}"),
    )
    .unwrap();
    dir
}

/// A project on this computer with one slide nobody has checked, open.
fn open_unchecked(a: &mut App) {
    a.person("project.new", json!({ "name": "Jane Roe biopsies" }));
    a.person(
        "project.add-slides",
        json!({ "paths": ["patina:demo", "patina:demo-multiplex"] }),
    );
    let list = a.person("project.list-slides", json!({}));
    let id = list["slides"][0]["id"].as_str().unwrap().to_owned();
    a.person("project.open-slide", json!({ "slide": id }));
}

const NONE: Approval = Approval::None;

#[test]
fn by_default_any_agent_sees_what_is_open() {
    let dir = tempfile::tempdir().unwrap();
    let mut a = app(dir.path());
    open_unchecked(&mut a);
    let v = a.agent("state.get", json!({}), &NONE).unwrap();
    assert_eq!(v["project"]["name"], "Jane Roe biopsies", "{v}");
    a.agent("project.recent", json!({}), &NONE).unwrap();
}

#[test]
fn an_unapproved_agent_gets_only_cleared_slides() {
    let dir = strict("checked_is_enough = true\n");
    let mut a = app(dir.path());
    // The generated slide holds nobody's data, and so does the catalog.
    a.agent("file.demo", json!({}), &NONE).unwrap();
    a.settle();
    a.agent("state.get", json!({}), &NONE).unwrap();
    a.agent("catalog.list", json!({}), &NONE).unwrap();
    // The window, and what reaches past the open slide, might show anything.
    for (id, args) in [
        ("project.recent", json!({})),
        ("state.action-log", json!({})),
        ("work.list", json!({})),
        ("figure.list", json!({})),
    ] {
        let e = a.agent(id, args, &NONE).unwrap_err();
        assert!(e.contains("patina ai"), "{id}: {e}");
    }
    let window = AutomationCmd::Capture {
        region: None,
        max_size: 200,
        window: true,
    };
    a.send(window, &NONE).unwrap_err();
    a.send(AutomationCmd::Click(5.0, 5.0), &NONE).unwrap_err();

    // A slide nobody has checked.
    open_unchecked(&mut a);
    let shot = AutomationCmd::Capture {
        region: Some([0.0, 0.0, 100.0, 100.0]),
        max_size: 200,
        window: false,
    };
    a.send(shot, &NONE).unwrap_err();
    for id in ["state.get", "objects.get", "project.list-slides"] {
        let e = a.agent(id, json!({}), &NONE).unwrap_err();
        assert!(!e.contains("Roe"), "{id}: {e}");
    }
    a.agent("view.set", json!({ "zoom": 1.0 }), &NONE)
        .unwrap_err();
    // An approved AI sees all of it.
    let ok = Approval::Here(7);
    let v = a.agent("state.get", json!({}), &ok).unwrap();
    assert_eq!(v["project"]["name"], "Jane Roe biopsies", "{v}");
    let slides = a.agent("project.list-slides", json!({}), &ok).unwrap();
    let ids: Vec<String> = slides["slides"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["id"].as_str().unwrap().to_owned())
        .collect();

    // The check finds nothing on one slide, which is enough here: that slide, but not the project's lists or name.
    let lib = patina_project::LocalStore::open_library(
        dir.path().join(patina_project::LIBRARY_FILE),
        "test",
    )
    .unwrap();
    let project = v["project"]["id"].as_str().unwrap().to_owned();
    let clear = |n: usize| {
        pollster::block_on(lib.record_phi_check(&project, &ids[n], false)).unwrap();
    };
    clear(0);
    let v = a.agent("state.get", json!({}), &NONE).unwrap();
    assert!(v["slide"].is_string() && v["project"].is_null(), "{v}");
    a.agent("project.list-slides", json!({}), &NONE)
        .unwrap_err();
    // The agent opens the other one and is told nothing about it, but may
    // go back.
    let e = a
        .agent("project.open-slide", json!({ "slide": ids[1] }), &NONE)
        .unwrap_err();
    assert!(e.contains("patient data"), "{e}");
    a.agent("state.get", json!({}), &NONE).unwrap_err();
    a.agent("project.open-slide", json!({ "slide": ids[0] }), &NONE)
        .unwrap();
    a.settle();
    a.agent("state.get", json!({}), &NONE).unwrap();
    // A name that is not there does not bring back a list of those that are.
    let e = a
        .agent("project.open-slide", json!({ "slide": "nope" }), &NONE)
        .unwrap_err();
    assert_eq!(e, "it could not be opened");
    clear(1);
    a.agent("project.list-slides", json!({}), &NONE).unwrap();

    // The log has who was refused, and which AI was not.
    drop(a);
    let log = AccessLog::open(dir.path(), &AccessLogConfig::default()).unwrap();
    let all = patina_server::wait(log.list(&Filter::default(), 1000)).unwrap();
    let no = all
        .iter()
        .find(|e| e.action == "agent.refused" && e.detail["command"] == "objects.get");
    assert!(no.is_some_and(|e| e.agent && e.target.is_some()));
    assert!(
        all.iter()
            .any(|e| e.action == "command" && e.agent && e.detail["ai"] == 7)
    );
}

/// A catalog slide opens by itself with the person's project behind it. An
/// agent that may see the slide still learns nothing about that project.
#[test]
fn a_project_behind_a_catalog_slide_stays_hidden() {
    let slides = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../guides/slides");
    let text = format!(
        "[[storage]]\nname = \"demo\"\nkind = \"posix\"\nroot = {:?}\n",
        slides.canonicalize().unwrap()
    );
    patina_slide::locations::set(patina_slide::locations::parse(&text).unwrap());
    let dir = strict("checked_is_enough = true\n");
    let mut a = app(dir.path());
    open_unchecked(&mut a);
    let url = "loc://demo/pancreas-he.ome.tif";
    a.person("catalog.open", json!({ "url": url }));
    let shown = a.person("compare.state", json!({}));
    let slide = shown["panes"][0]["slide"].as_str().unwrap().to_owned();
    let lib = patina_project::LocalStore::open_library(
        dir.path().join(patina_project::LIBRARY_FILE),
        "test",
    )
    .unwrap();
    pollster::block_on(lib.record_phi_check(&"library".to_owned(), &slide, false)).unwrap();

    let v = a.agent("state.get", json!({}), &NONE).unwrap();
    assert!(v["slide"].is_string(), "{v}");
    assert!(!v.to_string().contains("Roe"), "{v}");
    for (id, args) in [
        ("catalog.add-open", json!({})),
        ("catalog.plan", json!({ "id": "cptac-ccrcc" })),
        ("go.projects", json!({})),
    ] {
        let r = a.agent(id, args, &NONE);
        let said = format!("{r:?}");
        assert!(!said.contains("Roe"), "{id}: {said}");
        if id != "go.projects" {
            assert!(said.contains("patina ai"), "{id}: {said}");
        }
    }
    // Nor did it change the project.
    a.person("go.projects", json!({}));
    let list = a.person("project.list-slides", json!({}));
    assert_eq!(list["slides"].as_array().unwrap().len(), 2, "{list}");
}

#[test]
fn agents_can_be_turned_off_and_a_broken_file_is_strict() {
    let dir = strict("enabled = false\n");
    let mut a = app(dir.path());
    let e = a
        .agent("catalog.list", json!({}), &Approval::Here(1))
        .unwrap_err();
    assert!(e.contains("turned off"), "{e}");

    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("server")).unwrap();
    std::fs::write(dir.path().join("server/server.toml"), "[agents]\nphy = 1\n").unwrap();
    let mut a = app(dir.path());
    assert!(a.h.state().notice().is_some());
    a.agent("project.recent", json!({}), &NONE).unwrap_err();
}

/// A server that asks for approval is obeyed whatever this computer asks,
/// and its own approval is the one that counts.
#[test]
fn a_servers_rule_holds_in_the_window() {
    let data = tempfile::tempdir().unwrap();
    let server = Server::new(Config {
        data_dir: data.path().to_path_buf(),
        agents: AgentsConfig {
            phi: AgentPhi::Approved,
            ..Default::default()
        },
        ..Config::default()
    })
    .unwrap();
    let server = Arc::new(server);
    let g = patina_server::wait(
        server
            .db
            .create_group("lab", "", PermissionLevel::ReadWrite),
    )
    .unwrap();
    let hash = auth::hash_password("a good password").unwrap();
    let u = patina_server::wait(server.db.create_user("bob", "bob", Some(&hash), false)).unwrap();
    patina_server::wait(server.db.set_member(g.id, u.id, GroupRole::Member)).unwrap();
    let server = patina_server::spawn(server).unwrap();
    let bob = ServerStore::login(
        &server.url,
        "bob",
        "a good password",
        &ConnectOptions::default(),
    )
    .unwrap();
    let p = bob.create_project("Biopsies", "", Some("lab")).unwrap();
    let slide = pollster::block_on(bob.add_slide(
        &p.info.id,
        NewSlide {
            name: "Demo slide".into(),
            uri: "patina:demo".into(),
            ..Default::default()
        },
    ))
    .unwrap();

    let dir = tempfile::tempdir().unwrap();
    let mut a = app(dir.path());
    // Before signing in there, this computer lets any agent in.
    a.agent("project.recent", json!({}), &NONE).unwrap();
    a.person(
        "server.sign-in",
        json!({ "url": server.url, "login": "bob", "password": "a good password" }),
    );
    a.person(
        "server.open-project",
        json!({ "server": server.url, "project": "Biopsies" }),
    );
    a.person("project.open-slide", json!({ "slide": slide }));
    for from in [
        NONE,
        Approval::Here(1),
        Approval::Server("http://other.example".into(), 1),
    ] {
        for id in ["state.get", "project.list-slides", "server.projects"] {
            let e = a.agent(id, json!({}), &from).unwrap_err();
            assert!(e.contains("administrator"), "{from:?} {id}: {e}");
        }
    }
    let from = Approval::Server(server.url.clone(), 1);
    a.agent("state.get", json!({}), &from).unwrap();
    a.agent("project.list-slides", json!({}), &from).unwrap();
}

#[test]
fn an_approval_on_this_computer_lasts_until_it_is_ended() {
    let dir = tempfile::tempdir().unwrap();
    let (local, _) = Local::load(dir.path());
    assert_eq!(patina_server::wait(local.approved("anything")), None);
    let args = |a: &[&str]| a.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
    let ai = |a: &[&str]| patina_server::cli::local_ai(dir.path(), &args(a));
    ai(&["approve", "Helper", "--service", "x"]).unwrap_err();
    ai(&[
        "approve",
        "Helper",
        "--service",
        "Claude",
        "--agreement",
        "BAA 1",
        "--approved-by",
        "Privacy office",
    ])
    .unwrap();
    // Printed, so the account is made; issue one here to have it.
    ai(&["token", "1"]).unwrap();
    let db = patina_server::db::Db::open(dir.path()).unwrap();
    let login = patina_server::wait(db.list_users()).unwrap()[0]
        .login
        .clone();
    let (token, _) = patina_server::wait(patina_server::agents::issue(&db, 1, &login, 5)).unwrap();
    assert_eq!(patina_server::wait(local.approved(&token)), Some(1));
    assert_eq!(patina_server::wait(local.approved("anything")), None);
    ai(&["end", "1"]).unwrap();
    assert_eq!(patina_server::wait(local.approved(&token)), None);
}
