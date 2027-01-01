//! The PHI decision sheet clicked through as a person would, on a small
//! synthetic slide with made-up PHI: the real values show to the reviewer,
//! field names are readable, answers are saved as they are clicked and
//! survive a restart, Send for a second look shows that it happened, and
//! Sign off sets the PHI status. See `docs/review.md`.

use crate::common;

use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use patina_app::{Source, StartOptions, ViewerApp};
use patina_phi::synth::{Page, Tag, aperio_description, write_tiff};
use serde_json::{Value, json};

fn harness(options: StartOptions) -> Harness<'static, ViewerApp> {
    Harness::builder()
        // Tall enough for a sheet whose answered sections stay open.
        .with_size(egui::vec2(1348.0, 1400.0)) // 1280 plus the place rail
        .with_pixels_per_point(1.0)
        .wgpu_setup(common::shared_gpu())
        .build_eframe(move |cc| ViewerApp::new(cc, options.clone()))
}

fn settle(h: &mut Harness<'_, ViewerApp>) {
    for _ in 0..4000 {
        h.step();
        if h.state().is_settled() && !h.state().automation_busy() {
            h.run_steps(4);
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    panic!("viewer did not settle: {}", h.state().state_json());
}

fn run(h: &mut Harness<'_, ViewerApp>, id: &str, args: Value) -> Value {
    h.state_mut()
        .invoke(id, &args, Source::Agent)
        .unwrap_or_else(|e| panic!("{id}: {e}"))
}

fn person(h: &mut Harness<'_, ViewerApp>, id: &str, args: Value) -> Value {
    h.state_mut()
        .invoke(id, &args, Source::User)
        .unwrap_or_else(|e| panic!("{id}: {e}"))
}

fn review_pair(h: &mut Harness<'_, ViewerApp>, key: &str) -> Option<String> {
    let s = run(h, "project.slide", json!({ "slide": "fake-phi.tif" }));
    s["metadata"]
        .as_array()?
        .iter()
        .find(|kv| kv["source"] == "review" && kv["key"] == key)
        .and_then(|kv| kv["value"].as_str().map(str::to_owned))
}

/// A 512 x 512 tiled TIFF with made-up PHI in its metadata: an Aperio-style
/// description (date, a scanner S/N, a user), the scan date tag and a
/// vendor private tag.
fn fake_slide(dir: &std::path::Path) -> String {
    let path = dir.join("fake-phi.tif");
    let desc = aperio_description(&[
        ("AppMag", "20"),
        ("MPP", "0.4990"),
        ("Date", "12/01/26"),
        ("S/N", "SS7788"),
        ("User", "Jane Testperson"),
    ]);
    let mut rgb = vec![0u8; 512 * 512 * 3];
    for (i, p) in rgb.chunks_mut(3).enumerate() {
        let (x, y) = (i % 512, i / 512);
        p.copy_from_slice(&[200 - (x / 8) as u8, 150, 180 - (y / 8) as u8]);
    }
    let page = Page {
        width: 512,
        height: 512,
        rgb,
        tags: vec![
            Tag::Ascii(270, desc),
            Tag::Ascii(306, "2026:12:01 10:30:00".into()),
            Tag::Ascii(40001, "MRN 4455667".into()),
        ],
        tile: Some(256),
    };
    write_tiff(&path, &[page]).unwrap();
    path.to_string_lossy().into_owned()
}

/// Open the project and the slide, and wait for the PHI check.
fn open(h: &mut Harness<'_, ViewerApp>) {
    run(h, "project.open", json!({ "path": "Fake PHI" }));
    run(h, "project.open-slide", json!({ "slide": "fake-phi.tif" }));
    settle(h);
}

#[test]
fn a_person_clicks_through_the_decision_sheet() {
    let dir = tempfile::tempdir().unwrap();
    let file = fake_slide(dir.path());
    let options = StartOptions {
        config_dir: Some(dir.path().join("config")),
        ..Default::default()
    };
    let mut h = harness(options.clone());
    settle(&mut h);
    run(&mut h, "project.new", json!({ "name": "Fake PHI" }));
    run(&mut h, "project.add-slides", json!({ "paths": [file] }));
    // The PHI check runs on new slides in the background.
    for _ in 0..600 {
        settle(&mut h);
        let s = run(&mut h, "project.slide", json!({ "slide": "fake-phi.tif" }));
        if s.to_string().contains("PHI report") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    open(&mut h);
    let sheet = run(&mut h, "review.sheet", json!({}));
    let total = sheet["outcome"]["total"].as_u64().unwrap();
    assert!(total >= 3, "{sheet}");

    // Readable names, the S/N key whole, and the real values for the
    // person (the agent's sheet keeps them masked).
    for title in [
        "Scan date and time (TIFF tag 306)",
        "S/N",
        "Vendor private tag 40001",
    ] {
        assert!(
            h.query_by_label_contains(title).is_some(),
            "{title}: {sheet}"
        );
    }
    for real in ["2026:12:01 10:30:00", "SS7788", "MRN 4455667"] {
        // A question covering several fields of one kind shows each value.
        assert!(
            h.query_by_label_contains(real).is_some(),
            "{real} not shown"
        );
        assert!(!sheet.to_string().contains(real), "agent sees {real}");
    }
    assert!(h.query_by_label_contains("saved as you click").is_some());

    // Answer the first item by clicking.
    h.get_all_by_label("PHI: strip").next().unwrap().click();
    settle(&mut h);
    let sheet = run(&mut h, "review.sheet", json!({}));
    assert_eq!(sheet["outcome"]["answered"], 1, "{sheet}");

    // Answers are saved: a restart finds them.
    drop(h);
    let mut h = harness(options.clone());
    settle(&mut h);
    open(&mut h);
    let sheet = run(&mut h, "review.sheet", json!({}));
    assert_eq!(sheet["outcome"]["answered"], 1, "after a restart: {sheet}");

    // Answer the rest, one of them Unsure (clicked).
    let items = sheet["items"].as_array().unwrap().clone();
    for i in items.iter().skip(1).take(items.len() - 2) {
        let a = i["choices"][1].as_str().unwrap();
        person(
            &mut h,
            "review.answer",
            json!({"key": i["key"], "answer": a}),
        );
    }
    settle(&mut h);
    h.get_all_by_label("Unsure").last().unwrap().click();
    settle(&mut h);
    let sheet = run(&mut h, "review.sheet", json!({}));
    assert_eq!(sheet["outcome"]["unsure"], 1, "{sheet}");
    // Sign off is held back, and the panel says which item is why.
    assert!(h.get_by_label("Sign off").accesskit_node().is_disabled());
    assert!(h.query_by_label_contains("Unsure: ").is_some());

    // The note is kept when the box loses focus.
    h.get_by_label("Note").click();
    h.run_steps(2);
    h.get_by_label("Note").type_text("Label looks hand-written");
    h.run_steps(2);
    h.get_by_label("PHI review").click();
    settle(&mut h);
    assert_eq!(
        review_pair(&mut h, "review.note").as_deref(),
        Some("Label looks hand-written")
    );

    // Send for a second look: it says so, and the status stays flagged.
    h.get_by_label("Send for a second look").click();
    settle(&mut h);
    assert!(h.query_by_label("Sent for a second look").is_some());
    assert_eq!(
        review_pair(&mut h, "review.decision").as_deref(),
        Some("unsure")
    );
    let st = run(&mut h, "phi.status", json!({}));
    assert_eq!(st["slides"][0]["phi"], "flagged", "{st}");
    let w = run(&mut h, "work.list", json!({ "refresh": true }));
    assert_eq!(w["local"]["items"][0]["stage"], "second_look", "{w}");

    // Settle the unsure item, then Sign off. Under its items the section
    // says how far it is: unsure, still open, then done and what is next.
    let last = items.last().unwrap();
    let n = items
        .iter()
        .filter(|i| i["section"] == last["section"])
        .count();
    assert!(
        h.query_by_label(&format!("{n} of {n} answered, 1 unsure"))
            .is_some()
    );
    let answer = |h: &mut Harness<'_, ViewerApp>, a: Value| {
        person(h, "review.answer", json!({"key": last["key"], "answer": a}));
        settle(h);
    };
    answer(&mut h, Value::Null);
    assert!(h.query_by_label_contains("Done: ").is_none());
    answer(&mut h, last["choices"][1].clone());
    assert!(
        h.query_by_label(&format!("Done: {n} of {n} answered"))
            .is_some()
    );
    assert!(h.query_by_label("Next: Sign off").is_some());
    h.get_by_label("Sign off").click();
    settle(&mut h);
    assert!(h.query_by_label("Signed off:").is_some());
    // The first field was stripped, so the slide contains PHI and needs a
    // de-identified copy.
    let st = run(&mut h, "phi.status", json!({}));
    assert_eq!(st["slides"][0]["phi"], "contains_phi", "{st}");

    // Make the shared copy by clicking: what was stripped is gone from
    // the file, the original is untouched, and the copy is deidentified.
    let original = std::fs::read(&file).unwrap();
    let answers: Vec<(String, String)> = run(&mut h, "review.sheet", json!({}))["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| {
            (
                i["key"].as_str().unwrap().to_owned(),
                i["answer"].as_str().unwrap_or("").to_owned(),
            )
        })
        .collect();
    assert!(h.query_by_label("Shared copy").is_some());
    h.get_by_label("Make de-identified copy").click();
    settle(&mut h);
    assert!(h.query_by_label("De-identified copy made").is_some());
    let copy_id = review_pair(&mut h, "review.copy_slide").expect("copy named on the original");
    let list = run(&mut h, "project.list-slides", json!({}));
    let copy = list["slides"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == copy_id.as_str())
        .unwrap_or_else(|| panic!("no copy in {list}"))
        .clone();
    let copy_path = copy["uri"].as_str().unwrap().to_owned();
    assert!(
        copy["name"].as_str().unwrap().starts_with("deid-"),
        "{copy}"
    );
    assert_eq!(std::fs::read(&file).unwrap(), original, "original changed");
    let bytes = std::fs::read(&copy_path).unwrap();
    let has = |v: &str| bytes.windows(v.len()).any(|w| w == v.as_bytes());
    let real = [
        ("tag 306", "2026:12:01 10:30:00"),
        ("aperio/S/N", "SS7788"),
        ("tag 40001", "MRN 4455667"),
        ("aperio/User", "Jane Testperson"),
        ("aperio/Date", "12/01/26"),
    ];
    let mut stripped = 0;
    for (k, a) in &answers {
        if a != "strip" {
            continue;
        }
        if let Some((_, v)) = real.iter().find(|(end, _)| k.ends_with(end)) {
            assert!(!has(v), "{k} was stripped but {v} is in the copy");
            stripped += 1;
        }
    }
    assert!(stripped >= 1, "{answers:?}");
    // What the reviewer kept comes across, as the copy's original metadata.
    let mut kept = 0;
    for (k, a) in &answers {
        if a == "keep"
            && let Some((_, v)) = real.iter().find(|(end, _)| k.ends_with(end))
        {
            assert!(has(v), "{k} was kept but {v} is not in the copy");
            kept += 1;
        }
    }
    assert!(kept >= 1, "{answers:?}");
    assert!(has("openmicroscopy.org/OriginalMetadata"));
    // The file's name, which the check flags, does not come across.
    assert!(!has("fake-phi"));
    let st = run(&mut h, "phi.status", json!({}));
    let copy_status = st["slides"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["slide"] == copy_id.as_str())
        .unwrap_or_else(|| panic!("{st}"))["phi"]
        .clone();
    assert_eq!(copy_status, "deidentified", "{st}");
    // N78: the copy is not another case of the review: My work still has
    // the one case of one slide, signed off.
    let w = run(&mut h, "work.list", json!({ "refresh": true }));
    let items = w["local"]["items"].as_array().unwrap();
    assert_eq!(items.len(), 1, "{w}");
    assert_eq!(items[0]["total"], 1, "{w}");
    assert_eq!(w["local"]["counts"]["done"], 1, "{w}");

    // Open copy shows it, and says what it is.
    h.get_by_label("Open copy").click();
    settle(&mut h);
    assert_eq!(
        h.state().state_json()["project"]["open_slide"],
        copy_id.as_str()
    );
    assert!(h.query_by_label("This is a de-identified copy").is_some());
    // The reviewer's answers came with it, so nothing is left to answer.
    let sheet = run(&mut h, "review.sheet", json!({}));
    assert_eq!(
        sheet["outcome"]["answered"], sheet["outcome"]["total"],
        "{sheet}"
    );
    // #734: nobody answered or signed anything on the copy, and it says so.
    assert!(sheet["outcome"]["total"].as_u64().unwrap() > 0, "{sheet}");
    assert_eq!(
        sheet["outcome"]["not_by_person"], sheet["outcome"]["total"],
        "{sheet}"
    );
    assert_eq!(sheet["copy"]["signed_itself"], false, "{sheet}");
    assert!(sheet["copy"]["signed_by"].is_string(), "{sheet}");
    assert!(sheet["copy"]["signed_at"].is_string(), "{sheet}");
    assert!(sheet["signed_off"]["by"].is_null(), "{sheet}");
    assert!(h.query_by_label("Signed off:").is_none());
    assert!(h.query_by_label_contains(" answered.").is_none());
    assert!(h.query_by_label_contains(", none answered here.").is_some());
    assert!(
        h.query_by_label_contains("Copied from a slide signed off by ")
            .is_some()
    );
    if let Some(out) = std::env::var_os("PATINA_SCREENSHOT_DIR") {
        let out = std::path::PathBuf::from(out);
        std::fs::create_dir_all(&out).unwrap();
        h.render()
            .unwrap()
            .save(out.join("deidentified-copy.png"))
            .unwrap();
    }

    // #1143: the sign-off is withdrawn, so what it made isn't to be shared
    // any more. The copy says so on its sheet, in the list and to an agent,
    // and goes on saying it once there is a newer one.
    let standing = |h: &mut Harness<'_, ViewerApp>, id: &str| {
        let st = run(h, "phi.status", json!({}));
        let rows = st["slides"].as_array().unwrap().clone();
        let row = rows.into_iter().find(|s| s["slide"] == id);
        row.unwrap_or_else(|| panic!("no {id} in {st}"))["standing"].clone()
    };
    assert_eq!(standing(&mut h, &copy_id), "deidentified");
    run(
        &mut h,
        "project.open-slide",
        json!({ "slide": "fake-phi.tif" }),
    );
    settle(&mut h);
    withdraw_by_hand(&mut h, "A field was kept by mistake");
    assert_eq!(standing(&mut h, &copy_id), "out_of_date_copy");
    // The window says so at once, not only once something else reads the
    // project again.
    run(&mut h, "project.open-slide", json!({ "slide": copy_id }));
    settle(&mut h);
    assert!(h.query_by_label("Out of date, don't share").is_some());
    assert!(h.query_by_label("This is a de-identified copy").is_none());
    run(
        &mut h,
        "project.open-slide",
        json!({ "slide": "fake-phi.tif" }),
    );
    settle(&mut h);
    person(&mut h, "review.sign-off", json!({}));
    settle(&mut h);
    let made = person(&mut h, "review.make-copy", json!({}));
    settle(&mut h);
    let newer = review_pair(&mut h, "review.copy_slide").expect("the newer copy");
    assert_ne!(newer, copy_id, "{made}");
    assert_eq!(standing(&mut h, &copy_id), "out_of_date_copy");
    assert_eq!(standing(&mut h, &newer), "deidentified");
    run(&mut h, "project.open-slide", json!({ "slide": copy_id }));
    settle(&mut h);
    assert!(h.query_by_label("Out of date, don't share").is_some());
    assert!(h.query_by_label("This is a de-identified copy").is_none());
    if let Some(out) = std::env::var_os("PATINA_SCREENSHOT_DIR") {
        let out = std::path::PathBuf::from(out);
        h.render()
            .unwrap()
            .save(out.join("out-of-date-copy.png"))
            .unwrap();
    }
    run(&mut h, "project.open-slide", json!({ "slide": newer }));
    settle(&mut h);
    assert!(h.query_by_label("This is a de-identified copy").is_some());
    assert!(h.query_by_label("Out of date, don't share").is_none());

    // #1222: a copy made by someone else offers this person a second check,
    // until it is out of date. Then it says so where it is seen first.
    run(
        &mut h,
        "project.open-slide",
        json!({ "slide": "fake-phi.tif" }),
    );
    settle(&mut h);
    run(&mut h, "review.make-copy", json!({}));
    settle(&mut h);
    let theirs = review_pair(&mut h, "review.copy_slide").expect("the agent's copy");
    run(&mut h, "project.open-slide", json!({ "slide": theirs }));
    settle(&mut h);
    assert!(h.query_by_label("Confirm sign-off").is_some());
    run(
        &mut h,
        "project.open-slide",
        json!({ "slide": "fake-phi.tif" }),
    );
    settle(&mut h);
    withdraw_by_hand(&mut h, "Another field was kept by mistake");
    h.set_size(egui::vec2(1280.0, 800.0));
    run(&mut h, "project.open-slide", json!({ "slide": theirs }));
    settle(&mut h);
    assert!(h.query_by_label("Confirm sign-off").is_none());
    assert!(h.query_by_label("Second check").is_none());
    let heading = h.get_by_label("PHI review").rect();
    let warning = h.get_by_label("Out of date, don't share").rect();
    assert!(
        warning.top() - heading.bottom() < 60.0 && warning.bottom() < 800.0,
        "{warning:?} is not under the heading {heading:?}"
    );
    for verdict in ["confirm", "send_back"] {
        let args = json!({ "verdict": verdict, "note": "Looks fine" });
        let e = h
            .state_mut()
            .invoke("review.second-check", &args, Source::User)
            .unwrap_err();
        assert!(e.contains("out of date"), "{e}");
    }
}

