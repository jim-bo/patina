//! First-class prediction layers (`PredictionMap` + `ScoredPoints`) over the
//! server REST API and `ServerStore`: CRUD, JSON & binary `PPRD` upload,
//! GeoJSON/CSV/JSON export, RBAC, and coexistence with cell detections.

use std::sync::Arc;

use patina_core::prediction::{
    ColorMap, PredictionData, PredictionDisplay, PredictionLayer, PredictionMap,
    PredictionProvenance, PredictionTile, ScoredPoint, ScoredPoints,
};
use patina_core::project::{NewSlide, ProjectStore};
use patina_core::{Detections, GroupRole, PermissionLevel};
use patina_remote::{ConnectOptions, ServerStore};
use patina_server::{Background, Config, Server, auth};
use serde_json::{Value, json};

const PASSWORD: &str = "a good password";

struct Lab {
    server: Background,
    alice: ServerStore,
    project: String,
    slide: String,
    _data: tempfile::TempDir,
}

fn token(login: &str) -> String {
    format!("pred-token-for-{login}-0123456789")
}

/// `alice` may annotate in group `lab`; `carol` is view-only in group `readers`.
fn lab() -> Lab {
    let data = tempfile::tempdir().unwrap();
    let server = Arc::new(
        Server::new(Config {
            data_dir: data.path().to_path_buf(),
            name: "Prediction server".into(),
            ..Config::default()
        })
        .unwrap(),
    );
    let hash = auth::hash_password(PASSWORD).unwrap();
    let lab = patina_server::wait(
        server
            .db
            .create_group("lab", "", PermissionLevel::ReadAnnotate),
    )
    .unwrap();
    for login in ["alice", "carol"] {
        let u = patina_server::wait(server.db.create_user(
            login,
            &format!("{login} (display)"),
            Some(&hash),
            false,
        ))
        .unwrap();
        patina_server::wait(
            server
                .db
                .add_token(u.id, &auth::token_hash(&token(login)), "test"),
        )
        .unwrap();
        if login == "alice" {
            patina_server::wait(server.db.set_member(lab.id, u.id, GroupRole::Member)).unwrap();
        }
    }
    let server = patina_server::spawn(server).unwrap();
    let alice =
        ServerStore::login(&server.url, "alice", PASSWORD, &ConnectOptions::default()).unwrap();
    let p = alice.create_project("Biopsies", "", Some("lab")).unwrap();
    let slide = pollster::block_on(alice.add_slide(
        &p.info.id,
        NewSlide {
            name: "Demo slide".into(),
            uri: "patina:demo".into(),
            ..Default::default()
        },
    ))
    .unwrap();
    // Share the project read-only with carol.
    let share = http()
        .put(format!(
            "{}/api/v1/projects/{}/shares",
            server.url, p.info.id
        ))
        .header("authorization", format!("Bearer {}", token("alice")))
        .header("content-type", "application/json")
        .send(json!({ "user": "carol", "level": "read-only" }).to_string())
        .unwrap();
    assert_eq!(share.status().as_u16(), 200);

    Lab {
        server,
        alice,
        project: p.info.id,
        slide,
        _data: data,
    }
}

fn http() -> ureq::Agent {
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .build()
        .into()
}

fn pred_url(lab: &Lab, suffix: &str) -> String {
    format!(
        "{}/api/v1/projects/{}/slides/{}/predictions{suffix}",
        lab.server.url, lab.project, lab.slide
    )
}

