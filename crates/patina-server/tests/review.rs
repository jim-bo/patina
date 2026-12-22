//! Review queues over remote MCP: an agent starts a queue, imports a
//! detector's candidate boxes, records decisions and exports them, with the
//! same permission checks, annotation history and audit log as every other
//! change, and the same `review.*` pairs the desktop viewer's review panel
//! reads.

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
    server
        .db
        .create_user("admin", "Admin", Some(&hash), true)
        .unwrap();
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

fn err(r: &Value) -> String {
    assert_eq!(r["isError"], true, "{r}");
    r["content"][0]["text"].as_str().unwrap().to_owned()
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

fn boxed(x: f64, class: Option<&str>) -> Value {
    let mut f = json!({
        "type": "Feature",
        "geometry": {"type": "Polygon", "coordinates": [[[x, 1.0], [x + 5.0, 1.0], [x + 5.0, 6.0], [x, 6.0], [x, 1.0]]]},
        "properties": {"objectType": "annotation"}
    });
    if let Some(c) = class {
        f["properties"]["classification"] = json!({"name": c});
    }
    f
}

fn classes(t: &T, token: &str, p: &str, s: &str) -> (Vec<String>, u64, Value) {
    let r = call(
        t,
        token,
        "get_annotations",
        json!({"project": p, "slide": s}),
    );
    let set = ok(&r).clone();
    let names = set["features"]["features"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| {
            f["properties"]["classification"]["name"]
                .as_str()
                .unwrap_or("")
                .to_owned()
        })
        .collect();
    (
        names,
        set["revision"].as_u64().unwrap(),
        set["features"].clone(),
    )
}

#[test]
fn an_agent_works_through_a_review_queue() {
    let files = tempfile::tempdir().unwrap();
    let root = files.path().to_path_buf();
    let paths: Vec<String> = [
        "C1-A1.ome.zarr",
        "C2-B1.ome.zarr",
        "C3-C1.ome.zarr",
        "other.ome.zarr",
    ]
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
    for u in ["alice", "bob", "carol"] {
        admin.create_user(u, PASSWORD, false).unwrap();
    }
    let g = admin
        .create_group("lab", PermissionLevel::ReadAnnotate)
        .unwrap();
    admin.set_member(g.id, "alice", GroupRole::Member).unwrap();
    admin.set_member(g.id, "bob", GroupRole::Member).unwrap();
    let alice = ServerStore::login(&t.url, "alice", PASSWORD, &opts).unwrap();
    let bob = ServerStore::login(&t.url, "bob", PASSWORD, &opts).unwrap();
    let carol = ServerStore::login(&t.url, "carol", PASSWORD, &opts).unwrap();
    let (at, bt, ct) = (alice.token(), bob.token(), carol.token());

    // The review tools are listed, and the instructions say which MCP this is.
    let init = mcp(
        &t,
        at,
        json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {}}),
    );
    let instructions = init["result"]["instructions"].as_str().unwrap();
    assert!(instructions.contains("review_start"), "{instructions}");
    assert!(instructions.contains("patina --mcp"), "{instructions}");

    // alice sets up the project: three slides queued, one not.
    let p = ok(&call(
        &t,
        at,
        "create_project",
        json!({"name": "Writing review", "group": "lab"}),
    ))["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let queued: Vec<Value> = paths[..3].iter().map(|p| json!({"path": p})).collect();
    let r = call(
        &t,
        at,
        "register_slides",
        json!({"project": p, "slides": queued, "tags": ["needs-review"]}),
    );
    let ids: Vec<String> = ok(&r)["slides"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["id"].as_str().unwrap().to_owned())
        .collect();
    ok(&call(
        &t,
        at,
        "register_slides",
        json!({"project": p, "slides": [{"path": paths[3]}]}),
    ));

    // Before it starts, the queue is the tagged slides by name, unordered.
    let st = ok(&call(&t, at, "review_status", json!({"project": p}))).clone();
    assert_eq!(st["total"], 3, "{st}");
    assert_eq!(st["slides"][0]["ordered"], false);
    // bob may annotate but the queue order is fixed by whoever starts it.
    let st = ok(&call(&t, bt, "review_start", json!({"project": p}))).clone();
    assert_eq!(st["decided"], 0);
    assert_eq!(st["remaining"], 3);
    assert_eq!(st["next"]["name"], "C1-A1.ome.zarr", "{st}");
    let order: Vec<&str> = st["slides"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["id"].as_str().unwrap())
        .collect();
    assert_eq!(order, ids.iter().map(String::as_str).collect::<Vec<_>>());
    assert!(
        st["slides"]
            .as_array()
            .unwrap()
            .iter()
            .all(|s| s["ordered"] == true)
    );
    // An unknown tag has nothing to start.
    let e = err(&call(
        &t,
        at,
        "review_start",
        json!({"project": p, "tag": "nothing"}),
    ));
    assert!(e.contains("no slides"), "{e}");

    // alice imports a detector's boxes: by id and by name, plus a slide
    // that is not in the queue, which fails alone.
    let r = call(
        &t,
        at,
        "review_import_candidates",
        json!({"project": p, "slides": {
            ids[0].clone(): {"type": "FeatureCollection", "features": [boxed(1.0, None), boxed(10.0, None)]},
            "C2-B1.ome.zarr": [boxed(2.0, None)],
            "other.ome.zarr": [boxed(3.0, None)],
        }}),
    );
    let out = ok(&r).clone();
    assert_eq!(out["slides"], 2, "{out}");
    assert_eq!(out["candidates"], 3, "{out}");
    let failed: Vec<&Value> = out["results"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|x| x["error"].is_string())
        .collect();
    assert_eq!(failed.len(), 1, "{out}");
    assert_eq!(failed[0]["slide"], "other.ome.zarr");
    let (names, rev, fc) = classes(&t, at, &p, &ids[0]);
    assert_eq!(names, ["Candidate", "Candidate"]);

    // alice turns one box into a Redact region; importing again replaces
    // only the boxes that are still candidates.
    let mut fc = fc;
    fc["features"][0]["properties"]["classification"] = json!({"name": "Redact"});
    ok(&call(
        &t,
        at,
        "save_annotations",
        json!({"project": p, "slide": ids[0], "features": fc, "base_revision": rev}),
    ));
    let r = call(
        &t,
        at,
        "review_import_candidates",
        json!({"project": p, "slides": {ids[0].clone(): [boxed(20.0, None)]}}),
    );
    assert_eq!(ok(&r)["slides"], 1, "{r}");
    let (names, _, _) = classes(&t, at, &p, &ids[0]);
    assert_eq!(names, ["Redact", "Candidate"]);
    // bob may not replace alice's candidate boxes: they are hers.
    let r = call(
        &t,
        bt,
        "review_import_candidates",
        json!({"project": p, "slides": {ids[0].clone(): [boxed(30.0, None)]}}),
    );
    let res = &ok(&r)["results"][0];
    assert!(res["error"].as_str().unwrap().contains("alice"), "{r}");

    // bob records decisions; each answer moves the next undecided slide on.
    let st = ok(&call(
        &t,
        bt,
        "review_decide",
        json!({"project": p, "slide": ids[0], "decision": "text", "note": "name, top left"}),
    ))
    .clone();
    assert_eq!(st["decided"], 1);
    assert_eq!(st["counts"]["text"], 1);
    assert_eq!(st["next"]["id"], ids[1].as_str());
    assert_eq!(st["decided_slide"]["decision"], "text");
    // The reply is about this decision, not the whole queue again.
    assert!(st.get("slides").is_none(), "{st}");
    let st = ok(&call(&t, at, "review_status", json!({"project": p}))).clone();
    assert_eq!(st["slides"][0]["decided_by"], "bob");
    assert_eq!(st["slides"][0]["note"], "name, top left");
    ok(&call(
        &t,
        bt,
        "review_decide",
        json!({"project": p, "slide": "C2-B1.ome.zarr", "decision": "pen-mark"}),
    ));
    // Deciding again replaces the answer, and a note does not outlive it.
    let st = ok(&call(
        &t,
        at,
        "review_decide",
        json!({"project": p, "slide": ids[0], "decision": "unsure"}),
    ))
    .clone();
    assert_eq!(st["next"]["id"], ids[2].as_str());
    let st = ok(&call(&t, at, "review_status", json!({"project": p}))).clone();
    assert_eq!(st["slides"][0]["decision"], "unsure");
    assert!(st["slides"][0]["note"].is_null(), "{st}");
    assert_eq!(st["slides"][0]["decided_by"], "alice");
    assert_eq!(st["next"]["id"], ids[2].as_str());
    // Wrong answers and slides outside the queue are refused.
    let e = err(&call(
        &t,
        bt,
        "review_decide",
        json!({"project": p, "slide": ids[2], "decision": "maybe"}),
    ));
    assert!(e.contains("pen-mark"), "{e}");
    let e = err(&call(
        &t,
        bt,
        "review_decide",
        json!({"project": p, "slide": "other.ome.zarr", "decision": "clear"}),
    ));
    assert!(e.contains("needs-review"), "{e}");
    ok(&call(
        &t,
        bt,
        "review_decide",
        json!({"project": p, "slide": ids[2], "decision": "clear"}),
    ));
    let st = ok(&call(&t, at, "review_status", json!({"project": p}))).clone();
    assert_eq!(st["remaining"], 0);
    assert!(st["next"].is_null(), "{st}");

    // Decisions are the desktop review's pairs, under the source `review`.
    let slide = pollster::block_on(patina_core::project::ProjectStore::get_slide(
        &alice, &p, &ids[1],
    ))
    .unwrap();
    assert!(
        slide.metadata.iter().any(|kv| kv.source == "review"
            && kv.key == "review.decision"
            && kv.value == "pen-mark"),
        "{slide:?}"
    );

    // A long queue comes in pages; the counts are the whole queue's.
    let page = ok(&call(
        &t,
        at,
        "review_status",
        json!({"project": p, "limit": 1, "offset": 1}),
    ))
    .clone();
    assert_eq!(page["total"], 3);
    assert_eq!(page["slides"].as_array().unwrap().len(), 1);
    assert_eq!(page["slides"][0]["position"], 2);
    assert_eq!(page["page"]["next_offset"], 2, "{page}");

    // Starting again resumes: the order stays.
    let again = ok(&call(&t, at, "review_start", json!({"project": p}))).clone();
    assert_eq!(again["slides"][0]["id"], ids[0].as_str());
    assert_eq!(again["decided"], 3);

    // The export: CSV in queue order, and the Redact region named by slide.
    let ex = ok(&call(&t, at, "review_export", json!({"project": p}))).clone();
    assert_eq!(ex["slides"], 3);
    let csv = ex["csv"].as_str().unwrap();
    let rows: Vec<&str> = csv.lines().collect();
    assert!(
        rows[0].starts_with("order,slide_id,slide,uri,decision"),
        "{csv}"
    );
    assert!(
        rows[1].contains(&ids[0]) && rows[1].contains(",unsure,"),
        "{csv}"
    );
    assert!(
        rows[2].contains(",pen-mark,") && rows[2].contains("bob"),
        "{csv}"
    );
    assert!(
        !csv.contains(root.to_str().unwrap()),
        "file paths stay private: {csv}"
    );
    let red = ex["redactions"]["features"].as_array().unwrap();
    assert_eq!(red.len(), 1, "{ex}");
    assert_eq!(red[0]["properties"]["slide_id"], ids[0].as_str());

    // carol is not in the group: there is no such project for her.
    let e = err(&call(&t, ct, "review_status", json!({"project": p})));
    assert!(e.contains("not found") || e.contains("project"), "{e}");

    // Every change is in the audit log.
    let r = call(&t, at, "audit_log", json!({"project": p}));
    let log = r["content"][0]["text"].as_str().unwrap();
    for a in ["review_start", "review_candidates", "review_decide"] {
        assert!(log.contains(a), "{a} missing from {log}");
    }
}