/// A slide the PHI check boxed writing on, as on the user's Mac: answer
/// every item, marks included, then click Sign off.
#[test]
fn sign_off_works_on_a_checked_slide_with_marks() {
    let dir = tempfile::tempdir().unwrap();
    let truth =
        patina_phi::corpus::make(&dir.path().join("slides"), 6, 7).expect("synthetic slides");
    let options = StartOptions {
        config_dir: Some(dir.path().join("config")),
        ..Default::default()
    };
    let mut h = harness(options);
    settle(&mut h);
    run(&mut h, "project.new", json!({ "name": "PHI demo" }));
    let paths: Vec<String> = truth
        .iter()
        .map(|t| t.file.to_string_lossy().into_owned())
        .collect();
    run(&mut h, "project.add-slides", json!({ "paths": paths }));
    let mut marked = None;
    for _ in 0..600 {
        settle(&mut h);
        let list = run(&mut h, "project.list-slides", json!({}));
        let slides = list["slides"].as_array().unwrap().clone();
        let done = slides.iter().all(|s| s.to_string().contains("PHI report"));
        if done {
            marked = slides
                .into_iter()
                .find(|s| s["annotation_counts"]["Candidate"].as_u64().unwrap_or(0) > 0);
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let marked = marked.expect("a slide with Candidate boxes");
    run(
        &mut h,
        "project.open-slide",
        json!({ "slide": marked["id"] }),
    );
    settle(&mut h);
    let sheet = run(&mut h, "review.sheet", json!({}));
    let items = sheet["items"].as_array().unwrap().clone();
    assert!(
        items
            .iter()
            .any(|i| i["key"].as_str().unwrap().starts_with("mark:")),
        "{sheet}"
    );
    for i in &items {
        // Keep / pen mark / dismiss: the second choice, never unsure.
        person(
            &mut h,
            "review.answer",
            json!({"key": i["key"], "answer": i["choices"][1]}),
        );
    }
    settle(&mut h);
    let sheet = run(&mut h, "review.sheet", json!({}));
    assert_eq!(
        sheet["outcome"]["answered"], sheet["outcome"]["total"],
        "{sheet}"
    );
    // Answered sections stay open, so the button may be further down.
    h.get_by_label("Sign off").scroll_to_me();
    h.run_steps(3);
    h.get_by_label("Sign off").click();
    settle(&mut h);
    let notice = h.state().state_json();
    assert!(h.query_by_label("Signed off:").is_some(), "{notice}");
    let st = run(&mut h, "phi.status", json!({}));
    let mine = st["slides"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["slide"] == marked["id"])
        .unwrap()
        .clone();
    assert_eq!(mine["phi"], "contains_phi", "{st}");

    // #1113: a sign-off made by mistake is withdrawn on the sheet.
    withdraw_by_hand(&mut h, "Signed the wrong slide");
    let sheet = run(&mut h, "review.sheet", json!({}));
    assert_eq!(
        sheet["outcome"]["answered"], sheet["outcome"]["total"],
        "the answers stay: {sheet}"
    );
    let st = run(&mut h, "phi.status", json!({}));
    let rows = st["slides"].as_array().unwrap();
    let mine = rows.iter().find(|s| s["slide"] == marked["id"]).unwrap();
    assert_eq!(mine["phi"], "flagged", "{st}");
    // Signed off again, the record still has the first one.
    person(&mut h, "review.sign-off", json!({}));
    settle(&mut h);
    let sheet = run(&mut h, "review.sheet", json!({}));
    assert!(sheet["signed_off"].is_object(), "{sheet}");
    assert_eq!(sheet["withdrawn"][0]["reason"], "Signed the wrong slide");
    assert!(
        h.query_by_label_contains("Reason: Signed the wrong slide")
            .is_some()
    );
}

/// Press Withdraw sign-off on the open slide's sheet and give `reason`.
fn withdraw_by_hand(h: &mut Harness<'_, ViewerApp>, reason: &str) {
    // After a sign-off the panel shows its end, where the copy is made.
    h.get_by_label("Withdraw sign-off…").scroll_to_me();
    h.run_steps(3);
    h.get_by_label("Withdraw sign-off…").click();
    settle(h);
    let button = h.get_by_label("Withdraw sign-off");
    assert!(button.accesskit_node().is_disabled(), "no reason yet");
    h.get_by_label("Reason").click();
    h.run_steps(2);
    h.get_by_label("Reason").type_text(reason);
    h.run_steps(2);
    h.get_by_label("Withdraw sign-off").click();
    settle(h);
    assert!(h.query_by_label("Signed off:").is_none());
    assert!(h.query_by_label("Sign-off withdrawn").is_some());
    let line = format!("Reason: {reason}");
    assert!(h.query_by_label_contains(&line).is_some());
}

/// Triage as an agent then a person would do it: the agent suggests an
/// answer (and may not accept it), the person sees the suggestion and
/// accepts it by clicking; a second slide the check found nothing on is
/// signed off from My work with one click.
#[test]
fn a_person_accepts_suggestions_and_signs_off_clean_slides() {
    let dir = tempfile::tempdir().unwrap();
    let file = fake_slide(dir.path());
    let plain = dir.path().join("plain.tif");
    write_tiff(&plain, &[Page::grey(256, 256, vec![])]).unwrap();
    let options = StartOptions {
        config_dir: Some(dir.path().join("config")),
        ..Default::default()
    };
    let mut h = harness(options);
    settle(&mut h);
    run(&mut h, "project.new", json!({ "name": "Fake PHI" }));
    run(
        &mut h,
        "project.add-slides",
        json!({ "paths": [file, plain.to_string_lossy()] }),
    );
    for _ in 0..600 {
        settle(&mut h);
        let a = run(&mut h, "project.slide", json!({ "slide": "fake-phi.tif" }));
        let b = run(&mut h, "project.slide", json!({ "slide": "plain.tif" }));
        if a.to_string().contains("PHI report") && b.to_string().contains("PHI report") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    open(&mut h);
    let sheet = run(&mut h, "review.sheet", json!({}));
    let first = sheet["items"][0].clone();
    let key = first["key"].as_str().unwrap().to_owned();

    // The agent's triage shows at the top of the sheet and answers nothing.
    let id = sheet["slide"]["id"].as_str().unwrap().to_owned();
    run(
        &mut h,
        "review.triage",
        json!({"slides": [{"slide": id, "tier": "text", "why": "a label by the edge"}],
            "case": "fake-phi.tif", "summary": "One labelled slide",
            "agent": "triage-bot", "model": "m1", "prompt_version": "v3"}),
    );
    settle(&mut h);
    let after = run(&mut h, "review.sheet", json!({}));
    assert_eq!(after["triage"]["tier"], "text", "{after}");
    assert_eq!(after["triage"]["agent"], "triage-bot", "{after}");
    assert_eq!(after["outcome"], sheet["outcome"], "{after}");
    assert!(h.query_by_label("Agent's triage: Writing").is_some());
    assert!(h.query_by_label("a label by the edge").is_some());
    assert!(h.query_by_label("Case: One labelled slide").is_some());
    assert!(
        h.query_by_label_contains("triage-bot (m1, prompt v3)")
            .is_some()
    );

    // The agent suggests; a suggestion is not an answer, and accepting is
    // the person's.
    let out = run(
        &mut h,
        "review.suggest",
        json!({"suggestions": [{"key": key, "answer": "strip", "why": "looks like a scan date"}]}),
    );
    assert_eq!(out["outcome"]["suggested"], 1, "{out}");
    assert_eq!(out["outcome"]["answered"], 0, "{out}");
    assert!(
        h.state_mut()
            .invoke("review.accept-suggestions", &json!({}), Source::Agent)
            .is_err()
    );
    settle(&mut h);
    assert!(h.query_by_label("Suggested: PHI: strip").is_some());
    assert!(h.query_by_label("looks like a scan date").is_some());
    h.get_by_label("Accept 1 suggested answer").click();
    settle(&mut h);
    let sheet = run(&mut h, "review.sheet", json!({}));
    assert_eq!(sheet["outcome"]["answered"], 1, "{sheet}");
    assert_eq!(sheet["items"][0]["answer"], "strip", "{sheet}");
    assert!(h.query_by_label("Suggested: PHI: strip").is_none());

    // The plain slide's sheet is empty: My work signs it off in one go.
    let st = run(&mut h, "phi.status", json!({}));
    let phi = |st: &Value, name: &str| {
        st["slides"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["name"] == name)
            .map(|s| s["phi"].clone())
            .unwrap_or_else(|| panic!("{st}"))
    };
    assert_eq!(phi(&st, "plain.tif"), "no_findings", "{st}");
    assert!(
        h.state_mut()
            .invoke("review.sign-off-clean", &json!({}), Source::Agent)
            .is_err()
    );
    run(
        &mut h,
        "project.tag",
        json!({ "slides": ["plain.tif"], "add": ["before"] }),
    );
    run(&mut h, "work.list", json!({ "refresh": true }));
    run(&mut h, "workflow.my-work", json!({}));
    settle(&mut h);
    h.get_by_label("Sign off 1 slide with nothing found")
        .click();
    settle(&mut h);
    let st = run(&mut h, "phi.status", json!({}));
    assert_eq!(phi(&st, "plain.tif"), "deidentified", "{st}");
    assert_ne!(phi(&st, "fake-phi.tif"), "deidentified", "{st}");
    assert!(
        h.query_by_label("Sign off 1 slide with nothing found")
            .is_none()
    );

    // #1113: Undo right after it says how a sign-off is withdrawn, and does
    // not undo the tag that came before.
    let slide = json!({ "slide": "plain.tif" });
    let list = run(&mut h, "project.slide", slide.clone());
    assert!(list.to_string().contains("before"), "{list}");
    let undo = |h: &mut Harness<'_, ViewerApp>, who| {
        let done = h.state_mut().invoke("edit.undo", &json!({}), who);
        settle(h);
        done
    };
    for who in [Source::Agent, Source::User] {
        let e = undo(&mut h, who).unwrap_err();
        assert!(e.contains("press Withdraw sign-off"), "{e}");
    }
    let list = run(&mut h, "project.slide", slide.clone());
    assert!(list.to_string().contains("before"), "{list}");
    // Pressed again, it goes on to the change before.
    undo(&mut h, Source::User).unwrap();
    let list = run(&mut h, "project.slide", slide.clone());
    assert!(!list.to_string().contains("before"), "{list}");

    run(&mut h, "project.open-slide", slide);
    settle(&mut h);
    let args = json!({ "reason": "not mine to withdraw" });
    let agent = h
        .state_mut()
        .invoke("review.withdraw", &args, Source::Agent);
    assert!(agent.unwrap_err().contains("person"));
    withdraw_by_hand(&mut h, "Pressed it too early");
    let st = run(&mut h, "phi.status", json!({}));
    assert_eq!(phi(&st, "plain.tif"), "flagged", "{st}");
    let e = undo(&mut h, Source::User).unwrap_err();
    assert!(e.contains("off again"), "{e}");
    // It waits for a look of its own, not the next sign-off of many.
    let together = "Sign off 1 slide with nothing found";
    assert!(h.query_all_by_label("My work").count() > 0);
    assert!(h.query_by_label(together).is_none());
    let out = person(&mut h, "review.sign-off-clean", json!({}));
    assert_eq!(out["signed"], 0, "{out}");
    assert!(out.to_string().contains("was withdrawn"), "{out}");
    h.get_by_label("Sign off").click();
    settle(&mut h);
    assert!(h.query_by_label("Signed off:").is_some());
}

/// N79: on a sheet tall enough to scroll, scrolled to its end, answering
/// the last item clears "Sign off needs every item answered"; Sign off
/// must stay where it was, so the click aimed at it lands on it (it used
/// to move about 35 px and the click went to the Note box).
#[test]
fn sign_off_stays_put_when_the_last_item_is_answered() {
    let dir = tempfile::tempdir().unwrap();
    let file = fake_slide(dir.path());
    let options = StartOptions {
        config_dir: Some(dir.path().join("config")),
        ..Default::default()
    };
    // Short, so the side panel scrolls.
    let mut h = Harness::builder()
        .with_size(egui::vec2(1348.0, 1000.0))
        .with_pixels_per_point(1.0)
        .wgpu_setup(common::shared_gpu())
        .build_eframe(move |cc| ViewerApp::new(cc, options.clone()));
    settle(&mut h);
    run(&mut h, "project.new", json!({ "name": "Fake PHI" }));
    run(&mut h, "project.add-slides", json!({ "paths": [file] }));
    for _ in 0..600 {
        settle(&mut h);
        let s = run(&mut h, "project.slide", json!({ "slide": "fake-phi.tif" }));
        if s.to_string().contains("PHI report") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    open(&mut h);
    let sheet = run(&mut h, "review.sheet", json!({}));
    let items = sheet["items"].as_array().unwrap().clone();
    assert!(items.len() >= 3, "{sheet}");
    // Every item but the last answered.
    for i in items.iter().take(items.len() - 1) {
        person(
            &mut h,
            "review.answer",
            json!({"key": i["key"], "answer": i["choices"][1]}),
        );
    }
    settle(&mut h);
    assert!(
        h.query_by_label_contains("Sign off needs every item")
            .is_some()
    );
    // Scroll the panel to its end, as a person reaching for Sign off does.
    let at = egui::pos2(h.get_by_label("Note").rect().center().x, 400.0);
    h.event(egui::Event::PointerMoved(at));
    h.step();
    for _ in 0..10 {
        h.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -400.0),
            phase: egui::TouchPhase::Move,
            modifiers: egui::Modifiers::NONE,
            source: egui::MouseWheelSource::Wheel,
        });
        h.step();
    }
    settle(&mut h);
    let before = h.get_by_label("Sign off").rect();
    let note_before = h.get_by_label("Note").rect();
    assert!(
        before.bottom() <= 1000.0,
        "Sign off not in view: {before:?}"
    );
    // The last answer, clicked: the line saying what is missing goes.
    // The last item's answers are the last row of answer buttons above
    // Note: click the first of them that is not Unsure.
    let note_top = note_before.top();
    let mut buttons: Vec<(egui::Rect, String)> = h
        .get_all_by_role(egui::accesskit::Role::Button)
        .filter_map(|n| Some((n.rect(), n.accesskit_node().label()?)))
        .filter(|(r, _)| r.bottom() < note_top && r.top() > 30.0)
        .collect();
    buttons.sort_by(|a, b| {
        a.0.top()
            .total_cmp(&b.0.top())
            .then(a.0.left().total_cmp(&b.0.left()))
    });
    let row_top = buttons
        .iter()
        .filter(|(_, l)| l == "Unsure")
        .map(|(r, _)| r.top())
        .next_back()
        .expect("an Unsure button");
    let (r, label) = buttons
        .iter()
        .find(|(r, l)| (r.top() - row_top).abs() < 1.0 && l != "Unsure" && l != "Show")
        .cloned()
        .expect("an answer on the last item");
    h.get_all_by_label(&label)
        .find(|n| n.rect() == r)
        .unwrap()
        .click();
    settle(&mut h);
    let sheet = run(&mut h, "review.sheet", json!({}));
    assert_eq!(
        sheet["outcome"]["answered"], sheet["outcome"]["total"],
        "{sheet}"
    );
    assert!(
        h.query_by_label_contains("Sign off needs every item")
            .is_none()
    );
    let after = h.get_by_label("Sign off").rect();
    assert!(
        (after.top() - before.top()).abs() < 0.5,
        "Sign off moved from {before:?} to {after:?}"
    );
    assert!((h.get_by_label("Note").rect().top() - note_before.top()).abs() < 0.5);
    // And the click aimed at it signs off.
    assert!(!h.get_by_label("Sign off").accesskit_node().is_disabled());
    h.get_by_label("Sign off").click();
    settle(&mut h);
    assert!(h.query_by_label("Signed off:").is_some());
}