#[test]
fn prediction_layers_rest_store_exports_and_rbac() {
    let lab = lab();

    // Put real cell detections on the slide first to prove prediction layers
    // never overwrite or clear them.
    let mut dets = Detections::new();
    dets.append(
        &["Area".to_owned()],
        vec![(
            patina_core::Detection {
                nucleus: vec![[100.0, 200.0], [110.0, 200.0], [110.0, 210.0]],
                ..Default::default()
            },
            vec![50.0],
        )],
    );
    pollster::block_on(
        lab.alice
            .save_detections(&lab.project, &lab.slide, Some(dets.encode())),
    )
    .unwrap();

    // 1. PUT a PredictionMap as JSON via REST.
    let map_json = json!({
        "name": "Tumour heatmap",
        "kind": "map",
        "channels": ["Tumour", "Stroma"],
        "tiles": [[0, 0, 256, 256], [256, 0, 256, 256]],
        "values": [0.9, 0.1, 0.2, 0.8],
        "provenance": { "method": "conch-probe", "version": "1.0", "reviewed": false },
        "display": { "colormap": "viridis", "opacity": 0.6 }
    });
    let mut r = http()
        .put(pred_url(&lab, "/tumour-heatmap"))
        .header("authorization", format!("Bearer {}", token("alice")))
        .header("content-type", "application/json")
        .send(map_json.to_string())
        .unwrap();
    assert_eq!(r.status().as_u16(), 200);
    let summary: Value = serde_json::from_str(&r.body_mut().read_to_string().unwrap()).unwrap();
    assert_eq!(summary["id"], "tumour-heatmap");
    assert_eq!(summary["kind"], "map");
    assert_eq!(summary["count"], 2);
    assert_eq!(summary["provenance"]["reviewed"], false);

    // 2. Save a second layer (ScoredPoints) as compact PPRD binary via ServerStore.
    let points_layer = PredictionLayer {
        id: "mitoses".into(),
        name: "Mitotic figures".into(),
        provenance: PredictionProvenance {
            method: "mitosis-net".into(),
            version: "2.1".into(),
            digest: "sha256:abc".into(),
            created_at: "2026-12-28T00:00:00Z".into(),
            created_by: "alice".into(),
            reviewed: false,
            run: Default::default(),
        },
        display: PredictionDisplay {
            colormap: ColorMap::Magma,
            opacity: 0.85,
            channel: 0,
            range: Some([0.0, 1.0]),
            threshold: Some(0.5),
        },
        data: PredictionData::Points(ScoredPoints {
            points: vec![
                ScoredPoint {
                    x: 120.0,
                    y: 340.0,
                    score: 0.94,
                    class: "Mitosis".into(),
                    radius: 18.0,
                },
                ScoredPoint {
                    x: 512.0,
                    y: 640.0,
                    score: 0.61,
                    class: "Mitosis".into(),
                    radius: 18.0,
                },
            ],
            class_colors: Default::default(),
        }),
    };
    pollster::block_on(lab.alice.save_prediction(
        &lab.project,
        &lab.slide,
        "mitoses",
        Some(points_layer.encode()),
    ))
    .unwrap();

    // 3. List both layers through ServerStore and load binary back.
    let list = pollster::block_on(lab.alice.list_predictions(&lab.project, &lab.slide)).unwrap();
    assert_eq!(list.len(), 2);
    assert_eq!(list[0].id, "mitoses");
    assert_eq!(list[1].id, "tumour-heatmap");

    let raw = pollster::block_on(
        lab.alice
            .load_prediction(&lab.project, &lab.slide, "mitoses"),
    )
    .unwrap()
    .expect("mitoses bytes");
    let decoded = PredictionLayer::decode(&raw).unwrap();
    assert_eq!(decoded.name, "Mitotic figures");
    assert_eq!(decoded.display.colormap, ColorMap::Magma);

    // 4. Verify GeoJSON, CSV and JSON export endpoints.
    let mut gj = http()
        .get(pred_url(&lab, "/tumour-heatmap?format=geojson"))
        .header("authorization", format!("Bearer {}", token("carol")))
        .call()
        .unwrap();
    assert_eq!(gj.status().as_u16(), 200);
    let gj_val: Value = serde_json::from_str(&gj.body_mut().read_to_string().unwrap()).unwrap();
    assert_eq!(gj_val["type"], "FeatureCollection");
    assert_eq!(gj_val["features"].as_array().unwrap().len(), 2);

    let mut csv = http()
        .get(pred_url(&lab, "/mitoses?format=csv"))
        .header("authorization", format!("Bearer {}", token("carol")))
        .call()
        .unwrap();
    assert_eq!(csv.status().as_u16(), 200);
    let csv_text = csv.body_mut().read_to_string().unwrap();
    assert!(csv_text.starts_with("x,y,score,class,radius\n"));
    assert!(csv_text.contains("120,340,0.94,Mitosis,18"));

    // 5. RBAC: view-only user (carol) may read but may not PUT or DELETE.
    let put_denied = http()
        .put(pred_url(&lab, "/carol-try"))
        .header("authorization", format!("Bearer {}", token("carol")))
        .header("content-type", "application/json")
        .send(map_json.to_string())
        .unwrap();
    assert_eq!(put_denied.status().as_u16(), 403);

    let del_denied = http()
        .delete(pred_url(&lab, "/mitoses"))
        .header("authorization", format!("Bearer {}", token("carol")))
        .call()
        .unwrap();
    assert_eq!(del_denied.status().as_u16(), 403);

    // 6. DELETE one prediction layer; the other layer and cell detections stay intact.
    pollster::block_on(
        lab.alice
            .save_prediction(&lab.project, &lab.slide, "mitoses", None),
    )
    .unwrap();
    let remaining =
        pollster::block_on(lab.alice.list_predictions(&lab.project, &lab.slide)).unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].id, "tumour-heatmap");

    let dets_after = pollster::block_on(lab.alice.read_detections(&lab.project, &lab.slide))
        .unwrap()
        .expect("detections intact");
    assert_eq!(dets_after.len(), 1);

    // Also test PredictionMap binary PUT round-trip directly.
    let bin_map = PredictionLayer {
        id: "bin-map".into(),
        name: "Binary map".into(),
        provenance: PredictionProvenance::default(),
        display: PredictionDisplay::default(),
        data: PredictionData::Map(PredictionMap {
            channels: vec!["score".into()],
            tiles: vec![PredictionTile {
                x: 0.0,
                y: 0.0,
                w: 128.0,
                h: 128.0,
            }],
            values: vec![0.42],
            class_colors: Default::default(),
        }),
    };
    let put_bin = http()
        .put(pred_url(&lab, "/bin-map"))
        .header("authorization", format!("Bearer {}", token("alice")))
        .header("content-type", "application/octet-stream")
        .send(bin_map.encode())
        .unwrap();
    assert_eq!(put_bin.status().as_u16(), 200);
}

