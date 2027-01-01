//! The PHI decision sheet on a server: an agent reads it over MCP, a
//! person answers and signs off over HTTP (as the desktop viewer does for a
//! server project), and sign-off sets the slide's PHI status.

use std::sync::Arc;

use patina_core::{GroupRole, PermissionLevel};
use patina_remote::{ConnectOptions, ServerStore};
use patina_server::{Config, Server, auth};
use serde_json::{Value, json};

const PASSWORD: &str = "a good password";

struct T {
    url: String,
    _server: Arc<Server>,
    _dir: tempfile::TempDir,
    _rt: tokio::runtime::Runtime,
}

fn start(cfg: impl FnOnce(&std::path::Path) -> Config) -> T {
    let dir = tempfile::tempdir().unwrap();
    let server = Arc::new(Server::new(cfg(dir.path())).unwrap());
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
        _server: server,
        _dir: dir,
        _rt: rt,
    }
}

fn mcp(t: &T, token: &str, body: Value) -> Value {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .build()
        .into();
    let req = ureq::http::Request::builder()
        .method("POST")
        .uri(format!("{}/mcp", t.url))
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/json")
        .body(body.to_string())
        .unwrap();
    let mut resp = agent.run(req).unwrap();
    let bytes = resp.body_mut().read_to_vec().unwrap();
    assert_eq!(
        resp.status().as_u16(),
        200,
        "{}",
        String::from_utf8_lossy(&bytes)
    );
    serde_json::from_slice(&bytes).unwrap()
}

fn call(t: &T, token: &str, name: &str, args: Value) -> Value {
    mcp(
        t,
        token,
        json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": name, "arguments": args}}),
    )["result"]
        .clone()
}

fn ok(r: &Value) -> &Value {
    assert!(r["isError"].is_null(), "{r}");
    &r["structuredContent"]
}

/// A one-level, one-channel OME-Zarr slide at `dir/name`.
fn tiny_zarr(dir: &std::path::Path, name: &str) -> String {
    let root = dir.join(name);
    let write = |rel: &str, bytes: &[u8]| {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, bytes).unwrap();
    };
    let attrs = json!({ "multiscales": [{
        "version": "0.4",
        "axes": [{"name": "c", "type": "channel"}, {"name": "y", "type": "space"}, {"name": "x", "type": "space"}],
        "datasets": [{"path": "0", "coordinateTransformations": [{"type": "scale", "scale": [1.0, 0.5, 0.5]}]}]
    }]});
    write(".zattrs", attrs.to_string().as_bytes());
    let zarray = json!({
        "zarr_format": 2, "shape": [1, 48, 64], "chunks": [1, 48, 64],
        "dtype": "|u1", "compressor": null, "fill_value": 0,
        "order": "C", "filters": null, "dimension_separator": "/"
    });
    write("0/.zarray", zarray.to_string().as_bytes());
    let pixels: Vec<u8> = (0..48 * 64).map(|i| (i % 251) as u8).collect();
    write("0/0/0/0", &pixels);
    root.to_string_lossy().into_owned()
}

