//! A PHI check the server was running when it stopped goes on after the
//! restart with the slides it had not come to.
//!
//! In its own test binary, as it stops a server and edits its job list.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use patina_core::JobStatus;
use patina_core::project::{NewSlide, ProjectStore};
use patina_remote::{ConnectOptions, ServerStore};
use patina_server::{Config, Server, auth};
use serde_json::{Value, json};

const PASSWORD: &str = "a good password";

struct Running {
    url: String,
    server: Arc<Server>,
    _rt: tokio::runtime::Runtime,
}

fn serve(data: &Path) -> Running {
    let server = Arc::new(
        Server::new(Config {
            data_dir: data.to_path_buf(),
            name: "Test".into(),
            phi: patina_server::phi::PhiConfig {
                check_on_add: false,
                ..Default::default()
            },
            ..Config::default()
        })
        .unwrap(),
    );
    let rt = tokio::runtime::Runtime::new().unwrap();
    let listener = rt
        .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
        .unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let app = patina_server::app(server.clone());
    rt.spawn(async move { axum::serve(listener, app).await.unwrap() });
    Running {
        url,
        server,
        _rt: rt,
    }
}

fn check(store: &ServerStore, url: &str, project: &str, slides: &[&str]) -> JobStatus {
    let body: Value = serde_json::from_str(
        &ureq::post(format!("{url}/api/v1/projects/{project}/phi/check"))
            .header("authorization", format!("Bearer {}", store.token()))
            .header("content-type", "application/json")
            .send(json!({ "slides": slides }).to_string())
            .unwrap()
            .body_mut()
            .read_to_string()
            .unwrap(),
    )
    .unwrap();
    finished(store, body["id"].as_str().unwrap())
}

fn finished(store: &ServerStore, id: &str) -> JobStatus {
    for _ in 0..3000 {
        let s = store.job(id).unwrap();
        if s.finished() {
            assert_eq!(s.state, "done", "{s:?}");
            return s;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("job {id} did not finish: {:?}", store.job(id));
}

fn checked_at(store: &ServerStore, project: &str, slide: &str) -> String {
    pollster::block_on(store.get_slide(&project.to_owned(), &slide.to_owned()))
        .unwrap()
        .value("PHI checked")
        .unwrap()
        .to_owned()
}

#[test]
fn a_phi_check_goes_on_after_a_restart() {
    let slides = tempfile::tempdir().unwrap();
    let made = patina_phi::corpus::make(slides.path(), 2, 3).unwrap();
    let data = tempfile::tempdir().unwrap();
    let run = serve(data.path());
    let hash = auth::hash_password(PASSWORD).unwrap();
    patina_server::wait(
        run.server
            .db
            .create_user("admin", "Admin", Some(&hash), true),
    )
    .unwrap();
    let opts = ConnectOptions::default();
    let admin = ServerStore::login(&run.url, "admin", PASSWORD, &opts).unwrap();
    admin
        .create_group("lab", patina_core::PermissionLevel::ReadAnnotate)
        .unwrap();
    let p = admin
        .create_project("Cases", "", Some("lab"))
        .unwrap()
        .info
        .id;
    let ids: Vec<String> = made
        .iter()
        .map(|t| {
            pollster::block_on(admin.add_slide(
                &p,
                NewSlide {
                    uri: t.file.to_string_lossy().into_owned(),
                    ..Default::default()
                },
            ))
            .unwrap()
        })
        .collect();

    // Several slides are read at once; the results keep the asked order.
    let job = check(&admin, &run.url, &p, &[&ids[0], &ids[1]]);
    assert_eq!(job.result["checked"], 2, "{job:?}");
    for (i, id) in ids.iter().enumerate() {
        assert_eq!(job.result["slides"][i]["slide"], json!(id));
    }
    // The first slide again, in a later second.
    let first = checked_at(&admin, &p, &ids[0]).max(checked_at(&admin, &p, &ids[1]));
    std::thread::sleep(Duration::from_millis(1100));
    check(&admin, &run.url, &p, &[&ids[0]]);
    let kept = checked_at(&admin, &p, &ids[0]);
    assert!(kept > first);
    drop(run);

    // As the server leaves it when it stops after the first of the two
    // slides: running, and started after the second was last checked.
    let c = rusqlite::Connection::open(data.path().join("jobs.db")).unwrap();
    let n = c
        .execute(
            "UPDATE job SET state = 'running', created = ?2, result = NULL, finished = NULL
             WHERE id = ?1",
            [&job.id, &first],
        )
        .unwrap();
    assert_eq!(n, 1);
    drop(c);

    let run = serve(data.path());
    let admin = ServerStore::login(&run.url, "admin", PASSWORD, &opts).unwrap();
    let done = finished(&admin, &job.id);
    assert_eq!(done.result["checked"], 1, "{done:?}");
    assert_eq!(done.result["slides"][0]["slide"], json!(ids[1]));
    assert_eq!(checked_at(&admin, &p, &ids[0]), kept);
    assert!(checked_at(&admin, &p, &ids[1]) > first);
}
