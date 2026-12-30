//! A Slurm cluster set up and used from the app, clicked through as a person
//! would, with nothing real behind it: `ssh` is a script that runs what it is
//! sent on this computer, `sbatch` one that writes down the job, and the test
//! does the job itself. `crates/patina-server/tests/clusters.rs` has the real
//! ones. See `docs/clusters.md`.

#![cfg(unix)]

use crate::common;

use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use patina_app::{Source, StartOptions, ViewerApp};
use serde_json::{Value, json};

fn harness(options: StartOptions) -> Harness<'static, ViewerApp> {
    Harness::builder()
        .with_size(egui::vec2(1280.0, 900.0))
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
        .invoke(id, &args, Source::User)
        .unwrap_or_else(|e| panic!("{id}: {e}"))
}

fn shot(h: &mut Harness<'_, ViewerApp>, name: &str) {
    if let Some(out) = std::env::var_os("PATINA_SCREENSHOT_DIR") {
        let out = std::path::PathBuf::from(out);
        std::fs::create_dir_all(&out).unwrap();
        if let Ok(img) = h.render() {
            img.save(out.join(name)).unwrap();
        }
    }
}

/// Step until `f` holds of `cluster.list`.
fn until(h: &mut Harness<'_, ViewerApp>, what: &str, f: impl Fn(&Value) -> bool) -> Value {
    let mut last = Value::Null;
    for _ in 0..2000 {
        h.step();
        last = run(h, "cluster.list", json!({}));
        if f(&last) {
            h.run_steps(4);
            return last;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("{what}: {last}");
}

fn script(path: &Path, text: &str) {
    std::fs::write(path, text).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn cells_are_found_on_a_cluster_and_undone() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path();
    let (ours, theirs) = (base.join("ours"), base.join("theirs"));
    std::fs::create_dir_all(&ours).unwrap();
    std::fs::create_dir_all(&theirs).unwrap();
    script(
        &ours.join("ssh"),
        &format!(
            "#!/bin/bash\ncase \" $* \" in *' -O '*) exit 255;; esac\nexport PATH='{}':$PATH\nexec bash -s\n",
            theirs.display()
        ),
    );
    patina_server::cluster::ssh::programs_in(&ours);
    // A Slurm that has the job in its queue until the test has done it.
    script(
        &theirs.join("sbatch"),
        "#!/bin/bash\ncase \" $* \" in *--test-only*) echo 'Job 1 to start';; *) echo 42;; esac\n",
    );
    script(
        &theirs.join("squeue"),
        &format!(
            "#!/bin/bash\ncase \" $* \" in *' -n '*) ;; *) [ -e '{0}/over' ] || echo '42 RUNNING None';; esac\n",
            theirs.display()
        ),
    );
    script(&theirs.join("scancel"), "#!/bin/bash\n");
    script(
        &theirs.join("patina-server"),
        &format!("#!/bin/bash\ncat '{}/about'\n", theirs.display()),
    );
    std::fs::write(
        theirs.join("about"),
        patina_server::cluster::folder::about(None).to_string() + "\n",
    )
    .unwrap();

    let slide = base.join("slide.svs");
    patina_phi::synth::tissue_slide(&slide, 512, 200.0, true, 0.5).unwrap();
    let mut h = harness(StartOptions {
        config_dir: Some(base.join("config")),
        ..Default::default()
    });
    settle(&mut h);
    run(&mut h, "project.new", json!({ "name": "Cluster lab" }));
    run(
        &mut h,
        "project.add-slides",
        json!({ "paths": [slide.to_string_lossy()] }),
    );
    settle(&mut h);
    run(
        &mut h,
        "project.open-slide",
        json!({ "slide": "slide.svs" }),
    );
    settle(&mut h);

    // An agent may look, and not set one up.
    let set = json!({ "cluster": {
        "name": "Our cluster", "host": "me@cluster",
        "folder": theirs.join("patina").to_string_lossy(), "models": "",
        "program": "patina-server",
    } });
    let e = h.state_mut().invoke("cluster.set", &set, Source::Agent);
    assert!(e.unwrap_err().contains("only a person"));

    // The form, and what it says when something is missing.
    run(&mut h, "cluster.dialog", json!({}));
    settle(&mut h);
    h.get_by_label("Add a cluster…").click();
    settle(&mut h);
    h.get_by_label("Save").click();
    settle(&mut h);
    assert!(
        h.query_by_label_contains("Give the cluster a name")
            .is_some()
    );
    shot(&mut h, "cluster-form.png");
    h.get_by_label("Cancel").click();
    settle(&mut h);
    run(&mut h, "cluster.set", set);
    settle(&mut h);
    h.get_by_label("Test connection").click();
    until(&mut h, "tested", |l| l["clusters"][0]["tested"] == true);
    assert!(h.query_by_label("Slurm is there").is_some());
    shot(&mut h, "cluster-tested.png");
    run(&mut h, "cluster.dialog", json!({ "close": true }));

    // Not data the cluster may have, until a person says it may.
    let detect = json!({
        "cluster": "Our cluster", "step": "detect", "detector": "nuclei-threshold",
        "whole_slide": true,
    });
    let e = h.state_mut().invoke("cluster.run", &detect, Source::User);
    assert!(e.unwrap_err().contains("identified"));
    run(
        &mut h,
        "cluster.set",
        json!({ "was": "Our cluster", "cluster": {
            "name": "Our cluster", "host": "me@cluster", "models": "",
            "program": "patina-server",
            "folder": theirs.join("patina").to_string_lossy(),
            "allows": { "class": "identified" },
            "about": patina_server::cluster::folder::about(None),
        } }),
    );

    // Detect cells…, Run on the cluster.
    run(&mut h, "analysis.detect-dialog", json!({}));
    settle(&mut h);
    h.get_by_label("Run on").click();
    settle(&mut h);
    h.get_by_label("Our cluster").click();
    settle(&mut h);
    h.get_by_label("Whole slide").click();
    settle(&mut h);
    // Nothing says what the slide is stained with, and the method asks.
    h.get_by_label("Stain").click();
    settle(&mut h);
    h.get_by_label("H&E").click();
    settle(&mut h);
    shot(&mut h, "cluster-detect.png");
    h.get_all_by_label("Detect cells")
        .find(|n| n.accesskit_node().role() == egui::accesskit::Role::Button)
        .unwrap()
        .click();
    let list = until(&mut h, "running", |l| l["runs"][0]["state"] == "running");
    shot(&mut h, "cluster-running.png");
    let id = list["runs"][0]["run"].as_str().unwrap().to_owned();
    let folder = theirs.join("patina/runs").join(&id);
    assert!(folder.join("in/0.svs").exists());
    patina_server::cluster::folder::exec(&folder).unwrap();
    std::fs::write(theirs.join("over"), "").unwrap();
    let list = until(&mut h, "done", |l| {
        l["runs"][0]["slides"][0]["state"] == "done" && l["runs"][0]["state"] == "done"
    });
    let says = list["runs"][0]["slides"][0]["message"].as_str().unwrap();
    assert!(says.ends_with("found"), "{says}");
    settle(&mut h);
    shot(&mut h, "cluster-done.png");
    let cells =
        |h: &mut Harness<'_, ViewerApp>| run(h, "detections.summary", json!({}))["count"].as_u64();
    let found = cells(&mut h).unwrap();
    assert!(
        found > 0 && says.starts_with(&found.to_string()),
        "{found}, {says}"
    );
    run(&mut h, "edit.undo", json!({}));
    settle(&mut h);
    assert_eq!(cells(&mut h).unwrap_or(0), 0);
}
