//! Freezing a training set, streaming its tiles, and what the server says of
//! a model trained on them.

use std::path::Path;
use std::process::{Command, Output};
use std::sync::Arc;

use patina_server::{Config, Server, auth, wait};
use serde_json::{Value, json};

fn run(args: &[&str]) -> Output {
    let mut c = Command::new(env!("CARGO_BIN_EXE_patina-server"));
    c.args(args).output().unwrap()
}

fn freeze(folder: &Path, list: &str, more: &[&str]) -> Result<Value, String> {
    let (csv, set) = (folder.join("list.csv"), folder.join("set.json"));
    std::fs::write(&csv, list).unwrap();
    let mut args = vec!["training-set", "--slides", csv.to_str().unwrap()];
    args.extend(["--out", set.to_str().unwrap(), "--tile", "64"]);
    args.extend(["--pixel-size", "2"]);
    args.extend(more);
    let out = run(&args);
    if !out.status.success() {
        return Err(String::from_utf8(out.stderr).unwrap());
    }
    Ok(serde_json::from_str(&std::fs::read_to_string(&set).unwrap()).unwrap())
}

#[test]
fn a_list_of_slides_becomes_a_stream_of_tiles() {
    let dir = tempfile::tempdir().unwrap();
    let slides = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../guides/slides");
    for f in ["artery-he.ome.tif", "pancreas-he.ome.tif"] {
        std::fs::copy(slides.join(f), dir.path().join(f)).unwrap();
    }
    let list = "uri,id,patient,group,data,held_out\n\
                artery-he.ome.tif,a,p1,artery,public,no\n\
                pancreas-he.ome.tif,b,p2,pancreas,public,yes\n\
                gone.svs,c,p3,artery,public,no\n";
    let set = freeze(dir.path(), list, &[]).unwrap();
    assert_eq!(set["data"], "public");
    assert_eq!(set["slides"].as_array().unwrap().len(), 2);
    assert_eq!(set["slides"][1]["held_out"], true);

    let path = dir.path().join("set.json");
    let tiles = |more: &[&str]| {
        let mut args = vec!["training-tiles", "--set", path.to_str().unwrap()];
        args.extend(more);
        let out = run(&args);
        assert!(out.status.success());
        let head = out.stdout.iter().position(|b| *b == b'\n').unwrap() + 1;
        let about: Value = serde_json::from_slice(&out.stdout[..head]).unwrap();
        // Nothing about patients goes to the training program.
        assert!(!about.to_string().contains("p1"));
        let one = 24 + 64 * 64 * 3;
        assert_eq!((out.stdout.len() - head) % one, 0);
        let records = out.stdout[head..].chunks(one).map(<[u8]>::to_vec);
        records.collect::<Vec<_>>()
    };
    let all = tiles(&["--end", "30"]);
    assert_eq!(all.len(), 30);
    assert!(all.iter().all(|r| r[8..12] == [0; 4]));
    assert_eq!(tiles(&["--start", "12", "--end", "30"]), all[12..]);
    let second = tiles(&["--rank", "1", "--world", "2", "--end", "30"]);
    assert!(second.iter().eq(all.iter().skip(1).step_by(2)));
    assert_ne!(tiles(&["--seed", "1", "--end", "30"]), all);
    // The held-out slide's, each once.
    let held = tiles(&["--held-out"]);
    let runs = set["slides"][1]["runs"].as_array().unwrap();
    let n: u64 = runs.iter().map(|r| r[2].as_u64().unwrap()).sum();
    assert_eq!(held.len() as u64, n);

    // A file nobody spoke for counts as identified, and one such is enough.
    let list = "uri,patient,data\nartery-he.ome.tif,p1,\npancreas-he.ome.tif,p2,public\n";
    let set = freeze(dir.path(), list, &["--held-out", "0"]).unwrap();
    assert_eq!(set["data"], "identified");
    let list = "uri,data\nartery-he.ome.tif,secret\n";
    assert!(
        freeze(dir.path(), list, &[])
            .unwrap_err()
            .contains("secret")
    );
}

#[test]
fn a_fluorescence_slide_is_read_by_the_channels_named() {
    let dir = tempfile::tempdir().unwrap();
    let slides = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../guides/slides");
    let list = ["pancreas-multiplex.ome.tif", "pancreas-he.ome.tif"].map(|f| {
        std::fs::copy(slides.join(f), dir.path().join(f)).unwrap();
        format!("{f},public\n")
    });
    let list = format!("uri,data\n{}", list.concat());
    let set = |more: &[&str]| {
        let mut all = vec!["--held-out", "0", "--channels"];
        all.extend(more);
        freeze(dir.path(), &list, &all)
    };
    let one = set(&["keratin 19=200, DAPI=100", "--subtract", "Collagen I"]).unwrap();
    // The H&E slide has no channels.
    assert_eq!(one["slides"].as_array().unwrap().len(), 1);
    assert_eq!(one["slides"][0]["bands"], json!([1, 0, 2]));
    assert_eq!(one["spread"].as_array().unwrap().len(), 2);
    let path = dir.path().join("set.json");
    let out = run(&[
        "training-tiles",
        "--set",
        path.to_str().unwrap(),
        "--end",
        "3",
    ]);
    let head = out.stdout.iter().position(|b| *b == b'\n').unwrap() + 1;
    assert_eq!(out.stdout.len() - head, 3 * (24 + 64 * 64 * 2));
    // What is wrong is said.
    for (more, why) in [
        (&["CD8=200"][..], "no channel CD8, only DAPI, Keratin 19"),
        (&["DAPI"], "NAME=INTENSITY"),
        (&["DAPI=0"], "above 0"),
        (&["DAPI=200", "--every-level"], "stained colours"),
    ] {
        let said = set(more).unwrap_err();
        assert!(said.contains(why), "{said}");
    }
}

#[test]
fn a_model_trained_here_is_listed_with_its_record() {
    let data = tempfile::tempdir().unwrap();
    let models = data.path().join("models");
    std::fs::create_dir_all(&models).unwrap();
    let card = json!({
        "name": "ours", "title": "Ours", "kind": "dinov2", "file": "ours.safetensors",
        "format": "safetensors", "input": "rgb", "channels_in": 3, "pixel_size_um": 2.0,
        "training": { "set": "ts-1", "data": "public", "scores": { "group_accuracy": 0.5 } },
    });
    std::fs::write(models.join("ours.json"), card.to_string()).unwrap();
    let state = Arc::new(
        Server::new(Config {
            data_dir: data.path().to_path_buf(),
            ..Config::default()
        })
        .unwrap(),
    );
    let u = wait(state.db.create_user("alice", "Alice", None, false)).unwrap();
    wait(state.db.add_token(u.id, &auth::token_hash("t"), "test")).unwrap();
    let server = patina_server::spawn(state).unwrap();
    let url = format!("{}/api/v1/analysis/detectors", server.url);
    let mut r = ureq::get(&url)
        .header("Authorization", "Bearer t")
        .call()
        .unwrap();
    let v: Value = serde_json::from_str(&r.body_mut().read_to_string().unwrap()).unwrap();
    assert_eq!(v["encoders"][0]["id"], "ours");
    assert_eq!(v["encoders"][0]["training"], card["training"]);
}
