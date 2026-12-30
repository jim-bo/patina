//! Clean channel names in the app: a slide with ORION's published channel
//! names keeps them until a person takes the clean ones, then shows CD68
//! for `06_CD68_Argo535`, finds its cell table's measurements, and can go
//! back.

use crate::common;

use egui_kittest::kittest::Queryable;
use egui_kittest::{Harness, SnapshotOptions};
use patina_app::{Source, StartOptions, ViewerApp};
use serde_json::{Value, json};

const SIZE: egui::Vec2 = egui::vec2(1280.0, 900.0);

/// ORION's channel names as the OME-TIFF has them.
const ORION: [&str; 19] = [
    "01_Hoechst",
    "AF1",
    "04_CD31_Argo515",
    "05_CD45_Argo555L",
    "06_CD68_Argo535",
    "07_Blank_Argo550",
    "08_CD4_Argo572",
    "09_FOXP3_Argo584",
    "10_CD8a_Argo602",
    "11_CD45RO_Argo624",
    "12_CD20_Argo660L",
    "13_PD-L1_Argo662",
    "14_CD3e_Argo686",
    "15_CD163_Argo706",
    "16_E-Cadherin_Argo730",
    "17_PD-1_Argo760",
    "18_Ki-67_Argo795",
    "19_Pan-CK_Argo845",
    "20_SMA_Argo875",
];

fn orion(path: &std::path::Path) {
    slide(path, &ORION);
}

fn slide(path: &std::path::Path, names: &[&str]) {
    let (w, h) = (512u32, 512u32);
    let channels: Vec<(&str, Vec<u8>)> = names
        .iter()
        .enumerate()
        .map(|(k, n)| {
            let px = (0..w * h)
                .map(|i| {
                    let (x, y) = ((i % w) as usize, (i / w) as usize);
                    let on = (x / 32 + y / 32 * 3 + k) % 7 == 0;
                    if on { 200 } else { (x + y + k) as u8 % 12 }
                })
                .collect();
            (*n, px)
        })
        .collect();
    patina_phi::synth::multiplex_ome_tiff(path, w, h, &channels, 0.5).unwrap();
}

