//! Figures on a server, over `/mcp` as Claude Desktop would build one: an
//! agent starts a figure in a project, adds an H&E overview, a magnified
//! inset and a multiplex panel with two of its channels, reads the issues
//! and the draft legend, looks at a preview, and exports PNG, TIFF and
//! SVG. The files are decoded and checked: size at the journal width and
//! dpi, the tissue, the yellow inset box. Then the permission rules: a
//! group member can read but not change someone else's figure, a person
//! outside the group sees nothing, a stale revision is a conflict, and a
//! panel can only show a slide of its own project.

use std::sync::Arc;

use base64::Engine;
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

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .build()
        .into()
}

fn mcp(t: &T, token: &str, body: Value) -> Value {
    let req = ureq::http::Request::builder()
        .method("POST")
        .uri(format!("{}/mcp", t.url))
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/json")
        .body(body.to_string())
        .unwrap();
    let mut resp = agent().run(req).unwrap();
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

fn decode(b64: &str) -> Vec<u8> {
    base64::engine::general_purpose::STANDARD
        .decode(b64)
        .unwrap()
}

fn png(bytes: &[u8]) -> image::RgbaImage {
    image::load_from_memory_with_format(bytes, image::ImageFormat::Png)
        .unwrap()
        .into_rgba8()
}

fn near(a: [u8; 3], b: [u8; 3], tol: i32) -> bool {
    a.iter()
        .zip(b)
        .all(|(x, y)| (i32::from(*x) - i32::from(y)).abs() <= tol)
}

const TISSUE: [u8; 3] = [222, 150, 190];
const YELLOW: [u8; 3] = [255, 221, 0];

#[test]
fn an_agent_builds_and_exports_a_figure_from_project_slides() {
    let files = tempfile::tempdir().unwrap();
    let root = files.path().to_path_buf();
    // A pink disc of tissue 700 px across on 2048 px of 0.5 µm glass.
    let he = root.join("tonsil.svs.tif");
    patina_phi::synth::tissue_slide(&he, 2048, 700.0, false, 0.5).unwrap();
    // A three-channel multiplex slide of 1 µm pixels.
    let mx = root.join("mif.ome.tif");
    let n = 512usize;
    let ramp: Vec<u8> = (0..n * n).map(|i| (i % n) as u8 / 2).collect();
    let flat = vec![200u8; n * n];
    patina_phi::synth::multiplex_ome_tiff(
        &mx,
        n as u32,
        n as u32,
        &[
            ("DAPI", flat.clone()),
            ("CD8", ramp.clone()),
            ("PanCK", ramp),
        ],
        1.0,
    )
    .unwrap();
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
    let at = alice.token();

    // The tools are listed, and say what they do.
    let tools = mcp(
        &t,
        at,
        json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}),
    );
    let names: Vec<&str> = tools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    for n in [
        "list_figures",
        "create_figure",
        "get_figure",
        "set_figure",
        "add_figure_panel",
        "update_figure_panel",
        "remove_figure_panel",
        "preview_figure",
        "export_figure",
        "delete_figure",
    ] {
        assert!(names.contains(&n), "{n} missing from {names:?}");
    }

    let project = |name: &str| {
        ok(&call(
            &t,
            at,
            "create_project",
            json!({"name": name, "group": "lab"}),
        ))["id"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let p = project("Tonsil study");
    let r = call(
        &t,
        at,
        "register_slides",
        json!({"project": p, "slides": [
            {"path": he.to_string_lossy(), "case": "T1"},
            {"path": mx.to_string_lossy(), "case": "T1"},
        ]}),
    );
    let ids: Vec<String> = ok(&r)["slides"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["id"].as_str().unwrap().to_owned())
        .collect();
    let (he_id, mx_id) = (ids[0].clone(), ids[1].clone());

    // Start a figure at Nature's double-column width.
    let f = ok(&call(
        &t,
        at,
        "create_figure",
        json!({"project": p, "name": "Figure 2", "preset": "double", "columns": 2}),
    ))
    .clone();
    assert_eq!(f["width_mm"], 183.0);
    assert_eq!(f["revision"], 1);
    let fid = f["id"].as_str().unwrap().to_owned();
    let fig = |extra: Value| {
        let mut a = json!({"project": p, "figure": fid});
        a.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        a
    };
    assert!(
        err(&call(
            &t,
            at,
            "create_figure",
            json!({"project": p, "preset": "huge"})
        ))
        .contains("preset is one of")
    );

    // The overview: the middle of the slide.
    let f = ok(&call(
        &t,
        at,
        "add_figure_panel",
        fig(json!({"slide": he_id, "region": [324, 324, 1400, 1400], "caption": "H&E, tonsil"})),
    ))
    .clone();
    assert_eq!(f["panels"][0]["letter"], "a");
    assert_eq!(f["panels"][0]["kind"], "brightfield");
    // Panels never carry the server's file paths.
    assert_eq!(
        f["figure"]["panels"][0]["slide"]["uri"],
        format!("slide:{he_id}")
    );
    assert_eq!(f["figure"]["panels"][0]["slide"]["microns_per_pixel"], 0.5);
    // Its issues say when the slide may show who the patient is.
    let phi = |f: &Value| -> Vec<Value> {
        let all = f["issues"].as_array().unwrap().iter();
        let about_phi = |c: &&Value| c.as_str().unwrap().contains("phi");
        all.map(|i| &i["code"]).filter(about_phi).cloned().collect()
    };
    ok(&call(
        &t,
        at,
        "set_phi",
        json!({"project": p, "slides": [he_id], "state": "contains_phi", "reason": "name on the label"}),
    ));
    let g = ok(&call(&t, at, "get_figure", fig(json!({})))).clone();
    assert_eq!(phi(&g), ["contains-phi"], "{g}");
    // An inset magnifying part of it, framed in yellow.
    let f = ok(&call(
        &t,
        at,
        "add_figure_panel",
        fig(json!({"inset_of": "a", "region": [924, 924, 200, 200], "caption": "Germinal centre", "color": "yellow"})),
    ))
    .clone();
    assert_eq!(f["panels"][1]["inset_of"], "p1");
    assert!(
        err(&call(
            &t,
            at,
            "add_figure_panel",
            fig(json!({"inset_of": "a"}))
        ))
        .contains("region")
    );
    // The multiplex slide with two of its three channels.
    let f = ok(&call(
        &t,
        at,
        "add_figure_panel",
        fig(json!({"slide": mx_id, "channels": ["DAPI", "PanCK"], "caption": "DAPI and PanCK"})),
    ))
    .clone();
    assert_eq!(f["panels"][2]["kind"], "channels");
    assert_eq!(f["panels"][2]["channels"], json!(["DAPI", "PanCK"]));
    assert_eq!(f["revision"], 4);
    assert!(
        err(&call(
            &t,
            at,
            "add_figure_panel",
            fig(json!({"slide": mx_id, "channels": ["CD3"]}))
        ))
        .contains("no channel")
    );

    // The figure, its issues and its draft legend.
    let g1 = ok(&call(&t, at, "get_figure", fig(json!({})))).clone();
    assert_eq!(g1["panels"].as_array().unwrap().len(), 3);
    let legend = g1["legend"].as_str().unwrap();
    assert!(legend.starts_with("Figure 2."), "{legend}");
    assert!(legend.contains("(b) Germinal centre"), "{legend}");
    assert!(legend.contains("yellow box in (a)"), "{legend}");
    assert!(g1["methods"].as_str().unwrap().contains("µm"), "{g1}");

    // A caption missing is an issue; adding one clears it.
    let f = ok(&call(
        &t,
        at,
        "update_figure_panel",
        fig(json!({"panel": "c", "caption": "", "base_revision": 4})),
    ))
    .clone();
    let codes = |f: &Value| -> Vec<String> {
        f["issues"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["code"].as_str().unwrap().to_owned())
            .collect()
    };
    assert!(codes(&f).contains(&"no-caption".to_owned()), "{f}");
    // A change from a stale revision is refused, never merged.
    let e = call(
        &t,
        at,
        "update_figure_panel",
        fig(json!({"panel": "c", "caption": "x", "base_revision": 4})),
    );
    assert!(err(&e).contains("changed since revision 4"), "{e}");
    let f = ok(&call(
        &t,
        at,
        "update_figure_panel",
        fig(json!({"panel": "c", "caption": "DAPI (blue) and PanCK", "mark": {"arrow": [100, 100, 256, 256]}})),
    ))
    .clone();
    assert!(!codes(&f).contains(&"no-caption".to_owned()), "{f}");
    assert_eq!(f["panels"][2]["marks"], 1);

    // A small preview to look at.
    let r = call(&t, at, "preview_figure", fig(json!({})));
    assert!(r["isError"].is_null(), "{r}");
    assert_eq!(r["content"][0]["type"], "image");
    let prev = png(&decode(r["content"][0]["data"].as_str().unwrap()));
    // 183 mm at 96 dpi.
    assert!((690..=693).contains(&prev.width()), "{}", prev.width());

    // By default an export is a record with a download link, not the
    // file: print files are megabytes (N52).
    let r = call(
        &t,
        at,
        "export_figure",
        fig(json!({"format": "png", "dpi": 150})),
    );
    let rec = ok(&r).clone();
    assert_eq!(r["content"].as_array().unwrap().len(), 1, "{r}");
    assert_eq!(rec["file"], "figure-2.png");
    assert!(rec["bytes"].as_u64().unwrap() > 1000, "{rec}");
    let link = rec["download"].as_str().unwrap().to_owned();
    assert!(
        link.starts_with("http") && link.ends_with("/export?format=png&dpi=150"),
        "{link}"
    );
    let mut resp = agent()
        .get(&link)
        .header("authorization", format!("Bearer {at}"))
        .call()
        .unwrap();
    let body = resp.body_mut().read_to_vec().unwrap();
    assert_eq!(body.len() as u64, rec["bytes"].as_u64().unwrap());
    assert!(body.starts_with(b"\x89PNG"));

    // PNG at 150 dpi, inline: an image, with the record beside it.
    let r = call(
        &t,
        at,
        "export_figure",
        fig(json!({"format": "png", "dpi": 150, "inline": true})),
    );
    let rec = ok(&r).clone();
    assert_eq!(rec["dpi"], 150.0);
    assert_eq!(rec["file"], "figure-2.png");
    assert!(rec.get("file_base64").is_none());
    assert!(
        rec["legend"].as_str().unwrap().contains("Scale bar"),
        "{rec}"
    );
    assert!(
        rec["methods"]
            .as_str()
            .unwrap()
            .contains("region x 324, y 324"),
        "{rec}"
    );
    let up: Vec<&Value> = rec["issues"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|i| i["code"] == "upsampled")
        .collect();
    assert!(
        up.iter()
            .all(|i| i["message"].as_str().unwrap().contains("150 dpi")),
        "{up:?}"
    );
    assert_eq!(r["content"][1]["type"], "image");
    let img = png(&decode(r["content"][1]["data"].as_str().unwrap()));
    assert_eq!(img.width(), rec["width_px"].as_u64().unwrap() as u32);
    assert!((1079..=1082).contains(&img.width()), "{}", img.width());
    // Tissue in panel a, and the yellow box of the inset on it.
    let a = &rec["panels"][0]["rect"];
    let (x, y, w, h) = (
        a[0].as_u64().unwrap() as u32,
        a[1].as_u64().unwrap() as u32,
        a[2].as_u64().unwrap() as u32,
        a[3].as_u64().unwrap() as u32,
    );
    let px = |x: u32, y: u32| {
        let p = img.get_pixel(x, y).0;
        [p[0], p[1], p[2]]
    };
    assert!(
        near(px(x + w / 2 - w / 8, y + h / 2 + h / 8), TISSUE, 12),
        "{:?}",
        px(x + w / 2, y + h / 2)
    );
    let yellow = (x..x + w)
        .flat_map(|xx| (y..y + h).map(move |yy| (xx, yy)))
        .filter(|&(xx, yy)| near(px(xx, yy), YELLOW, 30))
        .count();
    assert!(yellow > 50, "no inset box: {yellow} yellow pixels");
    // The multiplex panel, with no display saved, is ranged like the
    // viewer's Auto, not over the whole pixel type: the PanCK ramp (0 to
    // 127 of 255) would show at half brightness, and 16-bit channels
    // nearly black (N51). A flat channel keeps the full range.
    let methods = rec["methods"].as_str().unwrap();
    assert!(methods.contains("PanCK red display range"), "{methods}");
    assert!(
        !methods.contains("PanCK red display range 0-255"),
        "{methods}"
    );
    assert!(
        methods.contains("DAPI blue display range 0-255"),
        "{methods}"
    );

    // SVG comes back as an embedded file; colour-blindness previews are
    // raster only.
    let r = call(
        &t,
        at,
        "export_figure",
        fig(json!({"format": "svg", "dpi": 150, "inline": true})),
    );
    assert!(r["isError"].is_null(), "{r}");
    let res = &r["content"][1]["resource"];
    assert_eq!(res["mimeType"], "image/svg+xml");
    let svg = String::from_utf8(decode(res["blob"].as_str().unwrap())).unwrap();
    assert!(
        svg.starts_with("<?xml") || svg.starts_with("<svg"),
        "{}",
        &svg[..80]
    );
    assert!(svg.contains("width=\"183.00mm\""), "{}", &svg[..300]);
    assert!(
        err(&call(
            &t,
            at,
            "export_figure",
            fig(json!({"format": "svg", "simulate": "deuteranopia"}))
        ))
        .contains("PNG or TIFF")
    );
    // A file over 5 MB is not returned inline even when asked; the link is.
    let r = call(
        &t,
        at,
        "export_figure",
        fig(json!({"format": "tiff", "dpi": 600, "inline": true})),
    );
    let rec = ok(&r).clone();
    assert_eq!(r["content"].as_array().unwrap().len(), 1, "{rec}");
    assert!(rec["note"].as_str().unwrap().contains("5 MB"), "{rec}");
    assert!(rec["download"].as_str().unwrap().contains("format=tiff"));
    // An export too big for the server is refused before anything is read.
    assert!(err(&call(&t, at, "export_figure", fig(json!({"dpi": 1200})))).contains("lower dpi"));

    // People download the TIFF from the export route, with its resolution.
    let mut resp = agent()
        .get(format!(
            "{}/api/v1/projects/{p}/figures/{fid}/export?format=tiff&dpi=150",
            t.url
        ))
        .header("authorization", format!("Bearer {at}"))
        .call()
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    assert_eq!(
        resp.headers()["content-disposition"],
        "attachment; filename=\"figure-2.tif\""
    );
    let tiff = resp.body_mut().read_to_vec().unwrap();
    assert!(tiff.starts_with(b"II*\0") || tiff.starts_with(b"MM\0*"));

    // Bob, in the same group, reads the figure but may not change it.
    let b = bob.token();
    assert_eq!(
        ok(&call(&t, b, "get_figure", fig(json!({}))))["owner"],
        "alice"
    );
    let e = err(&call(
        &t,
        b,
        "update_figure_panel",
        fig(json!({"panel": "a", "caption": "mine"})),
    ));
    assert!(e.contains("cannot edit other people's annotations"), "{e}");
    let e = call(&t, b, "delete_figure", fig(json!({})));
    assert_eq!(e["isError"], true, "{e}");
    // His own figure is his to change.
    let mine = ok(&call(
        &t,
        b,
        "create_figure",
        json!({"project": p, "name": "Bob's"}),
    ))["id"]
        .as_str()
        .unwrap()
        .to_owned();
    ok(&call(
        &t,
        b,
        "add_figure_panel",
        json!({"project": p, "figure": mine, "slide": he_id}),
    ));
    // Carol, outside the group, sees no project and no figures.
    let e = call(&t, carol.token(), "list_figures", json!({"project": p}));
    assert_eq!(e["isError"], true, "{e}");
    let e = err(&call(&t, carol.token(), "export_figure", fig(json!({}))));
    assert!(e.starts_with("not found: project "), "{e}");

    // A panel shows only a slide of its own project: ids are the
    // project's, and the figure is read through the project.
    let e = err(&call(
        &t,
        at,
        "add_figure_panel",
        fig(json!({"slide": "99"})),
    ));
    assert!(e.contains("99"), "{e}");
    let other = project("Other");
    let e = err(&call(
        &t,
        at,
        "get_figure",
        json!({"project": other, "figure": fid}),
    ));
    assert!(e.contains("figure"), "{e}");

    // Moving and removing panels; removing a parent frees its inset.
    let f = ok(&call(
        &t,
        at,
        "update_figure_panel",
        fig(json!({"panel": "c", "to": 1})),
    ))
    .clone();
    assert_eq!(f["panels"][0]["kind"], "channels");
    let f = ok(&call(
        &t,
        at,
        "remove_figure_panel",
        fig(json!({"panel": "p1"})),
    ))
    .clone();
    assert_eq!(f["panels"].as_array().unwrap().len(), 2);
    assert!(f["panels"][1]["inset_of"].is_null(), "{f}");

    let list = ok(&call(&t, at, "list_figures", json!({"project": p}))).clone();
    assert_eq!(list["figures"].as_array().unwrap().len(), 2);
    ok(&call(&t, at, "delete_figure", fig(json!({}))));
    let list = ok(&call(&t, at, "list_figures", json!({"project": p}))).clone();
    assert_eq!(list["figures"].as_array().unwrap().len(), 1);
    let audit = call(&t, at, "audit_log", json!({"project": p}));
    let text = audit["content"][0]["text"].as_str().unwrap();
    for a in ["figure_create", "figure_export", "figure_delete"] {
        assert!(text.contains(a), "{a} not in the audit log: {text}");
    }
}
