//! What an agent with no window needs to triage slides over MCP: any
//! region of a slide as a picture (H&E, multiplex and float images, each as
//! OME-TIFF and OME-Zarr), a record of what it looked at, and a triage
//! record the reviewer sees that approves nothing.

use std::path::Path;
use std::sync::Arc;

use base64::Engine;
use patina_core::{GroupRole, PermissionLevel};
use patina_remote::{ConnectOptions, ServerStore};
use patina_server::{Config, Server, auth};
use serde_json::{Value, json};

const PASSWORD: &str = "a good password";

struct T {
    url: String,
    server: Arc<Server>,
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
        server,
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

/// The test image's size, and its pixel size in µm.
const W: usize = 600;
const H: usize = 400;
const UM: f64 = 0.5;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    Rgb,
    U16,
    F32,
}

/// One sample of the test image. Channel 0 is bright in the left half,
/// channel 1 in the bottom half. RGB is pink with a one-pixel black line
/// every 20 rows, too thin to survive skipping pixels.
fn sample(kind: Kind, c: usize, x: usize, y: usize) -> f64 {
    let on = if c == 0 { x < W / 2 } else { y >= H / 2 };
    match kind {
        Kind::Rgb if y % 20 == 10 => 0.0,
        Kind::Rgb => [230.0, 150.0, 190.0][c],
        Kind::U16 => [100.0, 4000.0][usize::from(on)],
        // Below one, some negative, and a hole with no data.
        Kind::F32 if x == 5 && y == 5 => f64::NAN,
        Kind::F32 => [-0.25, 0.75][usize::from(on)],
    }
}

fn bytes(kind: Kind, v: f64) -> Vec<u8> {
    match kind {
        Kind::Rgb => vec![v as u8],
        Kind::U16 => (v as u16).to_le_bytes().to_vec(),
        Kind::F32 => (v as f32).to_le_bytes().to_vec(),
    }
}

fn plane(kind: Kind, c: usize) -> Vec<u8> {
    (0..H * W)
        .flat_map(|i| bytes(kind, sample(kind, c, i % W, i / W)))
        .collect()
}