fn settle(h: &mut Harness<'_, ViewerApp>) {
    for _ in 0..6000 {
        h.step();
        if h.state().is_settled() && !h.state().automation_busy() {
            h.run_steps(4);
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    panic!("viewer did not settle: {}", h.state().state_json());
}

fn by(h: &mut Harness<'_, ViewerApp>, who: Source, id: &str, args: Value) -> Result<Value, String> {
    let r = h.state_mut().invoke(id, &args, who);
    settle(h);
    r
}

fn run(h: &mut Harness<'_, ViewerApp>, id: &str, args: Value) -> Value {
    by(h, Source::User, id, args).unwrap_or_else(|e| panic!("{id}: {e}"))
}

fn names(h: &Harness<'_, ViewerApp>) -> Vec<String> {
    h.state().state_json()["channels"]
        .as_array()
        .unwrap_or_else(|| panic!("no channels: {}", h.state().state_json()))
        .iter()
        .map(|c| c["name"].as_str().unwrap().to_owned())
        .collect()
}

fn slide_ids(added: &Value) -> Vec<String> {
    added["slides"]
        .as_array()
        .or(added["ids"].as_array())
        .unwrap_or_else(|| panic!("{added}"))
        .iter()
        .map(|s| s.as_str().or(s["id"].as_str()).unwrap().to_owned())
        .collect()
}

fn snapshot(h: &mut Harness<'_, ViewerApp>, name: &str) {
    // The status bar says "Saved" for four seconds after a change, and a
    // slow machine takes more steps to settle than a fast one. Five seconds
    // of steps puts every machine past it.
    h.run_steps(20);
    if cfg!(target_os = "linux") && std::env::var_os("PATINA_SKIP_SNAPSHOTS").is_none() {
        let opts = SnapshotOptions::new()
            .threshold(2.0)
            .max_failed_pixels((SIZE.x * SIZE.y * 0.002) as usize);
        let mut image = h.render().unwrap();
        // Today's date: its digits are not all as wide as each other, and
        // the words after it move with them.
        for text in ["Drafted by user", "Checked by Patina"] {
            for node in h.query_all_by_label_contains(text) {
                let r = node.rect();
                for y in r.top() as u32..(r.bottom().ceil() as u32).min(image.height()) {
                    for x in r.left() as u32..(r.right().ceil() as u32).min(image.width()) {
                        image.get_pixel_mut(x, y).0 = [0, 0, 0, 255];
                    }
                }
            }
        }
        egui_kittest::image_snapshot_options(&image, name, &opts);
    } else {
        let _ = h.render();
    }
}

#[test]
fn clean_names_are_offered_taken_and_given_back() {
    let dir = tempfile::tempdir().unwrap();
    let files: Vec<std::path::PathBuf> = ["a", "b"]
        .iter()
        .map(|n| dir.path().join(format!("{n}.ome.tif")))
        .collect();
    files.iter().for_each(|f| orion(f));
    let options = StartOptions {
        config_dir: Some(dir.path().join("config")),
        user: Some("user".into()),
        ..Default::default()
    };
    let mut h = Harness::builder()
        .with_size(SIZE)
        .with_pixels_per_point(1.0)
        .wgpu_setup(common::shared_gpu())
        .build_eframe(move |cc| ViewerApp::new(cc, options));
    settle(&mut h);
    run(&mut h, "project.new", json!({"name": "ORION"}));
    let added = run(&mut h, "project.add-slides", json!({"paths": files}));
    let ids = slide_ids(&added);
    run(&mut h, "project.open-slide", json!({"slide": ids[0]}));
    assert_eq!(names(&h), ORION, "nothing changes by itself");

    // An agent may look, not take.
    let p = by(&mut h, Source::Agent, "channels.clean-names", json!({})).unwrap();
    assert_eq!(p["state"], "offered", "{p}");
    assert_eq!(p["slides"], 2, "{p}");
    assert_eq!(p["channels"][4]["label"], "CD68");
    assert_eq!(p["groups"][2]["published"], "Immune 2");
    let e = by(
        &mut h,
        Source::Agent,
        "channels.clean-names",
        json!({"action": "apply"}),
    )
    .unwrap_err();
    assert!(e.contains("a person's"), "{e}");

    // A person reads them side by side and takes them for both slides.
    run(&mut h, "channels.save-view", json!({"name": "Mine"}));
    h.get_by_label("Review…").click();
    settle(&mut h);
    snapshot(&mut h, "clean_names_window");
    h.get_by_label("Use clean names on 2 slides").click();
    settle(&mut h);
    let now = names(&h);
    assert_eq!(now[4], "CD68");
    assert_eq!(now[12], "CD3");
    assert_eq!(now[5], "Blank (Argo 550)");
    let v = run(&mut h, "channels.views", json!({}));
    let views: Vec<&str> = v["views"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["name"].as_str().unwrap())
        .collect();
    assert!(
        views.contains(&"Macrophages") && views.contains(&"Mine"),
        "{views:?}"
    );
    let shown = run(&mut h, "channels.view", json!({"name": "Macrophages"}));
    assert_eq!(
        shown["shown"],
        json!(["Hoechst", "CD68", "PD-L1", "CD163", "Ki-67"])
    );
    // The status bar says "Saved" for 4 s (a frame is 0.25 s here): let it
    // go, or the picture depends on how many frames the tiles took.
    h.run_steps(20);
    assert!(h.query_by_label("Saved").is_none());
    snapshot(&mut h, "clean_names_on");
    let m = run(&mut h, "multiplex.markers", json!({}));
    assert_eq!(m["markers"][4]["about"]["dye"], "ArgoFluor 535", "{m}");
    assert_eq!(m["nuclear_channel"], 0);

    // The other slide has them too, and both keep them when opened again.
    run(&mut h, "project.open-slide", json!({"slide": ids[1]}));
    assert_eq!(names(&h)[4], "CD68");
    run(&mut h, "project.open-slide", json!({"slide": ids[0]}));
    assert_eq!(names(&h)[4], "CD68");

    // Back to the published names, for this slide only.
    let r = run(&mut h, "channels.clean-names", json!({"action": "remove"}));
    assert_eq!(r["state"], "offered", "{r}");
    assert_eq!(names(&h), ORION);
    let v = run(&mut h, "channels.views", json!({}));
    let views = v.to_string();
    assert!(
        views.contains("Immune 2") && views.contains("Mine"),
        "{views}"
    );
    assert!(!views.contains("Checkpoint"), "{views}");
    run(&mut h, "project.open-slide", json!({"slide": ids[1]}));
    assert_eq!(
        names(&h)[4],
        "CD68",
        "the other slide keeps its clean names"
    );

    // A slide in a comparison pane follows too, and its own next save does
    // not put the old views back.
    run(&mut h, "project.open-slide", json!({"slide": ids[0]}));
    run(&mut h, "compare.layout", json!({"rows": 1, "cols": 2}));
    run(&mut h, "compare.open", json!({"pane": 1, "slide": ids[1]}));
    let beside =
        |h: &mut Harness<'_, ViewerApp>| run(h, "channels.views", json!({"pane": 1})).to_string();
    assert!(beside(&mut h).contains("Checkpoint"));
    run(
        &mut h,
        "channels.clean-names",
        json!({"action": "remove", "slides": "project"}),
    );
    assert!(!beside(&mut h).contains("Checkpoint"));
    run(&mut h, "image.min-max-range", json!({"pane": 1}));
    run(&mut h, "compare.layout", json!({"rows": 1, "cols": 1}));
    run(&mut h, "project.open-slide", json!({"slide": ids[1]}));
    assert_eq!(names(&h), ORION);
    let v = run(&mut h, "channels.views", json!({})).to_string();
    assert!(!v.contains("Checkpoint"), "{v}");
}

/// A panel no shipped mapping knows, in one lab's own spelling.
const OURS: [&str; 5] = ["DAPI1", "cd8 #2", "XQ7", "KI67-001", "CD45"];

#[test]
fn an_agent_drafts_names_and_a_person_approves_them() {
    let dir = tempfile::tempdir().unwrap();
    let files: Vec<std::path::PathBuf> = ["a", "b"]
        .iter()
        .map(|n| dir.path().join(format!("{n}.ome.tif")))
        .collect();
    files.iter().for_each(|f| slide(f, &OURS));
    let options = StartOptions {
        config_dir: Some(dir.path().join("config")),
        user: Some("user".into()),
        ..Default::default()
    };
    let mut h = Harness::builder()
        .with_size(SIZE)
        .with_pixels_per_point(1.0)
        .wgpu_setup(common::shared_gpu())
        .build_eframe(move |cc| ViewerApp::new(cc, options));
    settle(&mut h);
    run(&mut h, "project.new", json!({"name": "Ours"}));
    let added = run(&mut h, "project.add-slides", json!({"paths": files}));
    let ids = slide_ids(&added);
    run(&mut h, "project.open-slide", json!({"slide": ids[0]}));
    let agent = |h: &mut Harness<'_, ViewerApp>, id: &str, args: Value| {
        by(h, Source::Agent, id, args).unwrap_or_else(|e| panic!("{id}: {e}"))
    };

    // The agent looks, and starts from what is known.
    let seen = agent(&mut h, "mapping.inspect", json!({}));
    assert_eq!(seen["channels"].as_array().unwrap().len(), 5, "{seen}");
    assert_eq!(seen["channels"][4]["marker"]["id"], "cd45", "{seen}");
    assert_eq!(seen["draft"], Value::Null);
    let start = agent(&mut h, "mapping.draft", json!({"dataset": "ours@1"}));
    assert_eq!(start["saved"], false);
    let text = start["text"].as_str().unwrap().to_owned();
    let e = by(&mut h, Source::Agent, "channels.clean-names", json!({})).unwrap_err();
    assert!(e.contains("no mapping"), "{e}");

    // A claim without a source is kept from being approved.
    let claim = text.replace(
        "source = \"CD45\"\n",
        "source = \"CD45\"\nshows = \"Immune cells\"\n",
    );
    let saved = agent(&mut h, "mapping.draft", json!({"text": claim}));
    assert_eq!(saved["saved"], true, "{saved}");
    assert_eq!(saved["ok"], false, "{saved}");
    assert_eq!(names(&h), OURS, "a draft changes nothing on screen");
    let e = by(
        &mut h,
        Source::User,
        "channels.clean-names",
        json!({"action": "apply"}),
    )
    .unwrap_err();
    assert!(e.contains("shows needs a source"), "{e}");

    // The agent cites the panel sheet, settles one name and leaves two.
    let good = claim
        .replace(
            "[evidence.files]",
            "[evidence.sheet]\ntext = \"Panel sheet, row 5\"\nurl = \"https://example.org/panel\"\n\n[evidence.files]",
        )
        .replace(
            "shows = \"Immune cells\"\nmarker = \"cd45\"\nevidence = [\"files\"]",
            "shows = \"Immune cells\"\nmarker = \"cd45\"\nevidence = [\"sheet\"]",
        )
        .replace(
            "source = \"KI67-001\"\n",
            "source = \"KI67-001\"\nmarker = \"ki67\"\n",
        );
    let before = good.matches("question = ").count();
    let at = good.find("KI67-001").unwrap();
    let q = at + good[at..].find("question = ").unwrap();
    let end = q + good[q..].find('\n').unwrap() + 1;
    let good = format!("{}{}", &good[..q], &good[end..]);
    assert_eq!(good.matches("question = ").count(), before - 1);
    let saved = agent(&mut h, "mapping.draft", json!({"text": good}));
    assert_eq!(saved["ok"], true, "{saved}");
    let waiting: Vec<&str> = saved["check"]["waiting"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| w["channel"].as_str().unwrap())
        .collect();
    assert_eq!(waiting, ["cd8 #2", "XQ7"]);

    // Approving, and going around it, are not the agent's.
    for (id, args) in [
        ("channels.clean-names", json!({"action": "apply"})),
        ("mapping.discard", json!({})),
        (
            "project.set-metadata",
            json!({"pairs": {"Channel mapping": "{}"}, "source": "mapping"}),
        ),
    ] {
        let e = by(&mut h, Source::Agent, id, args).unwrap_err();
        assert!(
            e.contains("person's") || e.contains("are set with"),
            "{id}: {e}"
        );
    }
    assert_eq!(names(&h), OURS);

    // A person reads the sheet and approves it. What is not settled keeps
    // its published name.
    let p = run(&mut h, "channels.clean-names", json!({}));
    assert_eq!(p["state"], "draft", "{p}");
    h.get_by_label("Review…").click();
    settle(&mut h);
    snapshot(&mut h, "mapping_draft_window");
    h.get_by_label("Approve for this slide").click();
    settle(&mut h);
    assert_eq!(names(&h), ["DAPI 1", "cd8 #2", "XQ7", "Ki-67", "CD45"]);
    let p = run(&mut h, "channels.clean-names", json!({}));
    assert_eq!(p["state"], "on", "{p}");
    assert_eq!(p["draft"]["by"], "agent", "{p}");
    assert_ne!(p["draft"]["approved_by"], "", "{p}");
    run(&mut h, "project.open-slide", json!({"slide": ids[1]}));
    assert_eq!(names(&h), OURS, "the other slide was not approved");

    // And back.
    run(&mut h, "project.open-slide", json!({"slide": ids[0]}));
    assert_eq!(names(&h)[3], "Ki-67");
    run(&mut h, "channels.clean-names", json!({"action": "remove"}));
    assert_eq!(names(&h), OURS);
    let p = run(&mut h, "channels.clean-names", json!({}));
    assert_eq!(p["state"], "draft", "it can be approved again: {p}");
    run(&mut h, "mapping.discard", json!({}));
    let seen = run(&mut h, "mapping.inspect", json!({}));
    assert_eq!(seen["draft"], Value::Null, "{seen}");
}

/// The approved names of one project are a saved panel: offered on the next
/// slides there, and to start from in another project, where only what is
/// new needs a look. What looks like a patient detail never reaches an
/// agent.
#[test]
fn a_saved_panel_starts_the_next_batch() {
    const NEXT: [&str; 6] = ["DAPI1", "cd8 #2", "XQ7", "KI67-001", "CD45", "CD3"];
    const PRIVATE: [&str; 6] = [
        "DAPI1",
        "cd8 #2",
        "XQ7",
        "KI67-001",
        "CD45",
        "CD20 S24-01234",
    ];
    let dir = tempfile::tempdir().unwrap();
    let file = |n: &str, names: &[&str]| {
        let f = dir.path().join(format!("{n}.ome.tif"));
        slide(&f, names);
        f
    };
    let (a, b) = (file("a", &OURS), file("b", &OURS));
    let (c, d) = (file("c", &NEXT), file("d", &PRIVATE));
    let options = StartOptions {
        config_dir: Some(dir.path().join("config")),
        user: Some("user".into()),
        ..Default::default()
    };
    let mut h = Harness::builder()
        .with_size(SIZE)
        .with_pixels_per_point(1.0)
        .wgpu_setup(common::shared_gpu())
        .build_eframe(move |cc| ViewerApp::new(cc, options));
    settle(&mut h);
    run(&mut h, "project.new", json!({"name": "Batch 1"}));
    let ids = slide_ids(&run(&mut h, "project.add-slides", json!({"paths": [a, b]})));
    run(&mut h, "project.open-slide", json!({"slide": ids[0]}));
    let e = by(&mut h, Source::User, "mapping.reuse", json!({})).unwrap_err();
    assert!(e.contains("no other project has a saved panel"), "{e}");

    // An agent drafts from the lab's panel sheet, which has no link.
    let start = by(&mut h, Source::Agent, "mapping.draft", json!({})).unwrap();
    let text = start["text"].as_str().unwrap().replace(
        "[evidence.files]",
        "[evidence.sheet]\ntext = \"Panel sheet, row 5\"\n\n[evidence.files]",
    );
    let text = text.replace(
        "source = \"CD45\"\nmarker = \"cd45\"\nevidence = [\"files\"]",
        "source = \"CD45\"\nmarker = \"cd45\"\nshows = \"Immune cells\"\nevidence = [\"sheet\"]",
    );
    let saved = by(
        &mut h,
        Source::Agent,
        "mapping.draft",
        json!({"text": text}),
    )
    .unwrap();
    assert_eq!(saved["ok"], true, "{saved}");
    run(
        &mut h,
        "channels.clean-names",
        json!({"action": "apply", "panel": "Immune panel"}),
    );
    assert_eq!(names(&h)[0], "DAPI 1");

    // The other slide had the draft too. Without it, the panel is offered.
    run(&mut h, "project.open-slide", json!({"slide": ids[1]}));
    run(&mut h, "mapping.discard", json!({}));
    let p = run(&mut h, "channels.clean-names", json!({}));
    assert_eq!(p["state"], "panel", "{p}");
    assert_eq!(p["draft"]["from"], "Immune panel", "{p}");
    assert_eq!(p["draft"]["new"], 0, "{p}");
    assert_eq!(names(&h), OURS);
    let e = by(
        &mut h,
        Source::Agent,
        "channels.clean-names",
        json!({"action": "apply"}),
    )
    .unwrap_err();
    assert!(e.contains("person's"), "{e}");
    run(&mut h, "channels.clean-names", json!({"action": "apply"}));
    assert_eq!(names(&h)[0], "DAPI 1");

    // A newer draft waits beside the approved names, and going back to them
    // is one step.
    let newer = text.replace("Immune cells", "All immune cells");
    by(
        &mut h,
        Source::Agent,
        "mapping.draft",
        json!({"text": newer}),
    )
    .unwrap();
    let seen = run(&mut h, "mapping.inspect", json!({}));
    assert_eq!(seen["saved_panels"].as_array().unwrap().len(), 1, "{seen}");
    run(&mut h, "mapping.discard", json!({}));
    let p = run(&mut h, "channels.clean-names", json!({}));
    assert_eq!(p["state"], "on", "{p}");

    // The next batch, in a project of its own, has one more channel.
    run(&mut h, "project.new", json!({"name": "Batch 2"}));
    let ids = slide_ids(&run(&mut h, "project.add-slides", json!({"paths": [c, d]})));
    run(&mut h, "project.open-slide", json!({"slide": ids[0]}));
    let e = run_err(&mut h, "channels.clean-names");
    assert!(e.contains("no mapping"), "{e}");
    let r = run(&mut h, "mapping.reuse", json!({}));
    assert_eq!(r["panel"], "Immune panel", "{r}");
    assert_eq!(r["project"], "Batch 1", "{r}");
    assert_eq!(r["new_channels"], json!(["CD3"]), "{r}");
    let p = run(&mut h, "channels.clean-names", json!({}));
    assert_eq!(p["state"], "draft", "{p}");
    assert_eq!(p["channels"][4]["shows"], "Immune cells", "{p}");
    assert_eq!(p["channels"][5]["new"], true, "{p}");
    h.get_by_label("Review…").click();
    settle(&mut h);
    snapshot(&mut h, "mapping_panel_window");
    h.get_by_label("Approve for this slide").click();
    settle(&mut h);
    assert_eq!(names(&h)[5], "CD3");

    // An accession number in a channel's name: the agent gets a word for
    // it, and its draft is saved under the real one.
    run(&mut h, "project.open-slide", json!({"slide": ids[1]}));
    let seen = by(&mut h, Source::Agent, "mapping.inspect", json!({})).unwrap();
    assert_eq!(seen["withheld_names"], 1, "{seen}");
    let start = by(&mut h, Source::Agent, "mapping.draft", json!({})).unwrap();
    assert_eq!(start["from_panel"], "Immune panel", "{start}");
    let text = start["text"].as_str().unwrap().replace(
        "source = \"withheld-1\"\n",
        "source = \"withheld-1\"\nmarker = \"cd20\"\n",
    );
    let saved = by(
        &mut h,
        Source::Agent,
        "mapping.draft",
        json!({"text": text}),
    )
    .unwrap();
    let sheet = by(&mut h, Source::Agent, "channels.clean-names", json!({})).unwrap();
    for v in [&seen, &start, &saved, &sheet] {
        assert!(!v.to_string().contains("01234"), "{v}");
    }
    let p = run(&mut h, "channels.clean-names", json!({}));
    assert_eq!(p["channels"][5]["published"], "CD20 S24-01234", "{p}");
}

fn run_err(h: &mut Harness<'_, ViewerApp>, id: &str) -> String {
    by(h, Source::User, id, json!({})).unwrap_err()
}