#[test]
fn a_person_answers_the_sheet_and_signs_off() {
    use patina_core::project::ProjectStore;
    let files = tempfile::tempdir().unwrap();
    let root = files.path().to_path_buf();
    let path = tiny_zarr(&root, "S1.ome.zarr");
    let roots = vec![root.clone()];
    let t = start(move |d| Config {
        data_dir: d.to_path_buf(),
        name: "Test".into(),
        slide_roots: roots,
        phi: patina_server::phi::PhiConfig {
            check_on_add: false,
            ..Default::default()
        },
        ..Config::default()
    });
    let opts = ConnectOptions::default();
    let admin = ServerStore::login(&t.url, "admin", PASSWORD, &opts).unwrap();
    admin.create_user("alice", PASSWORD, false).unwrap();
    let g = admin
        .create_group("lab", PermissionLevel::ReadAnnotate)
        .unwrap();
    admin.set_member(g.id, "alice", GroupRole::Member).unwrap();
    let alice = ServerStore::login(&t.url, "alice", PASSWORD, &opts).unwrap();
    let at = alice.token();
    let p = ok(&call(
        &t,
        at,
        "create_project",
        json!({"name": "PHI", "group": "lab"}),
    ))["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let r = call(
        &t,
        at,
        "register_slides",
        json!({"project": p, "slides": [{"path": path}], "tags": ["needs-review"]}),
    );
    let id = ok(&r)["slides"][0]["id"].as_str().unwrap().to_owned();

    // Not checked yet: nothing to answer, and no sign-off.
    let sheet = ok(&call(
        &t,
        at,
        "review_sheet",
        json!({"project": p, "slide": id}),
    ))
    .clone();
    assert_eq!(sheet["checked"], false, "{sheet}");
    let e = pollster::block_on(ProjectStore::sign_off_phi(&alice, &p, &id, None)).unwrap_err();
    assert!(e.to_string().contains("not been checked"), "{e}");

    // A stored report, as the PHI check leaves it.
    let report = json!({
        "checked_at": "2026-12-14T10:00:00Z",
        "findings": [
            {"location": "zarr/.zattrs/omero/name", "kind": "unclassified", "severity": "low", "excerpt": "S1"},
            {"location": "image/label/text[0]", "kind": "label-text", "severity": "medium", "excerpt": "J. S****"}
        ],
        "regions": []
    });
    pollster::block_on(alice.set_metadata(
        &p,
        std::slice::from_ref(&id),
        "phi",
        &[("PHI report".to_owned(), report.to_string())],
    ))
    .unwrap();
    let sheet = ok(&call(
        &t,
        at,
        "review_sheet",
        json!({"project": p, "slide": "S1.ome.zarr"}),
    ))
    .clone();
    let keys: Vec<&str> = sheet["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["key"].as_str().unwrap())
        .collect();
    assert_eq!(
        keys,
        ["field:zarr/.zattrs/omero/name", "image:label"],
        "{sheet}"
    );
    assert_eq!(sheet["items"][1]["number"], "2.1");
    assert_eq!(sheet["outcome"]["answered"], 0);

    // Over HTTP (as the viewer would): answers are checked against the sheet.
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .build()
        .into();
    let post = |path: &str, body: Value| -> (u16, Value) {
        let req = ureq::http::Request::builder()
            .method("POST")
            .uri(format!("{}/api/v1/projects/{p}/review/{path}", t.url))
            .header("authorization", format!("Bearer {at}"))
            .header("content-type", "application/json")
            .body(body.to_string())
            .unwrap();
        let mut resp = agent.run(req).unwrap();
        let bytes = resp.body_mut().read_to_vec().unwrap();
        (
            resp.status().as_u16(),
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    };
    let (code, _) = post(
        "answer",
        json!({"slide": id, "key": "image:label", "answer": "crop"}),
    );
    assert_eq!(code, 400);
    let (code, v) = post(
        "answer",
        json!({"slide": id, "key": "image:label", "answer": "drop"}),
    );
    assert_eq!(code, 200, "{v}");
    assert_eq!(v["outcome"]["answered"], 1);
    // One item left: sign-off is refused, and the status is unchanged.
    let (code, v) = post("sign-off", json!({"slide": id}));
    assert_eq!(code, 400, "{v}");
    assert!(
        v.to_string().contains("1 item still needs an answer"),
        "{v}"
    );
    let (code, _) = post(
        "answer",
        json!({"slide": id, "key": "field:zarr/.zattrs/omero/name", "answer": "keep"}),
    );
    assert_eq!(code, 200);
    // Through the remote store, as the desktop viewer signs off.
    let state = pollster::block_on(ProjectStore::sign_off_phi(
        &alice,
        &p,
        &id,
        Some("label has a name".into()),
    ))
    .unwrap();
    assert_eq!(state, "contains_phi");
    let st = pollster::block_on(ProjectStore::phi_states(&alice, &p)).unwrap();
    let row = st.iter().find(|s| s.slide == id).unwrap();
    assert_eq!(row.phi, "contains_phi", "{st:?}");
    assert_eq!(row.set_by.as_deref(), Some("alice"));
    let sheet = ok(&call(
        &t,
        at,
        "review_sheet",
        json!({"project": p, "slide": id}),
    ))
    .clone();
    assert_eq!(sheet["signed_off"]["outcome"], "contains_phi", "{sheet}");
    assert_eq!(sheet["signed_off"]["by"], "alice");

    // Keeping the label instead certifies the slide.
    post(
        "answer",
        json!({"slide": id, "key": "image:label", "answer": "keep"}),
    );
    let (code, v) = post("sign-off", json!({"slide": id}));
    assert_eq!(code, 200, "{v}");
    assert_eq!(v["phi"], "deidentified");

    // The person reviewing sees the real values (the viewer asks for them);
    // agents' sheets never carry them.
    let values = pollster::block_on(ProjectStore::phi_values(&alice, &p, &id)).unwrap();
    assert_eq!(
        values.get("name").map(String::as_str),
        Some("S1.ome.zarr"),
        "{values:?}"
    );
    let agent_sheet = ok(&call(
        &t,
        at,
        "review_sheet",
        json!({"project": p, "slide": id}),
    ))
    .clone();
    assert!(
        agent_sheet["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|i| i.get("value").is_none()),
        "{agent_sheet}"
    );

    // The sign-offs and the look at the values are in the audit log; there
    // is no sign-off tool for agents.
    let r = call(&t, at, "audit_log", json!({"project": p}));
    let log = r["content"][0]["text"].as_str().unwrap();
    assert!(
        log.contains("review_sign_off")
            && log.contains("review_answer")
            && log.contains("review_values"),
        "{log}"
    );
    let tools = mcp(
        &t,
        at,
        json!({"jsonrpc": "2.0", "id": 0, "method": "tools/list"}),
    );
    let names: Vec<&str> = tools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert!(
        names.contains(&"review_sheet")
            && !names.iter().any(|n| n.contains("sign_off"))
            && !names.contains(&"review_values"),
        "{names:?}"
    );
}

/// A de-identified copy made on the server from a signed-off slide's
/// answers, on a small synthetic SVS with a made-up date and user.
#[test]
fn the_server_makes_a_deidentified_copy() {
    use patina_core::project::ProjectStore;
    use patina_phi::synth::{Page, Tag, aperio_description, write_tiff};
    let files = tempfile::tempdir().unwrap();
    let root = files.path().to_path_buf();
    let path = root.join("CASE-77.svs");
    let desc = aperio_description(&[
        ("MPP", "0.5"),
        ("Date", "12/01/26"),
        ("User", "Jane Testperson"),
    ]);
    let page = |w: u32, tile| Page {
        width: w,
        height: w,
        rgb: vec![150; (w * w * 3) as usize],
        tags: vec![Tag::Ascii(270, desc.clone())],
        tile,
    };
    write_tiff(&path, &[page(512, Some(256)), page(64, None)]).unwrap();
    let roots = vec![root.clone()];
    let data = tempfile::tempdir().unwrap();
    let data_dir = data.path().to_path_buf();
    let t = start(move |_| Config {
        data_dir,
        name: "Test".into(),
        slide_roots: roots,
        phi: patina_server::phi::PhiConfig {
            check_on_add: false,
            ..Default::default()
        },
        ..Config::default()
    });
    let opts = ConnectOptions::default();
    let admin = ServerStore::login(&t.url, "admin", PASSWORD, &opts).unwrap();
    admin.create_user("alice", PASSWORD, false).unwrap();
    let g = admin
        .create_group("lab", PermissionLevel::ReadAnnotate)
        .unwrap();
    admin.set_member(g.id, "alice", GroupRole::Member).unwrap();
    let alice = ServerStore::login(&t.url, "alice", PASSWORD, &opts).unwrap();
    let at = alice.token();
    let p = ok(&call(
        &t,
        at,
        "create_project",
        json!({"name": "PHI", "group": "lab"}),
    ))["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let r = call(
        &t,
        at,
        "register_slides",
        json!({"project": p, "slides": [{"path": path.to_string_lossy()}]}),
    );
    let id = ok(&r)["slides"][0]["id"].as_str().unwrap().to_owned();
    let report = json!({
        "checked_at": "2026-12-14T10:00:00Z",
        "findings": [
            {"location": "tiff/ifd[0]/tag 270/aperio/Date", "kind": "date", "severity": "high", "excerpt": "12/0*/2*"}
        ],
        "regions": []
    });
    pollster::block_on(alice.set_metadata(
        &p,
        std::slice::from_ref(&id),
        "phi",
        &[("PHI report".to_owned(), report.to_string())],
    ))
    .unwrap();

    // Not signed off yet: refused, and nothing is written.
    let e = pollster::block_on(ProjectStore::make_deid_copy(&alice, &p, &id)).unwrap_err();
    assert!(e.to_string().contains("not signed off"), "{e}");

    let answers = std::collections::BTreeMap::from([(
        "field:tiff/ifd[0]/tag 270/aperio/Date".to_owned(),
        patina_core::review_sheet::Answer::Strip,
    )]);
    pollster::block_on(alice.set_metadata(
        &p,
        std::slice::from_ref(&id),
        "review",
        &[patina_core::review_sheet::answers_pair(&answers)],
    ))
    .unwrap();
    pollster::block_on(ProjectStore::sign_off_phi(&alice, &p, &id, None)).unwrap();
    let before = std::fs::read(&path).unwrap();
    let made = pollster::block_on(ProjectStore::make_deid_copy(&alice, &p, &id)).unwrap();
    let copy = made["slide"].as_str().unwrap().to_owned();
    let name = made["name"].as_str().unwrap();
    assert!(
        name.starts_with("deid-") && name.ends_with(".ome.tif"),
        "{made}"
    );
    // The reply names the file, never the server's folders.
    assert_eq!(made["report"]["path"], name, "{made}");
    assert_eq!(
        made["report"]["images_dropped"].as_array().unwrap().len(),
        1,
        "{made}"
    );
    assert_eq!(std::fs::read(&path).unwrap(), before, "original changed");

    let file = data.path().join("deidentified").join(&p).join(name);
    let bytes = std::fs::read(&file).unwrap();
    for phi in ["12/01/26", "Jane Testperson", "CASE-77"] {
        assert!(
            !bytes.windows(phi.len()).any(|w| w == phi.as_bytes()),
            "{phi} in the copy"
        );
    }
    let st = pollster::block_on(ProjectStore::phi_states(&alice, &p)).unwrap();
    assert_eq!(
        st.iter().find(|s| s.slide == copy).unwrap().phi,
        "deidentified",
        "{st:?}"
    );
    assert_eq!(
        st.iter().find(|s| s.slide == id).unwrap().phi,
        "contains_phi",
        "{st:?}"
    );
    let orig = pollster::block_on(alice.get_slide(&p, &id)).unwrap();
    assert!(
        orig.metadata
            .iter()
            .any(|kv| kv.key == "review.copy_slide" && kv.value == copy),
        "{orig:?}"
    );
    // Another answer is not what was signed: the sign-off ends, whoever
    // answers, and no copy is made until someone signs again.
    use patina_core::review_sheet::Answer;
    let date = "field:tiff/ifd[0]/tag 270/aperio/Date";
    admin.create_user("bob", PASSWORD, false).unwrap();
    admin.set_member(g.id, "bob", GroupRole::Member).unwrap();
    let bob = ServerStore::login(&t.url, "bob", PASSWORD, &opts).unwrap();
    let answer = |who: &ServerStore, a| {
        pollster::block_on(ProjectStore::answer_phi(who, &p, &id, date, Some(a))).unwrap()
    };
    let outcome = || {
        let s = pollster::block_on(alice.get_slide(&p, &id)).unwrap();
        patina_core::review::pair(&s, "review.outcome").map(str::to_owned)
    };
    let phi = || {
        let st = pollster::block_on(ProjectStore::phi_states(&alice, &p)).unwrap();
        st.into_iter().find(|s| s.slide == id).unwrap().phi
    };
    // The same answer again changes nothing.
    answer(&bob, Answer::Strip);
    assert_eq!(outcome().as_deref(), Some("contains_phi"));
    answer(&bob, Answer::Keep);
    assert_eq!(outcome(), None);
    assert_eq!(phi(), "flagged");
    // #1143: the copy made from that sign-off says that it is out of date,
    // and still does when a newer one is there.
    let stale = |copy: &str| {
        let s = pollster::block_on(alice.get_slide(&p, &copy.to_owned())).unwrap();
        patina_core::review::pair(&s, "review.copy_out_of_date").map(str::to_owned)
    };
    assert_eq!(stale(&copy).as_deref(), Some("sign_off_ended"));
    // The record says that it ended, who did it and what changed.
    let now = pollster::block_on(alice.get_slide(&p, &id)).unwrap();
    let ended = patina_core::review_sheet::withdrawals(&now);
    let last = ended.last().unwrap();
    assert_eq!(last.by, "bob");
    assert_eq!(last.signed_by.as_deref(), Some("alice"));
    let why = "changed from \"PHI: strip\" to \"Not PHI: keep\".";
    assert!(last.reason.ends_with(why), "{}", last.reason);
    let e = pollster::block_on(ProjectStore::make_deid_copy(&alice, &p, &id)).unwrap_err();
    assert!(e.to_string().contains("not signed off"), "{e}");
    answer(&alice, Answer::Strip);
    pollster::block_on(ProjectStore::sign_off_phi(&alice, &p, &id, None)).unwrap();
    let newer = pollster::block_on(ProjectStore::make_deid_copy(&alice, &p, &id)).unwrap();
    assert!(stale(&copy).is_some());
    assert_eq!(stale(newer["slide"].as_str().unwrap()), None);
    // Made once more from the same sign-off: the one before is replaced.
    pollster::block_on(ProjectStore::make_deid_copy(&alice, &p, &id)).unwrap();
    assert_eq!(
        stale(newer["slide"].as_str().unwrap()).as_deref(),
        Some("replaced")
    );
    let r = call(&t, at, "audit_log", json!({"project": p}));
    assert!(
        r["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("review_copy"),
        "{r}"
    );
}

/// A server set up for a de-identified submission (`[phi] rules =
/// "submission"`): a converted OME-Zarr whose pipeline forgot the label is
/// flagged with the label as a finding, and the same file without it
/// passes.
#[test]
fn submission_rules_flag_a_label_left_in_a_converted_zarr() {
    let files = tempfile::tempdir().unwrap();
    let root = files.path().to_path_buf();
    let leaky = root.join("case-1-he.ome.zarr");
    let clean = root.join("case-2-he.ome.zarr");
    for (dir, with_label) in [(&leaky, true), (&clean, false)] {
        let write = |rel: &str, bytes: &[u8]| {
            let p = dir.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, bytes).unwrap();
        };
        write(".zgroup", br#"{"zarr_format": 2}"#);
        write(".zattrs", br#"{"bioformats2raw.layout": 3}"#);
        write(
            "OME/METADATA.ome.xml",
            br#"<?xml version="1.0"?><OME xmlns="http://www.openmicroscopy.org/Schemas/OME/2016-06"><Image ID="Image:0" Name="slide"/><Image ID="Image:1" Name="label image"/></OME>"#,
        );
        let series: &[&str] = if with_label { &["0", "1"] } else { &["0"] };
        for s in series {
            let attrs = json!({"multiscales": [{"version": "0.4",
                "axes": [{"name": "c", "type": "channel"}, {"name": "y", "type": "space"}, {"name": "x", "type": "space"}],
                "datasets": [{"path": "0"}]}],
                "omero": {"rdefs": {"model": "color"}, "channels": [{"label": "R"}, {"label": "G"}, {"label": "B"}]}});
            write(&format!("{s}/.zattrs"), attrs.to_string().as_bytes());
            write(&format!("{s}/.zgroup"), br#"{"zarr_format": 2}"#);
            let arr = json!({"zarr_format": 2, "shape": [3, 32, 32], "chunks": [3, 32, 32],
                "dtype": "|u1", "compressor": null, "fill_value": 0, "order": "C",
                "filters": null, "dimension_separator": "/"});
            write(&format!("{s}/0/.zarray"), arr.to_string().as_bytes());
            write(&format!("{s}/0/0/0/0"), &vec![240u8; 3 * 32 * 32]);
        }
    }
    let roots = vec![root.clone()];
    let t = start(move |d| Config {
        data_dir: d.to_path_buf(),
        name: "Test".into(),
        slide_roots: roots,
        phi: patina_server::phi::PhiConfig {
            check_on_add: false,
            rules: "submission".into(),
        },
        ..Config::default()
    });
    let opts = ConnectOptions::default();
    let admin = ServerStore::login(&t.url, "admin", PASSWORD, &opts).unwrap();
    admin.create_user("alice", PASSWORD, false).unwrap();
    let g = admin
        .create_group("lab", PermissionLevel::ReadAnnotate)
        .unwrap();
    admin.set_member(g.id, "alice", GroupRole::Member).unwrap();
    let alice = ServerStore::login(&t.url, "alice", PASSWORD, &opts).unwrap();
    let at = alice.token();
    let p = ok(&call(
        &t,
        at,
        "create_project",
        json!({"name": "Sub", "group": "lab"}),
    ))["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let r = call(
        &t,
        at,
        "register_slides",
        json!({"project": p, "slides": [
            {"path": leaky.to_string_lossy(), "case": "case-1"},
            {"path": clean.to_string_lossy(), "case": "case-2"}
        ]}),
    );
    let ids: Vec<String> = ok(&r)["slides"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["id"].as_str().unwrap().to_owned())
        .collect();
    let job = ok(&call(&t, at, "phi_check", json!({"project": p})))["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let mut result = Value::Null;
    for _ in 0..600 {
        let r = call(&t, at, "job_status", json!({"job": job}));
        if r["structuredContent"]["state"] == "done" {
            result = r["structuredContent"]["result"].clone();
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let status = |id: &str| {
        result["slides"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["slide"] == id)
            .unwrap_or_else(|| panic!("{result}"))["status"]
            .clone()
    };
    assert_eq!(status(&ids[0]), "flagged", "{result}");
    assert_eq!(status(&ids[1]), "no_findings", "{result}");
    let sheet = ok(&call(
        &t,
        at,
        "review_sheet",
        json!({"project": p, "slide": ids[0]}),
    ))
    .clone();
    let label = sheet["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["key"] == "image:label")
        .unwrap_or_else(|| panic!("{sheet}"));
    assert!(
        label["details"].as_str().unwrap().contains("label-image"),
        "{label}"
    );
    // The browser has no sheet: the list says what kind of thing was found.
    let mut got = ureq::get(format!("{}/api/v1/projects/{p}/phi", t.url))
        .header("authorization", format!("Bearer {at}"))
        .call()
        .unwrap();
    let list: Value = serde_json::from_slice(&got.body_mut().read_to_vec().unwrap()).unwrap();
    let of = |id: &str| {
        let all = list.as_array().unwrap();
        all.iter().find(|s| s["slide"] == id).unwrap().clone()
    };
    let found = of(&ids[0])["found"].to_string();
    assert!(found.contains("the label image"), "{found}");
    assert!(of(&ids[1]).get("found").is_none(), "{list}");
}

#[test]
fn a_missing_rules_file_stops_the_server() {
    let d = tempfile::tempdir().unwrap();
    let f = d.path().join("server.toml");
    std::fs::write(&f, "[phi]\nrules = \"/no/such/rules.toml\"\n").unwrap();
    let e = patina_server::oidc::ServerFile::load(&f).unwrap_err();
    assert!(e.contains("[phi] rules"), "{e}");
    std::fs::write(&f, "[phi]\nrules = \"submission\"\n").unwrap();
    patina_server::oidc::ServerFile::load(&f).unwrap();
}

/// Approve case: a person takes the agent's suggestions and signs off the
/// whole case in one call, or nothing at all; an agent never can.
#[test]
fn a_person_approves_a_whole_case_and_an_agent_never() {
    use patina_core::project::ProjectStore;
    let files = tempfile::tempdir().unwrap();
    let root = files.path().to_path_buf();
    let paths: Vec<String> = ["A1.ome.zarr", "A2.ome.zarr", "A3.ome.zarr"]
        .iter()
        .map(|n| tiny_zarr(&root, n))
        .collect();
    let roots = vec![root.clone()];
    let t = start(move |d| Config {
        data_dir: d.to_path_buf(),
        name: "Test".into(),
        slide_roots: roots,
        phi: patina_server::phi::PhiConfig {
            check_on_add: false,
            ..Default::default()
        },
        ..Config::default()
    });
    let opts = ConnectOptions::default();
    let admin = ServerStore::login(&t.url, "admin", PASSWORD, &opts).unwrap();
    admin.create_user("alice", PASSWORD, false).unwrap();
    let g = admin
        .create_group("lab", PermissionLevel::ReadAnnotate)
        .unwrap();
    admin.set_member(g.id, "alice", GroupRole::Member).unwrap();
    let alice = ServerStore::login(&t.url, "alice", PASSWORD, &opts).unwrap();
    let at = alice.token();
    let p = ok(&call(
        &t,
        at,
        "create_project",
        json!({"name": "T", "group": "lab"}),
    ))["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let slides: Vec<Value> = paths
        .iter()
        .map(|p| json!({"path": p, "case": "A"}))
        .collect();
    let r = call(
        &t,
        at,
        "register_slides",
        json!({"project": p, "slides": slides}),
    );
    let ids: Vec<String> = ok(&r)["slides"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["id"].as_str().unwrap().to_owned())
        .collect();
    let clean = json!({"checked_at": "2026-12-18T10:00:00Z", "findings": [], "regions": []});
    let marked = json!({"checked_at": "2026-12-18T10:00:00Z",
        "findings": [{"location": "image/overview/ink[0]", "kind": "pen-mark", "severity": "low"}],
        "regions": [{"image": "slide", "kind": "ink", "bbox": [1, 1, 5, 5], "excerpt": ""}]});
    let report = |id: &String, r: &Value| {
        pollster::block_on(alice.set_metadata(
            &p,
            std::slice::from_ref(id),
            "phi",
            &[("PHI report".to_owned(), r.to_string())],
        ))
        .unwrap();
    };
    for (id, r) in ids.iter().zip([&clean, &clean, &marked]) {
        report(id, r);
    }
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .build()
        .into();
    let approve = |slides: &[String], as_agent: bool| -> (u16, Value) {
        let mut req = ureq::http::Request::builder()
            .method("POST")
            .uri(format!("{}/api/v1/projects/{p}/review/approve-case", t.url))
            .header("authorization", format!("Bearer {at}"))
            .header("content-type", "application/json");
        if as_agent {
            req = req.header("x-patina-agent", "1");
        }
        let body = json!({"case": "A", "slides": slides}).to_string();
        let mut resp = agent.run(req.body(body).unwrap()).unwrap();
        let bytes = resp.body_mut().read_to_vec().unwrap();
        (
            resp.status().as_u16(),
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    };
    let certified = || {
        pollster::block_on(ProjectStore::phi_states(&alice, &p))
            .unwrap()
            .iter()
            .filter(|s| s.phi == "deidentified")
            .count()
    };

    // The pen mark has no answer and no suggestion: nothing is signed off.
    let (code, v) = approve(&ids, false);
    assert_eq!(code, 400, "{v}");
    assert!(v.to_string().contains("needs an answer"), "{v}");
    // A slide the person was not shown is refused too.
    let (code, v) = approve(&ids[..2], false);
    assert_eq!(code, 400, "{v}");
    assert!(v.to_string().contains("not shown"), "{v}");
    assert_eq!(certified(), 0);

    let suggest = |answer: &str| {
        ok(&call(
            &t,
            at,
            "suggest_answers",
            json!({"project": p, "slide": ids[2], "suggestions": [
                {"key": "mark:phi-0", "answer": answer, "why": "a small ring"}
            ]}),
        ))
        .clone()
    };
    // Something to remove: not for one key.
    suggest("redact");
    let (code, v) = approve(&ids, false);
    assert_eq!(code, 400, "{v}");
    suggest("pen_mark");
    assert_eq!(approve(&ids, true).0, 403);
    assert_eq!(certified(), 0);

    // A file changed since its check stops the case.
    let mut moved = clean.clone();
    moved["file"] =
        serde_json::to_value(patina_phi::fingerprint(std::path::Path::new(&paths[0]))).unwrap();
    report(&ids[0], &moved);
    let attrs = std::path::Path::new(&paths[0]).join(".zattrs");
    let before = std::fs::read(&attrs).unwrap();
    std::fs::write(&attrs, b"{}").unwrap();
    let (code, v) = approve(&ids, false);
    assert_eq!(code, 400, "{v}");
    assert!(v.to_string().contains("changed"), "{v}");
    assert_eq!(certified(), 0);
    std::fs::write(&attrs, before).unwrap();
    report(&ids[0], &clean);

    let (code, v) = approve(&ids, false);
    assert_eq!(code, 200, "{v}");
    assert_eq!(
        (&v["signed"], &v["accepted"]),
        (&json!(3), &json!(1)),
        "{v}"
    );
    assert_eq!(certified(), 3);
    let log = call(&t, at, "audit_log", json!({"project": p})).to_string();
    assert_eq!(log.matches("case_approval").count(), 3, "{log}");
    // Again: all signed off already.
    let (_, v) = approve(&ids, false);
    assert_eq!(
        (&v["signed"], &v["already_signed_off"]),
        (&json!(0), &json!(3))
    );
}

/// Triage over MCP: an agent suggests answers (which stay suggestions)
/// and may not sign off; a person signs off the slides with nothing found
/// in one call, and the slide with a finding is left for its own sheet.
#[test]
fn agents_suggest_and_a_person_signs_off_clean_slides_together() {
    use patina_core::project::ProjectStore;
    let files = tempfile::tempdir().unwrap();
    let root = files.path().to_path_buf();
    let paths: Vec<String> = ["A1.ome.zarr", "A2.ome.zarr", "B1.ome.zarr"]
        .iter()
        .map(|n| tiny_zarr(&root, n))
        .collect();
    let roots = vec![root.clone()];
    let t = start(move |d| Config {
        data_dir: d.to_path_buf(),
        name: "Test".into(),
        slide_roots: roots,
        phi: patina_server::phi::PhiConfig {
            check_on_add: false,
            ..Default::default()
        },
        ..Config::default()
    });
    let opts = ConnectOptions::default();
    let admin = ServerStore::login(&t.url, "admin", PASSWORD, &opts).unwrap();
    admin.create_user("alice", PASSWORD, false).unwrap();
    let g = admin
        .create_group("lab", PermissionLevel::ReadAnnotate)
        .unwrap();
    admin.set_member(g.id, "alice", GroupRole::Member).unwrap();
    let alice = ServerStore::login(&t.url, "alice", PASSWORD, &opts).unwrap();
    let at = alice.token();
    let p = ok(&call(
        &t,
        at,
        "create_project",
        json!({"name": "T", "group": "lab"}),
    ))["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let slides: Vec<Value> = paths.iter().map(|p| json!({"path": p})).collect();
    let r = call(
        &t,
        at,
        "register_slides",
        json!({"project": p, "slides": slides}),
    );
    let ids: Vec<String> = ok(&r)["slides"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["id"].as_str().unwrap().to_owned())
        .collect();
    // Stored reports, as the check leaves them: two clean, one with a pen mark.
    let clean = json!({"checked_at": "2026-12-18T10:00:00Z", "findings": [], "regions": []});
    let marked = json!({"checked_at": "2026-12-18T10:00:00Z",
        "findings": [{"location": "image/overview/ink[0]", "kind": "pen-mark", "severity": "low"}],
        "regions": [{"image": "slide", "kind": "ink", "bbox": [1, 1, 5, 5], "excerpt": ""}]});
    for (id, r) in ids.iter().zip([&clean, &clean, &marked]) {
        pollster::block_on(alice.set_metadata(
            &p,
            std::slice::from_ref(id),
            "phi",
            &[("PHI report".to_owned(), r.to_string())],
        ))
        .unwrap();
    }

    // The agent suggests: a wrong key is refused, a right one is kept as a
    // suggestion with its reason, not as an answer.
    let r = call(
        &t,
        at,
        "suggest_answers",
        json!({"project": p, "slide": ids[2], "suggestions": [{"key": "mark:nope", "answer": "pen_mark"}]}),
    );
    assert_eq!(r["isError"], true, "{r}");
    let r = call(
        &t,
        at,
        "suggest_answers",
        json!({"project": p, "slide": ids[2], "suggestions": [
            {"key": "mark:phi-0", "answer": "pen_mark", "why": "a small ring at the tissue edge"}
        ]}),
    );
    let sheet = ok(&r).clone();
    assert_eq!(
        sheet["items"][0]["suggestion"]["answer"], "pen_mark",
        "{sheet}"
    );
    assert_eq!(sheet["items"][0]["suggestion"]["by"], "alice");
    assert!(sheet["items"][0]["answer"].is_null());
    assert_eq!(sheet["outcome"]["suggested"], 1);
    assert_eq!(sheet["outcome"]["answered"], 0);

    // Signing off clean slides: refused to an agent, done for a person.
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .build()
        .into();
    let post = |body: Value, as_agent: bool| -> (u16, Value) {
        let mut req = ureq::http::Request::builder()
            .method("POST")
            .uri(format!(
                "{}/api/v1/projects/{p}/review/sign-off-clean",
                t.url
            ))
            .header("authorization", format!("Bearer {at}"))
            .header("content-type", "application/json");
        if as_agent {
            req = req.header("x-patina-agent", "1");
        }
        let mut resp = agent.run(req.body(body.to_string()).unwrap()).unwrap();
        let bytes = resp.body_mut().read_to_vec().unwrap();
        (
            resp.status().as_u16(),
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    };
    let (code, _) = post(json!({"slides": ids}), true);
    assert_eq!(code, 403);
    let (code, v) = post(
        json!({"slides": ids, "note": "batch of clean slides"}),
        false,
    );
    assert_eq!(code, 200, "{v}");
    assert_eq!(v["signed"], 2, "{v}");
    assert_eq!(v["skipped_slides"][0]["slide"], ids[2].as_str(), "{v}");
    let st = pollster::block_on(ProjectStore::phi_states(&alice, &p)).unwrap();
    let phi = |id: &str| st.iter().find(|s| s.slide == id).unwrap().phi.clone();
    assert_eq!(phi(&ids[0]), "deidentified");
    assert_eq!(phi(&ids[1]), "deidentified");
    assert_ne!(phi(&ids[2]), "deidentified");
    // Again: nothing left to sign.
    let (_, v) = post(json!({"slides": ids}), false);
    assert_eq!(v["signed"], 0, "{v}");
    // Suggesting on a signed-off slide is refused.
    let r = call(
        &t,
        at,
        "suggest_answers",
        json!({"project": p, "slide": ids[0], "suggestions": []}),
    );
    assert_eq!(r["isError"], true, "{r}");

    // Triage and the certificate over MCP.
    let tri = ok(&call(&t, at, "phi_triage", json!({"project": p}))).clone();
    assert_eq!(tri["buckets"]["signed_off"], 2, "{tri}");
    assert_eq!(tri["buckets"]["marks"], 1, "{tri}");
    assert_eq!(tri["by_case"][0]["bucket"], "marks", "{tri}");
    let cert = ok(&call(
        &t,
        at,
        "phi_certificate",
        json!({"project": p, "format": "csv"}),
    ))
    .clone();
    assert_eq!(cert["signed_off"], 2, "{cert}");
    assert_eq!(cert["complete"], false, "{cert}");
    assert_eq!(cert["made_by"], "alice");
    let csv = cert["csv"].as_str().unwrap();
    assert_eq!(csv.lines().count(), 4, "{csv}");
    assert!(csv.contains(",deidentified,deidentified,alice,"), "{csv}");
    let log = call(&t, at, "audit_log", json!({"project": p}));
    assert!(log.to_string().contains("phi_certificate"), "{log}");

    // A file changed after it was checked: the certificate, verifying,
    // says so, and the set is not complete.
    let report_of = |id: &str| {
        let s = pollster::block_on(ProjectStore::get_slide(&alice, &p, &id.to_owned())).unwrap();
        s.metadata
            .iter()
            .find(|kv| kv.key == "PHI report")
            .map(|kv| kv.value.clone())
            .unwrap()
    };
    let real = patina_phi::fingerprint(std::path::Path::new(&paths[1]));
    let mut r1: Value = serde_json::from_str(&report_of(&ids[1])).unwrap();
    r1["file"] = serde_json::to_value(&real).unwrap();
    pollster::block_on(alice.set_metadata(
        &p,
        std::slice::from_ref(&ids[1]),
        "phi",
        &[("PHI report".to_owned(), r1.to_string())],
    ))
    .unwrap();
    let cert = ok(&call(
        &t,
        at,
        "phi_certificate",
        json!({"project": p, "verify": true}),
    ))
    .clone();
    assert_eq!(cert["files_changed"], 0, "{cert}");
    std::fs::write(std::path::Path::new(&paths[1]).join(".zattrs"), b"{}").unwrap();
    let cert = ok(&call(
        &t,
        at,
        "phi_certificate",
        json!({"project": p, "verify": true}),
    ))
    .clone();
    assert_eq!(cert["files_changed"], 1, "{cert}");
    let row = cert["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["slide_id"] == ids[1].as_str())
        .unwrap();
    assert_eq!(row["file_changed"], "its size changed", "{row}");
}

/// The record of a PHI review changes only through the review itself: the
/// general key-value calls can't write, change or remove who signed what.
#[test]
fn sign_off_records_change_only_through_the_review() {
    use patina_core::project::ProjectStore;
    use patina_core::review_sheet::{Answer, Verdict, answers_pair};
    let files = tempfile::tempdir().unwrap();
    let root = files.path().to_path_buf();
    let paths = ["S1.ome.zarr", "S2.ome.zarr"].map(|n| tiny_zarr(&root, n));
    let t = start(move |d| Config {
        data_dir: d.to_path_buf(),
        name: "Test".into(),
        slide_roots: vec![root],
        phi: patina_server::phi::PhiConfig {
            check_on_add: false,
            ..Default::default()
        },
        ..Config::default()
    });
    let opts = ConnectOptions::default();
    let admin = ServerStore::login(&t.url, "admin", PASSWORD, &opts).unwrap();
    let g = admin
        .create_group("lab", PermissionLevel::ReadAnnotate)
        .unwrap();
    let [alice, sam] = ["alice", "sam"].map(|who| {
        admin.create_user(who, PASSWORD, false).unwrap();
        admin.set_member(g.id, who, GroupRole::Member).unwrap();
        ServerStore::login(&t.url, who, PASSWORD, &opts).unwrap()
    });
    let made = call(
        &t,
        alice.token(),
        "create_project",
        json!({"name": "PHI", "group": "lab"}),
    );
    let p = ok(&made)["id"].as_str().unwrap().to_owned();
    let slides = paths.map(|path| json!({"path": path}));
    let r = call(
        &t,
        alice.token(),
        "register_slides",
        json!({"project": p, "slides": slides, "tags": ["needs-review"]}),
    );
    let [signed, open] = [0, 1].map(|i| ok(&r)["slides"][i]["id"].as_str().unwrap().to_owned());
    let place = "zarr/.zattrs/omero/name";
    let key = format!("field:{place}");
    let report = json!({
        "checked_at": "2026-12-14T10:00:00Z",
        "findings": [{"location": place, "kind": "unclassified", "severity": "low", "excerpt": "S1"}],
        "regions": []
    });
    let set = |who: &ServerStore, id: &String, source: &str, pairs: &[(&str, &str)]| {
        let pairs: Vec<(String, String)> = pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        pollster::block_on(who.set_metadata(&p, std::slice::from_ref(id), source, &pairs))
    };
    let kept = |id: &String| {
        let mut m = pollster::block_on(sam.get_slide(&p, id)).unwrap().metadata;
        m.retain(|kv| kv.source == "review");
        m.sort_by(|a, b| a.key.cmp(&b.key));
        m.into_iter()
            .map(|kv| (kv.key, kv.value))
            .collect::<Vec<_>>()
    };
    for id in [&signed, &open] {
        set(&alice, id, "phi", &[("PHI report", &report.to_string())]).unwrap();
    }

    // The desktop app's way: the server writes the answer, for its person.
    let answered = pollster::block_on(alice.answer_phi(&p, &signed, &key, Some(Answer::Keep)));
    assert!(answered.unwrap(), "a server keeps answers itself");
    pollster::block_on(alice.sign_off_phi(&p, &signed, None)).unwrap();
    let before = kept(&signed);
    assert!(before.contains(&("review.by".to_owned(), "alice".to_owned())));

    // Nobody changes the record from outside, not even the project's owner.
    let strip = [(key.clone(), Answer::Strip)].into();
    let forged = answers_pair(&strip);
    let mut accepted = Vec::new();
    for who in [&sam, &alice] {
        for (k, v) in [
            ("review.outcome", "deidentified"),
            ("review.by", "alice"),
            ("review.by", "sam"),
            ("review.at", "2020-01-01T00:00:00Z"),
            ("review.decision", "clear"),
            ("review.second_check", "confirmed"),
            ("review.second_by", "alice"),
            ("review.copy_profile", "patina-basic-1"),
            ("review.case_approval", "C-1"),
            ("review.withdrawn", "[]"),
            ("Review.Outcome", "contains_phi"),
            ("review.not_known_yet", "x"),
            forged_pair(&forged),
        ] {
            match set(who, &signed, "review", &[("review.note", "n"), (k, v)]) {
                Ok(()) => accepted.push((who.login_name().to_owned(), "set", k)),
                Err(e) => assert!(e.to_string().contains("PHI review"), "{k}: {e}"),
            }
        }
        for source in [None, Some("review")] {
            for k in ["review.outcome", "review.by", "review.items"] {
                let ids = std::slice::from_ref(&signed);
                let keys = [k.to_owned()];
                let gone = who.remove_metadata(&p, ids, source, &keys);
                if pollster::block_on(gone).is_ok() {
                    accepted.push((who.login_name().to_owned(), "remove", k));
                }
            }
        }
        assert_eq!(accepted, []);
        let rows = [(signed.clone(), vec![])];
        assert!(pollster::block_on(who.replace_metadata_source(&p, "review", &rows)).is_err());
    }
    assert_eq!(kept(&signed), before);

    // Nor makes one up on a slide nobody signed off, or in another's name.
    for (k, v) in [
        ("review.outcome", "deidentified"),
        ("review.second_check", "confirmed"),
        ("review.by", "alice"),
    ] {
        assert!(set(&sam, &open, "review", &[(k, v)]).is_err(), "{k}");
    }
    assert_eq!(kept(&open), []);

    // What the app keeps this way still works: notes, and a queue decision
    // under one's own name while the slide is not signed off.
    set(&sam, &signed, "review", &[("review.note", "look again")]).unwrap();
    let mine = [("review.decision", "unsure"), ("review.by", "sam")];
    set(&sam, &open, "review", &mine).unwrap();
    // One signed-off slide in the list refuses the whole call.
    let both = [open.clone(), signed.clone()];
    let mine = mine.map(|(k, v)| (k.to_owned(), v.to_owned()));
    assert!(pollster::block_on(sam.set_metadata(&p, &both, "review", &mine)).is_err());

    // An agent answers nothing and signs nothing off, whatever the call.
    let agent = |path: &str, body: Value| -> u16 {
        let a: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .build()
            .into();
        let req = ureq::http::Request::builder()
            .method("POST")
            .uri(format!("{}/api/v1/projects/{p}/{path}", t.url))
            .header("authorization", format!("Bearer {}", sam.token()))
            .header("content-type", "application/json")
            .header("x-patina-agent", "1")
            .body(body.to_string())
            .unwrap();
        a.run(req).unwrap().status().as_u16()
    };
    let items = json!({"slides": [open], "source": "review", "pairs": [forged]});
    assert_eq!(agent("metadata/set", items), 400);
    let body = json!({"slide": open, "key": key, "answer": "keep"});
    assert_eq!(agent("review/answer", body), 403);
    assert_eq!(agent("review/sign-off", json!({"slide": open})), 403);
    let body = json!({"slide": signed, "verdict": "confirm"});
    assert_eq!(agent("review/second-check", body), 403);
    let body = json!({"slide": signed, "reason": "x"});
    assert_eq!(agent("review/withdraw", body), 403);

    // A queue decision can't put another name on a signed-off slide.
    let r = call(
        &t,
        sam.token(),
        "review_decide",
        json!({"project": p, "slide": signed, "decision": "clear"}),
    );
    assert_eq!(r["isError"], true, "{r}");

    // #773: a question that came up since waits for its answer first.
    let mut two: Value = report.clone();
    let place2 = "zarr/.zattrs/omero/rdefs";
    two["findings"].as_array_mut().unwrap().push(
        json!({"location": place2, "kind": "unclassified", "severity": "low", "excerpt": "S2"}),
    );
    set(&alice, &signed, "phi", &[("PHI report", &two.to_string())]).unwrap();
    let early = sam.second_check_phi(&p, &signed, Verdict::Confirm, None);
    let why = pollster::block_on(early).unwrap_err().to_string();
    assert!(why.contains("1 question still needs an answer"), "{why}");
    let key2 = format!("field:{place2}");
    pollster::block_on(sam.answer_phi(&p, &signed, &key2, Some(Answer::Keep))).unwrap();

    // The review itself goes on: a second person confirms.
    let done = sam.second_check_phi(&p, &signed, Verdict::Confirm, None);
    pollster::block_on(done).unwrap();
    assert!(kept(&signed).contains(&("review.second_by".to_owned(), "sam".to_owned())));
    assert!(kept(&signed).contains(&("review.by".to_owned(), "alice".to_owned())));

    // #1113: withdrawing it takes the right to sign off, a sign-off and a
    // reason; the record and the log keep both steps.
    admin.create_user("eve", PASSWORD, false).unwrap();
    let eve = ServerStore::login(&t.url, "eve", PASSWORD, &opts).unwrap();
    let withdraw = |who: &ServerStore, id: &String, reason: &str| {
        pollster::block_on(who.withdraw_phi(&p, id, reason))
    };
    assert!(withdraw(&eve, &signed, "x").is_err());
    let why = withdraw(&sam, &signed, " ").unwrap_err().to_string();
    assert!(why.contains("say why"), "{why}");
    let why = withdraw(&sam, &open, "x").unwrap_err().to_string();
    assert!(why.contains("not signed off"), "{why}");
    let phi = withdraw(&sam, &signed, "Wrong slide").unwrap();
    assert_eq!(phi.as_deref(), Some("flagged"));
    let now = kept(&signed);
    assert!(
        !now.iter()
            .any(|(k, _)| k == "review.outcome" || k == "review.by")
    );
    let record = now.iter().find(|(k, _)| k == "review.withdrawn").unwrap();
    let record: Value = serde_json::from_str(&record.1).unwrap();
    assert_eq!(record[0]["signed_by"], "alice", "{record}");
    assert_eq!(record[0]["confirmed_by"], "sam", "{record}");
    assert_eq!(record[0]["by"], "sam", "{record}");
    assert_eq!(record[0]["reason"], "Wrong slide", "{record}");
    let gone = [("review.withdrawn", "[]")];
    assert!(set(&alice, &signed, "review", &gone).is_err());
    let log = call(&t, alice.token(), "audit_log", json!({"project": p})).to_string();
    assert!(log.contains("review_withdraw"), "{log}");
}

fn forged_pair(p: &(String, String)) -> (&str, &str) {
    (&p.0, &p.1)
}