/// Ask for a picture as an agent does and drive the frames as `--headless`
/// does. `drawn` sees the frame that is the picture.
fn agent_shot(
    h: &mut Harness<'_, ViewerApp>,
    args: Value,
    drawn: impl FnOnce(&Harness<'_, ViewerApp>),
) -> Value {
    let (tx, rx) = std::sync::mpsc::channel();
    let ask = h.state_mut().agent_channel();
    let cmd = patina_app::mcp::to_cmd("screenshot", &args, &[]).unwrap();
    ask.send((cmd, Some(tx.into()))).unwrap();
    let mut drawn = Some(drawn);
    for _ in 0..4000 {
        h.step();
        if h.state().wants_render() {
            drawn.take().expect("one picture")(h);
            let img = h.render().unwrap();
            let size = [img.width() as usize, img.height() as usize];
            let img = egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw());
            h.state_mut().deliver_render(img);
        }
        if let Ok(reply) = rx.try_recv() {
            return patina_app::mcp::call_result("screenshot", &reply);
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    panic!("no picture");
}

/// An agent's picture of the whole window: everything the person sees, on
/// any screen, but with the decision sheet's real values masked and label
/// and macro images covered, and the person's own view back afterwards.
#[test]
fn an_agents_window_picture_hides_what_the_sheet_shows_the_person() {
    use base64::Engine;
    let dir = tempfile::tempdir().unwrap();
    let file = fake_slide(dir.path());
    let mut h = harness(StartOptions {
        config_dir: Some(dir.path().join("config")),
        headless: true,
        ..Default::default()
    });
    settle(&mut h);

    // Home, with no slide open: a window picture, but no canvas.
    let r = agent_shot(&mut h, json!({ "window": true }), |_| {});
    assert_eq!(r["content"][0]["type"], "image", "{r}");
    let meta: Value = serde_json::from_str(r["content"][1]["text"].as_str().unwrap()).unwrap();
    assert_eq!(meta["width"], 1348, "{meta}");
    assert_eq!(meta["height"], 1400, "{meta}");
    assert_eq!(meta["canvas"], Value::Null, "{meta}");
    assert_eq!(meta["settled"], true, "{meta}");

    run(&mut h, "project.new", json!({ "name": "Fake PHI" }));
    run(&mut h, "project.add-slides", json!({ "paths": [file] }));
    for _ in 0..600 {
        settle(&mut h);
        let s = run(&mut h, "project.slide", json!({ "slide": "fake-phi.tif" }));
        if s.to_string().contains("PHI report") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    open(&mut h);
    let real = ["2026:12:01 10:30:00", "SS7788", "MRN 4455667"];
    let shown = |h: &Harness<'_, ViewerApp>| real.map(|v| h.query_by_label_contains(v).is_some());
    assert_eq!(shown(&h), [true; 3], "the person reads the real values");

    let r = agent_shot(&mut h, json!({ "window": true }), |h| {
        assert_eq!(shown(h), [false; 3], "the agent must not");
        assert!(h.query_by_label_contains("M** 4*****7").is_some());
        // The rest of the sheet is there.
        assert!(
            h.query_by_label_contains("Vendor private tag 40001")
                .is_some()
        );
    });
    let meta: Value = serde_json::from_str(r["content"][1]["text"].as_str().unwrap()).unwrap();
    let c: Vec<u64> = serde_json::from_value(meta["canvas"].clone()).unwrap();
    assert!(c[2] < 1348, "the sheet is beside the canvas: {meta}");
    assert_eq!(meta["region"].as_array().map(Vec::len), Some(4), "{meta}");
    settle(&mut h);
    assert_eq!(shown(&h), [true; 3], "back for the person");

    if let Some(out) = std::env::var_os("PATINA_SCREENSHOT_DIR") {
        let out = std::path::PathBuf::from(out);
        std::fs::create_dir_all(&out).unwrap();
        let data = base64::engine::general_purpose::STANDARD
            .decode(r["content"][0]["data"].as_str().unwrap())
            .unwrap();
        std::fs::write(out.join("agent-window.png"), data).unwrap();
    }

    // The canvas alone is smaller than the window.
    let r = agent_shot(&mut h, json!({ "max_size": 4096 }), |_| {});
    let canvas: Value = serde_json::from_str(r["content"][1]["text"].as_str().unwrap()).unwrap();
    assert!(canvas["width"].as_u64().unwrap() < 1348, "{canvas}");
}

/// Label and macro images can show a name: covered in an agent's picture.
#[test]
fn an_agents_window_picture_covers_label_images() {
    let dir = tempfile::tempdir().unwrap();
    let truth =
        patina_phi::corpus::make(&dir.path().join("slides"), 6, 7).expect("synthetic slides");
    let labelled = truth
        .iter()
        .find(|t| t.label_with_text)
        .expect("one with a label");
    let mut h = harness(StartOptions {
        config_dir: Some(dir.path().join("config")),
        headless: true,
        ..Default::default()
    });
    settle(&mut h);
    run(
        &mut h,
        "file.open-path",
        json!({ "target": labelled.file.to_string_lossy() }),
    );
    settle(&mut h);
    run(&mut h, "view.slide-panel", json!({}));
    run(&mut h, "view.annotation-panel", json!({}));
    settle(&mut h);
    let covered = |h: &Harness<'_, ViewerApp>| h.query_all_by_label("Covered for agents").count();
    assert_eq!(covered(&h), 0);
    agent_shot(&mut h, json!({ "window": true }), |h| {
        // Each shows twice: under the slide's details, and in the check's
        // sheet, which asks about them once the slide has been read.
        assert_eq!(covered(h), 4, "the label and the macro, in both places");
    });
    settle(&mut h);
    assert_eq!(covered(&h), 0, "back for the person");
}