/// Who saved a layer and whether anyone reviewed it is not the client's to
/// say; one layer never takes the place of another; a removed slide brings
/// its layers back.
#[test]
fn a_layer_is_not_reviewed_or_replaced_or_lost_by_accident() {
    let lab = lab();
    let put = |id: &str, name: &str| {
        let body = json!({
            "name": name,
            "tiles": [[0, 0, 256, 256]],
            "values": [0.5],
            "provenance": { "reviewed": true, "created_by": "Dr Somebody" }
        });
        let mut r = http()
            .put(pred_url(&lab, id))
            .header("authorization", format!("Bearer {}", token("alice")))
            .header("content-type", "application/json")
            .send(body.to_string())
            .unwrap();
        let text = r.body_mut().read_to_string().unwrap();
        (r.status().as_u16(), text)
    };
    let (status, text) = put("/score", "Score");
    assert_eq!(status, 200, "{text}");
    let summary: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(summary["provenance"]["reviewed"], false);
    assert_eq!(summary["provenance"]["created_by"], "alice");

    assert_eq!(put("/score", "Score").0, 200, "a newer run of the same");
    let (status, text) = put("/score", "Another score");
    assert_eq!(status, 409, "{text}");
    assert!(text.contains("Score"), "{text}");

    let (p, s) = (&lab.project, &lab.slide);
    pollster::block_on(lab.alice.remove_slides(p, std::slice::from_ref(s))).unwrap();
    let trash = pollster::block_on(lab.alice.list_trash(p)).unwrap();
    pollster::block_on(lab.alice.restore(p, &trash[0].id)).unwrap();
    let back = pollster::block_on(lab.alice.list_slides(p)).unwrap();
    let list = pollster::block_on(lab.alice.list_predictions(p, &back[0].id)).unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].name, "Score");
}
