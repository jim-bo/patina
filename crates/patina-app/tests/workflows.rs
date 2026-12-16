//! The Workflows menu: Templates… shows the built-in workflows and their
//! steps, My work… lists the cases to review in a window, and the
//! template commands answer agents. See `docs/workflows.md`.

mod common;

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use patina_app::{Source, StartOptions, ViewerApp};
use serde_json::{Value, json};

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

fn run_err(h: &mut Harness<'_, ViewerApp>, id: &str, args: Value) -> String {
    h.state_mut()
        .invoke(id, &args, Source::Agent)
        .expect_err(id)
}

fn temp_dir(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!(
        "patina-workflows-{name}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn shot(h: &mut Harness<'_, ViewerApp>, name: &str) {
    if let Some(out) = std::env::var_os("PATINA_SCREENSHOT_DIR") {
        let out = std::path::PathBuf::from(out);
        std::fs::create_dir_all(&out).unwrap();
        h.render().unwrap().save(out.join(name)).unwrap();
    }
}

#[test]
fn workflows_menu_shows_templates_and_my_work() {
    let dir = temp_dir("menu");
    let options = StartOptions {
        config_dir: Some(dir.join("config")),
        ..Default::default()
    };
    let mut h = Harness::builder()
        .with_size(egui::vec2(1200.0, 760.0))
        .with_pixels_per_point(1.0)
        .wgpu_setup(common::shared_gpu())
        .build_eframe(move |cc| ViewerApp::new(cc, options.clone()));
    settle(&mut h);

    // Only PHI review is offered until the experimental switch is on.
    patina_core::workflow::set_experimental(false);
    let r = run(&mut h, "workflow.templates", json!({}));
    let ids: Vec<&str> = r["templates"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["phi-review"], "{r}");
    assert!(
        run_err(&mut h, "workflow.template", json!({"template": "slide-qc"}))
            .contains("no template")
    );
    run(&mut h, "workflow.templates", json!({"close": true}));
    patina_core::workflow::set_experimental(true);

    // Templates… from the menu: PHI review first, ready to run.
    h.get_by_label("Workflows").click();
    h.run_steps(2);
    h.get_by_label("Templates…").click();
    settle(&mut h);
    assert!(h.query_by_label("Workflow templates").is_some());
    assert!(h.query_by_label("Ready to run").is_some());
    assert!(h.query_by_label("review.make-copy").is_some());

    // Every built-in template runs; the ImmunoProfile-style one's steps
    // say where they come from.
    assert!(h.query_by_label_contains("(draft)").is_none());
    h.get_by_label("ImmunoProfile mIF").click();
    settle(&mut h);
    shot(&mut h, "workflow-templates.png");
    let n = h.query_all_by_label("From the paper").count();
    assert!(n >= 5, "{n} sourced steps shown");
    assert!(h.query_all_by_label("Assumed").count() >= 1);
    h.get_by_label("Close").click();
    settle(&mut h);
    assert!(h.query_by_label("Workflow templates").is_none());

    // Agents get the same: the list, one template, and a check.
    let r = run(
        &mut h,
        "workflow.templates",
        json!({"template": "slide-qc"}),
    );
    assert_eq!(r["shown"], "slide-qc@1", "{r}");
    assert_eq!(r["templates"].as_array().unwrap().len(), 6, "{r}");
    run(&mut h, "workflow.templates", json!({"close": true}));
    let t = run(
        &mut h,
        "workflow.template",
        json!({"template": "phi-review@1"}),
    );
    assert_eq!(t["order"], json!(["check", "decide", "copy"]), "{t}");
    let c = run(
        &mut h,
        "workflow.check-template",
        json!({"toml": "id = \"x\"\nversion = 1\nname = \"X\"\n\n[[step]]\nid = \"a\"\nkind = \"human\"\n"}),
    );
    assert_eq!(c["ok"], false, "{c}");

    // A library project with a checked slide: My work… lists its case.
    run(&mut h, "project.new", json!({ "name": "Biopsies" }));
    run(
        &mut h,
        "project.add-slides",
        json!({ "paths": ["patina:demo"] }),
    );
    settle(&mut h);
    run(
        &mut h,
        "project.set-metadata",
        json!({ "slides": ["Demo slide"], "source": "user", "pairs": {"Case": "C-17"} }),
    );
    run(
        &mut h,
        "project.set-metadata",
        json!({ "slides": ["Demo slide"], "source": "phi", "pairs": {"PHI check": "flagged", "PHI findings": "0"} }),
    );
    run(&mut h, "project.close", json!({}));
    settle(&mut h);
    run(&mut h, "work.list", json!({ "refresh": true }));
    settle(&mut h);
    h.get_by_label("Workflows").click();
    h.run_steps(2);
    h.get_by_label("My work…").click();
    settle(&mut h);
    let mine = h.query_all_by_label("C-17").count();
    // The start screen and the window both list it.
    assert!(mine >= 2, "C-17 shown {mine} times");
    // "This computer" heads the window's list as well as the sources.
    assert_eq!(h.query_all_by_label("This computer").count(), 2);
    shot(&mut h, "workflow-my-work.png");
    run(&mut h, "workflow.my-work", json!({"close": true}));
    settle(&mut h);
    assert_eq!(h.query_all_by_label("This computer").count(), 1);
}
