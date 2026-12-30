//! Plays every guided demo (`guides/*.toml`) in the real app, on its real
//! slides, with real pointer input: each control must be found by its name,
//! each step must be seen to be done, and each result must be what the demo
//! tells the person to expect.
//!
//! `PATINA_GUIDE_SHOTS=dir` keeps a picture of every step.

use crate::common;

use egui_kittest::Harness;
use patina_app::{Source, StartOptions, ViewerApp};
use serde_json::{Value, json};

fn harness(name: &str) -> Harness<'static, ViewerApp> {
    let dir = std::env::temp_dir().join(format!("patina-guides-{name}-{}", std::process::id()));
    // The slides, as if they had been downloaded.
    let slides = dir.join("guides/slides");
    std::fs::create_dir_all(&slides).unwrap();
    let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../guides/slides");
    for f in std::fs::read_dir(repo).unwrap() {
        let f = f.unwrap();
        std::fs::copy(f.path(), slides.join(f.file_name())).unwrap();
    }
    let options = StartOptions {
        config_dir: Some(dir),
        ..Default::default()
    };
    Harness::builder()
        .with_size(egui::vec2(1280.0, 800.0))
        .with_pixels_per_point(1.0)
        .wgpu_setup(common::shared_gpu())
        .build_eframe(move |cc| ViewerApp::new(cc, options))
}

fn run(h: &mut Harness<'_, ViewerApp>, id: &str, args: Value) -> Value {
    h.state_mut()
        .invoke(id, &args, Source::Agent)
        .unwrap_or_else(|e| panic!("{id}: {e}"))
}

fn shot(h: &mut Harness<'_, ViewerApp>, guide: &str, step: usize) {
    if let Some(dir) = std::env::var_os("PATINA_GUIDE_SHOTS") {
        std::fs::create_dir_all(&dir).unwrap();
        let path = std::path::Path::new(&dir).join(format!("{guide}-{:02}.png", step + 1));
        h.render().unwrap().save(path).unwrap();
    }
}

fn play(id: &str) {
    let mut h = harness(id);
    h.run_steps(4);
    run(&mut h, "project.new", json!({"name": "My own"}));
    run(&mut h, "guide.start", json!({"guide": id, "play": true}));
    let (mut step, mut timed, mut stills) = (0, 0, 0);
    let start = std::time::Instant::now();
    loop {
        // The picture of a step is its last frame.
        let before = h.state().guide_step();
        if before == Some(step) && run(&mut h, "guide.state", json!({}))["phase"] == "done" {
            shot(&mut h, id, step);
        }
        if let Some(events) = h.state_mut().take_input_frame() {
            h.input_mut().events.extend(events);
        }
        h.step();
        std::thread::sleep(std::time::Duration::from_millis(3));
        let now = h.state().guide_step().expect("the demo is still running");
        if now != step {
            step = now;
            h.run_steps(2);
            shot(&mut h, id, step);
        }
        if std::env::var_os("PATINA_GUIDE_SHOTS").is_some() && now != timed {
            eprintln!(
                "{id} step {}: {:.1} s",
                now + 1,
                start.elapsed().as_secs_f32()
            );
            timed = now;
        }
        // Where it is while a step takes long, to see what holds it up.
        if start.elapsed().as_secs() / 10 > stills {
            stills += 1;
            shot(&mut h, &format!("{id}-now"), step);
        }
        if let Some(end) = h.state().guide_finished() {
            shot(&mut h, id, step);
            end.unwrap();
            break;
        }
        assert!(
            start.elapsed().as_secs() < 400,
            "{id} is stuck at step {}",
            step + 1
        );
    }
    run(&mut h, "guide.next", json!({}));
    h.run_steps(2);
    assert!(h.state().guide_step().is_none(), "Finish closes the demo");
    // The person's library is back, and the demo is not in it.
    let mine = run(&mut h, "project.recent", json!({}));
    let mine = mine.as_array().unwrap();
    assert_eq!(mine.len(), 1, "{mine:?}");
    assert_eq!(mine[0]["name"], "My own");
}

#[test]
fn alignment() {
    play("alignment");
}

#[test]
fn alignment_refused() {
    play("alignment-refused");
}

#[test]
fn alignment_bent() {
    play("alignment-bent");
}

#[test]
fn slide_qc_good() {
    play("slide-qc-good");
}

#[test]
fn slide_qc_damaged() {
    play("slide-qc-damaged");
}

#[test]
fn slide_qc_sort() {
    play("slide-qc-sort");
}

#[test]
fn mxif_qc_fibre() {
    play("mxif-qc-fibre");
}

#[test]
fn phi_review_clean() {
    play("phi-review-clean");
}

#[test]
fn phi_review_writing() {
    play("phi-review-writing");
}

#[test]
fn anatomy() {
    play("anatomy");
}

#[test]
fn anatomy_refused() {
    play("anatomy-refused");
}

/// The ways in: Home, the Compare panel and Help lead to the demos, and
/// the card folds away and back.
#[test]
fn found_from_home_and_compare_and_folds_away() {
    use egui_kittest::kittest::Queryable;
    let mut h = harness("ways-in");
    h.run_steps(4);
    shot(&mut h, "home", 0);
    h.get_by_label("A distorted section (2 min)").click();
    h.run_steps(6);
    let s = run(&mut h, "guide.state", json!({}));
    assert_eq!(
        (&s["guide"], &s["step"]),
        (&json!("alignment-bent"), &json!(1))
    );

    h.get_by_label("Fold away").click();
    h.run_steps(4);
    shot(&mut h, "folded", 0);
    assert!(h.query_by_label("Next").is_none());
    h.get_by_label("Show the guide").click();
    h.run_steps(4);
    h.get_by_label("Next").click();
    h.run_steps(4);
    assert_eq!(run(&mut h, "guide.state", json!({}))["step"], 2);

    // However the step is done, from a menu or by an agent, it counts.
    run(&mut h, "compare.layout", json!({"rows": 1, "cols": 2}));
    h.run_steps(20);
    assert_eq!(run(&mut h, "guide.state", json!({}))["step"], 3);
    run(&mut h, "guide.close", json!({}));
    h.run_steps(4);
    assert!(h.state().guide_step().is_none());

    run(&mut h, "guide.open", json!({}));
    h.run_steps(4);
    shot(&mut h, "list", 0);
    h.get_by_label("Start An H&E from the wrong patient");
}