/// The image as an uncompressed OME-TIFF: one page per channel, or one
/// RGB page.
fn ome_tiff(dir: &Path, kind: Kind) -> String {
    let (typ, bits, format) = match kind {
        Kind::Rgb => ("uint8", 8u32, 1u32),
        Kind::U16 => ("uint16", 16, 1),
        Kind::F32 => ("float", 32, 3),
    };
    let rgb = kind == Kind::Rgb;
    let (size_c, channels, tiffs) = if rgb {
        (
            3,
            r#"<Channel ID="Channel:0:0" SamplesPerPixel="3"/>"#.to_owned(),
            "<TiffData/>".to_owned(),
        )
    } else {
        (
            2,
            ["DAPI", "CD8"]
                .iter()
                .enumerate()
                .map(|(i, n)| {
                    format!(r#"<Channel ID="Channel:0:{i}" Name="{n}" SamplesPerPixel="1"/>"#)
                })
                .collect(),
            (0..2)
                .map(|i| format!(r#"<TiffData FirstC="{i}" IFD="{i}" PlaneCount="1"/>"#))
                .collect(),
        )
    };
    let xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><OME xmlns="http://www.openmicroscopy.org/Schemas/OME/2016-06"><Image ID="Image:0" Name="t"><Pixels ID="Pixels:0" DimensionOrder="XYCZT" Type="{typ}" SizeX="{W}" SizeY="{H}" SizeC="{size_c}" SizeZ="1" SizeT="1" PhysicalSizeX="{UM}" PhysicalSizeY="{UM}">{channels}{tiffs}</Pixels></Image></OME>"#
    );
    let pages: Vec<Vec<u8>> = if rgb {
        let p: Vec<Vec<u8>> = (0..3).map(|c| plane(kind, c)).collect();
        vec![
            (0..W * H)
                .flat_map(|i| [p[0][i], p[1][i], p[2][i]])
                .collect(),
        ]
    } else {
        (0..2).map(|c| plane(kind, c)).collect()
    };
    let mut out: Vec<u8> = b"II*\0\0\0\0\0".to_vec();
    let mut next = 4;
    for (i, px) in pages.iter().enumerate() {
        let put = |out: &mut Vec<u8>, b: &[u8]| {
            out.resize(out.len().next_multiple_of(4), 0);
            let at = out.len() as u32;
            out.extend_from_slice(b);
            at
        };
        let strip = put(&mut out, px);
        let mut tags: Vec<(u16, u16, u32, u32)> = vec![
            (256, 4, 1, W as u32),
            (257, 4, 1, H as u32),
            (258, 3, 1, bits),
            (259, 3, 1, 1),
            (262, 3, 1, if rgb { 2 } else { 1 }),
            (273, 4, 1, strip),
            (277, 3, 1, if rgb { 3 } else { 1 }),
            (278, 4, 1, H as u32),
            (279, 4, 1, px.len() as u32),
            (339, 3, 1, format),
        ];
        if rgb {
            let b = put(&mut out, &[8, 0, 8, 0, 8, 0]);
            tags[2] = (258, 3, 3, b);
            tags.pop();
        }
        if i == 0 {
            let mut x = xml.clone().into_bytes();
            x.push(0);
            let at = put(&mut out, &x);
            tags.insert(5, (270, 2, x.len() as u32, at));
        }
        let ifd = put(&mut out, &(tags.len() as u16).to_le_bytes());
        out[next..next + 4].copy_from_slice(&ifd.to_le_bytes());
        for (tag, t, n, v) in tags {
            out.extend_from_slice(&tag.to_le_bytes());
            out.extend_from_slice(&t.to_le_bytes());
            out.extend_from_slice(&n.to_le_bytes());
            out.extend_from_slice(&v.to_le_bytes());
        }
        next = out.len();
        out.extend_from_slice(&[0; 4]);
    }
    let path = dir.join(format!("{kind:?}.ome.tif"));
    std::fs::write(&path, out).unwrap();
    path.to_string_lossy().into_owned()
}

/// The same image as a one-level OME-Zarr.
fn ome_zarr(dir: &Path, kind: Kind) -> String {
    let root = dir.join(format!("{kind:?}.ome.zarr"));
    std::fs::create_dir_all(&root).unwrap();
    let (n, dtype) = match kind {
        Kind::Rgb => (3, "|u1"),
        Kind::U16 => (2, "<u2"),
        Kind::F32 => (2, "<f4"),
    };
    let names: &[&str] = if kind == Kind::Rgb {
        &["R", "G", "B"]
    } else {
        &["DAPI", "CD8"]
    };
    let model = if kind == Kind::Rgb {
        "color"
    } else {
        "greyscale"
    };
    let channels: Vec<Value> = names
        .iter()
        .map(|l| json!({"label": l, "color": "FFFFFF"}))
        .collect();
    let attrs = json!({
        "multiscales": [{
            "version": "0.4",
            "axes": [
                {"name": "c", "type": "channel"},
                {"name": "y", "type": "space", "unit": "micrometer"},
                {"name": "x", "type": "space", "unit": "micrometer"}
            ],
            "datasets": [{"path": "0", "coordinateTransformations": [{"type": "scale", "scale": [1.0, UM, UM]}]}]
        }],
        "omero": {"rdefs": {"model": model}, "channels": channels}
    });
    std::fs::write(root.join(".zattrs"), attrs.to_string()).unwrap();
    std::fs::write(root.join(".zgroup"), r#"{"zarr_format": 2}"#).unwrap();
    let zarray = json!({
        "zarr_format": 2, "shape": [n, H, W], "chunks": [1, H, W], "dtype": dtype,
        "compressor": null, "fill_value": 0, "order": "C", "filters": null, "dimension_separator": "/"
    });
    for c in 0..n {
        let d = root.join(format!("0/{c}/0"));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("0"), plane(kind, c)).unwrap();
    }
    std::fs::write(root.join("0/.zarray"), zarray.to_string()).unwrap();
    root.to_string_lossy().into_owned()
}

/// A server with alice, her project and `slides` ({path, case}) in it.
fn project(root: &Path, slides: Value) -> (T, ServerStore, String, Vec<String>) {
    let roots = vec![root.to_path_buf()];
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
    let p = ok(&call(
        &t,
        alice.token(),
        "create_project",
        json!({"name": "T", "group": "lab"}),
    ))["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let r = call(
        &t,
        alice.token(),
        "register_slides",
        json!({"project": p, "slides": slides}),
    );
    let ids = ok(&r)["slides"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["id"].as_str().unwrap().to_owned())
        .collect();
    (t, alice, p, ids)
}

/// The picture in a `get_region` reply.
fn picture(r: &Value) -> image::RgbImage {
    ok(r);
    assert_eq!(r["content"][1]["type"], "image", "{}", r["content"][0]);
    let data = r["content"][1]["data"].as_str().unwrap();
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data)
        .unwrap();
    image::load_from_memory(&bytes).unwrap().into_rgb8()
}

fn near(a: image::Rgb<u8>, b: [u8; 3], by: i32) -> bool {
    a.0.iter()
        .zip(b)
        .all(|(x, y)| (i32::from(*x) - i32::from(y)).abs() <= by)
}

#[test]
fn an_agent_sees_any_region_of_any_kind_of_slide() {
    let files = tempfile::tempdir().unwrap();
    let kinds = [Kind::Rgb, Kind::U16, Kind::F32];
    let made: Vec<(Kind, String)> = kinds
        .iter()
        .flat_map(|&k| {
            [
                (k, ome_tiff(files.path(), k)),
                (k, ome_zarr(files.path(), k)),
            ]
        })
        .collect();
    let slides: Value = made.iter().map(|(_, p)| json!({"path": p})).collect();
    let (t, alice, p, ids) = project(files.path(), slides);
    let look = |id: &str, more: Value| {
        let mut a = json!({"project": p, "slide": id, "format": "png"});
        for (k, v) in more.as_object().unwrap() {
            a[k] = v.clone();
        }
        call(&t, alice.token(), "get_region", a)
    };

    for ((kind, path), id) in made.iter().zip(&ids) {
        // The whole slide at a sixth of its size, with its scale.
        let r = look(id, json!({"max_size": 100}));
        let img = picture(&r);
        let v = ok(&r);
        assert_eq!(img.dimensions(), (100, 67), "{path}");
        assert_eq!(v["region"], json!([0.0, 0.0, 600.0, 400.0]), "{path}: {v}");
        assert_eq!(v["downsample"], 6.0, "{path}");
        assert_eq!(v["um_per_px"], 3.0, "{path}");
        assert_eq!(v["scan_um_per_px"], 0.5, "{path}");

        if *kind == Kind::Rgb {
            // Lines one pixel wide are still in the overview: averaged
            // in, not skipped.
            let col: Vec<u8> = (0..67).map(|y| img.get_pixel(50, y)[0]).collect();
            let dark = col.iter().filter(|v| **v < 215).count();
            assert!(dark >= 20, "{path}: {col:?}");
            // At full resolution: exact pixels, the size asked for.
            let r = look(id, json!({"region": [100, 5, 40, 30]}));
            let img = picture(&r);
            assert_eq!(img.dimensions(), (40, 30));
            assert_eq!(img.get_pixel(3, 0).0, [230, 150, 190], "{path}");
            assert_eq!(img.get_pixel(3, 5).0, [0, 0, 0], "{path}");
            assert_eq!(ok(&r)["um_per_px"], 0.5);
            // Channels are for multichannel slides.
            let r = look(id, json!({"channels": [0]}));
            assert_eq!(r["isError"], true);
            continue;
        }

        // One channel, in white, over a range that spans its two values.
        let (lo, hi) = if *kind == Kind::U16 {
            (100.0, 4000.0)
        } else {
            (-0.25, 0.75)
        };
        let r = look(
            id,
            json!({"max_size": 100, "channels": [{"channel": "cd8", "min": lo, "max": hi, "color": "#ffffff"}]}),
        );
        let img = picture(&r);
        assert!(
            near(*img.get_pixel(80, 60), [255; 3], 1),
            "{path}: {:?}",
            img.get_pixel(80, 60)
        );
        assert!(
            near(*img.get_pixel(20, 10), [0; 3], 1),
            "{path}: {:?}",
            img.get_pixel(20, 10)
        );
        assert_eq!(ok(&r)["channels"][0]["name"], "CD8");
        assert_eq!(ok(&r)["channels"].as_array().unwrap().len(), 1);
        // What the picture leaves out is said.
        assert_eq!(ok(&r)["channels_not_shown"], json!(["DAPI"]));
        // Two channels by index and name, each in its colour.
        let r = look(
            id,
            json!({"max_size": 100, "channels": [
                {"channel": 0, "min": lo, "max": hi, "color": "#ff0000"},
                {"channel": "CD8", "min": lo, "max": hi, "color": "#00ff00"}]}),
        );
        let img = picture(&r);
        assert_eq!(ok(&r)["channels_not_shown"], json!([]));
        assert!(near(*img.get_pixel(20, 60), [255, 255, 0], 1), "{path}");
        assert!(near(*img.get_pixel(80, 60), [0, 255, 0], 1), "{path}");
        assert!(near(*img.get_pixel(20, 10), [255, 0, 0], 1), "{path}");
        // Contrast from the region itself, and the default, show it too.
        for c in ["region", "auto", "saved"] {
            let r = look(
                id,
                json!({"max_size": 100, "contrast": c, "channels": ["CD8"]}),
            );
            let img = picture(&r);
            let sum = |p: &image::Rgb<u8>| p.0.iter().map(|v| u32::from(*v)).sum::<u32>();
            assert!(
                sum(img.get_pixel(80, 60)) > sum(img.get_pixel(20, 10)) + 200,
                "{path} {c}: {}",
                ok(&r)
            );
        }
        // Mistakes are said plainly.
        let r = look(id, json!({"channels": ["CD99"]}));
        assert!(
            r["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("DAPI, CD8"),
            "{r}"
        );
        // A raw tile is no picture: the agent is sent to get_region.
        let r = call(
            &t,
            alice.token(),
            "get_tile",
            json!({"project": p, "slide": id, "level": 0, "col": 0, "row": 0}),
        );
        assert!(
            r["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("get_region"),
            "{r}"
        );
    }

    // JPEG unless asked otherwise; a region past the edge is clipped; one
    // outside is refused.
    let r = call(
        &t,
        alice.token(),
        "get_region",
        json!({"project": p, "slide": ids[0], "region": [500, 300, 400, 400]}),
    );
    assert_eq!(r["content"][1]["mimeType"], "image/jpeg");
    assert_eq!(ok(&r)["region"], json!([500.0, 300.0, 100.0, 100.0]));
    assert_eq!(
        look(&ids[0], json!({"region": [700, 0, 10, 10]}))["isError"],
        true
    );
    // More than the most is the most, and a scan is never enlarged.
    let r = look(&ids[0], json!({"max_size": 5000}));
    assert_eq!(picture(&r).dimensions(), (600, 400));

    // An annotation, with a margin.
    let square = json!({"type": "FeatureCollection", "features": [{"type": "Feature", "id": "mark",
        "geometry": {"type": "Polygon", "coordinates": [[[200, 200], [230, 200], [230, 220], [200, 220], [200, 200]]]},
        "properties": {"objectType": "annotation"}}]});
    ok(&call(
        &t,
        alice.token(),
        "save_annotations",
        json!({"project": p, "slide": ids[0], "base_revision": 0, "features": square}),
    ));
    let r = look(&ids[0], json!({"annotation": "mark"}));
    assert_eq!(ok(&r)["region"], json!([136.0, 136.0, 158.0, 148.0]));
    assert_eq!(
        look(&ids[0], json!({"annotation": "nope"}))["isError"],
        true
    );
}

#[test]
fn what_was_looked_at_is_on_record() {
    let files = tempfile::tempdir().unwrap();
    let slides = json!([{"path": ome_tiff(files.path(), Kind::Rgb)}, {"path": ome_tiff(files.path(), Kind::U16)}]);
    let (t, alice, p, ids) = project(files.path(), slides);
    let tool = |name: &str, slide: &str, more: Value| {
        let mut a = json!({"project": p, "slide": slide});
        for (k, v) in more.as_object().unwrap() {
            a[k] = v.clone();
        }
        call(&t, alice.token(), name, a)
    };
    let v = tool("viewed_regions", &ids[0], json!({}));
    assert_eq!(ok(&v)["total"], 0);
    assert_eq!(ok(&v)["coverage"][0]["slide"], 0.0);

    // The whole slide small, then its left half closer.
    ok(&tool("get_region", &ids[0], json!({"max_size": 100})));
    ok(&tool(
        "get_region",
        &ids[0],
        json!({"region": [0, 0, 300, 400], "max_size": 200}),
    ));
    // A refused look leaves no record.
    assert_eq!(
        tool("get_region", &ids[0], json!({"region": [700, 0, 10, 10]}))["isError"],
        true
    );
    let v = tool("viewed_regions", &ids[0], json!({"um_per_px": 1.0}));
    let v = ok(&v);
    assert_eq!(v["total"], 2, "{v}");
    assert_eq!(v["views"][0]["region"], json!([0.0, 0.0, 300.0, 400.0]));
    assert_eq!(v["views"][0]["by"], "alice");
    assert_eq!(v["views"][0]["agent"], true);
    assert_eq!(v["views"][0]["um_per_px"], 1.0);
    assert_eq!(v["coverage"].as_array().unwrap().len(), 1);
    assert_eq!(v["coverage"][0]["slide"], 0.5, "{v}");
    assert_eq!(v["coverage"][0]["edge"], 0.5, "{v}");
    let v = tool("viewed_regions", &ids[0], json!({"downsample": 6}));
    assert_eq!(ok(&v)["coverage"][0]["slide"], 1.0);

    // The same as a grid, for drawing: the left half seen closer.
    let grid = |n: usize| {
        ureq::get(format!(
            "{}/api/v1/projects/{p}/slides/{}/views?grid={n}",
            t.url, ids[0]
        ))
        .header("authorization", format!("Bearer {}", alice.token()))
        .call()
    };
    let text = grid(6).unwrap().body_mut().read_to_string().unwrap();
    let v: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(
        (&v["grid"]["cols"], &v["grid"]["rows"]),
        (&json!(6), &json!(4))
    );
    let cells = v["grid"]["downsample"].as_array().unwrap();
    assert!(cells[0].as_f64() < cells[5].as_f64(), "{v}");
    assert!(grid(0).is_err() && grid(5000).is_err());

    // A tile an agent reads counts; one a viewer reads does not.
    let r = tool("get_tile", &ids[0], json!({"level": 0, "col": 0, "row": 0}));
    assert_eq!(r["content"][0]["type"], "image", "{r}");
    let mut resp = ureq::get(format!(
        "{}/api/v1/projects/{p}/slides/{}/tiles/0/0/0",
        t.url, ids[0]
    ))
    .header("authorization", format!("Bearer {}", alice.token()))
    .call()
    .unwrap();
    resp.body_mut().read_to_vec().unwrap();
    let v = tool("viewed_regions", &ids[0], json!({}));
    assert_eq!(ok(&v)["total"], 3);
    assert_eq!(ok(&v)["views"][0]["via"], "tile");

    // On a multiplex slide, which channels were seen.
    ok(&tool("get_region", &ids[1], json!({"channels": ["CD8"]})));
    let v = tool("viewed_regions", &ids[1], json!({"channel": "CD8"}));
    assert_eq!(ok(&v)["total"], 1);
    assert_eq!(ok(&v)["views"][0]["channels"][0]["name"], "CD8");
    // The other channel is named: nobody has looked at it.
    assert_eq!(ok(&v)["channels_never_shown"], json!(["DAPI"]));
    let v = tool("viewed_regions", &ids[1], json!({"channel": 0}));
    assert_eq!(ok(&v)["total"], 0);
    let v = tool(
        "viewed_regions",
        &ids[1],
        json!({"since": "2999-01-01T00:00:00Z"}),
    );
    assert_eq!(ok(&v)["total"], 0);
    // An offset is taken into account, and anything else is refused, not
    // read as "nothing seen since".
    let now = patina_core::time::now_secs().unwrap();
    let east = patina_core::time::rfc3339(now + 9 * 3600 - 600).replace('Z', "+09:00");
    let v = tool("viewed_regions", &ids[1], json!({"since": east}));
    assert_eq!(ok(&v)["total"], 1);
    let v = tool("viewed_regions", &ids[1], json!({"since": "yesterday"}));
    assert_eq!(v["isError"], true, "{v}");

    // Each look is in the audit log, and the record can't be changed.
    let log = patina_server::wait(t.server.db.audit_log(Some(&p), None, 100)).unwrap();
    let looks = serde_json::to_value(&log).unwrap();
    let n = looks
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["action"] == "slide_region")
        .count();
    assert_eq!(n, 3, "{looks}");

    // Someone who can't see the project can't look at its slides.
    let opts = ConnectOptions::default();
    let admin = ServerStore::login(&t.url, "admin", PASSWORD, &opts).unwrap();
    admin.create_user("mallory", PASSWORD, false).unwrap();
    let m = ServerStore::login(&t.url, "mallory", PASSWORD, &opts).unwrap();
    for name in ["get_region", "viewed_regions"] {
        let r = call(&t, m.token(), name, json!({"project": p, "slide": ids[0]}));
        assert_eq!(r["isError"], true, "{r}");
    }
}

#[test]
fn an_agent_triages_a_case_and_approves_nothing() {
    use patina_core::project::ProjectStore;
    let files = tempfile::tempdir().unwrap();
    let slides = json!([
        {"path": ome_tiff(files.path(), Kind::Rgb), "case": "C1"},
        {"path": ome_tiff(files.path(), Kind::U16), "case": "C1"},
        {"path": ome_tiff(files.path(), Kind::F32), "case": "C2"},
    ]);
    let (t, alice, p, ids) = project(files.path(), slides);
    let before = pollster::block_on(ProjectStore::phi_states(&alice, &p)).unwrap();
    let triage = |body: Value| {
        let mut a = json!({"project": p, "agent": "triage-bot", "model": "claude-opus-5-6", "prompt_version": "v3"});
        for (k, v) in body.as_object().unwrap() {
            a[k] = v.clone();
        }
        call(&t, alice.token(), "suggest_triage", a)
    };
    let sheet = |id: &str| {
        ok(&call(
            &t,
            alice.token(),
            "review_sheet",
            json!({"project": p, "slide": id}),
        ))
        .clone()
    };

    // One bad entry and nothing is recorded.
    let r = triage(
        json!({"slides": [{"slide": ids[0], "tier": "pen", "why": "ring"}, {"slide": ids[1], "tier": "none", "why": " "}]}),
    );
    assert_eq!(r["isError"], true, "{r}");
    assert!(sheet(&ids[0])["triage"].is_null());
    let r = triage(json!({"slides": [{"slide": ids[0], "tier": "clean", "why": "x"}]}));
    assert_eq!(r["isError"], true, "{r}");
    let r = triage(json!({"case": "C9", "summary": "x"}));
    assert_eq!(r["isError"], true, "{r}");

    // A whole case in one call. Its tier is its riskiest slide's, even
    // when the agent says lower.
    let r = triage(json!({
        "slides": [
            {"slide": ids[0], "tier": "text", "why": "Handwriting along the top edge"},
            {"slide": ids[1], "tier": "none", "why": "Nothing on the glass"}
        ],
        "case": "C1", "summary": "Writing on the H&E", "case_tier": "none"
    }));
    let v = ok(&r);
    assert_eq!(v["case"]["tier"], "text", "{v}");
    assert_eq!(v["case"]["without_triage"], json!([]));
    let s = sheet(&ids[0]);
    assert_eq!(s["triage"]["tier"], "text", "{s}");
    assert_eq!(s["triage"]["why"], "Handwriting along the top edge");
    assert_eq!(s["triage"]["agent"], "triage-bot");
    assert_eq!(s["triage"]["model"], "claude-opus-5-6");
    assert_eq!(s["triage"]["prompt_version"], "v3");
    assert_eq!(s["triage"]["by"], "alice");
    assert!(s["triage"]["at"].is_string());
    assert_eq!(s["case_triage"]["summary"], "Writing on the H&E");
    assert!(sheet(&ids[2])["triage"].is_null());

    // Progress and My work carry it for the case bar.
    ok(&call(
        &t,
        alice.token(),
        "create_workflow",
        json!({"project": p, "name": "R", "reviewers": ["alice"], "distribute": true}),
    ));
    let work = ok(&call(&t, alice.token(), "my_work", json!({}))).to_string();
    assert!(work.contains(r#""tier":"text""#), "{work}");
    assert!(work.contains("Writing on the H&E"), "{work}");

    // Nothing about review or sign-off moved.
    assert_eq!(s["outcome"]["answered"], 0, "{s}");
    assert!(s["signed_off"].is_null(), "{s}");
    let after = pollster::block_on(ProjectStore::phi_states(&alice, &p)).unwrap();
    assert_eq!(
        serde_json::to_value(&before).unwrap(),
        serde_json::to_value(&after).unwrap()
    );
    let log = serde_json::to_value(
        patina_server::wait(t.server.db.audit_log(Some(&p), None, 100)).unwrap(),
    )
    .unwrap();
    let count = |a: &str| {
        log.as_array()
            .unwrap()
            .iter()
            .filter(|e| e["action"] == a)
            .count()
    };
    assert_eq!(
        (count("review_triage"), count("review_case_triage")),
        (2, 1)
    );

    // The risk order: the agent's tier puts its case first.
    let tri = ok(&call(
        &t,
        alice.token(),
        "phi_triage",
        json!({"project": p}),
    ))
    .clone();
    assert_eq!(tri["agent"]["triaged"], 2, "{tri}");
    assert!(work.contains(r#""risk":"#), "{work}");

    // Once a person has signed a slide off, its triage stands.
    let clean = json!({"checked_at": "2026-12-14T10:00:00Z", "findings": [], "regions": []});
    pollster::block_on(alice.set_metadata(
        &p,
        std::slice::from_ref(&ids[0]),
        "phi",
        &[("PHI report".to_owned(), clean.to_string())],
    ))
    .unwrap();
    pollster::block_on(alice.sign_off_phi(&p, &ids[0], None)).unwrap();
    let r = triage(json!({"slides": [{"slide": ids[0], "tier": "none", "why": "never mind"}]}));
    assert_eq!(r["isError"], true, "{r}");
    assert_eq!(sheet(&ids[0])["triage"]["tier"], "text");
}
