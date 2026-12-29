//! Real commands, run as the app will run them. They are shell scripts, so
//! that the tests need nothing installed.
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use patina_core::phi_standing::PhiStanding;
use patina_methods::{Consent, Failure, Method, Modality, Request, Results, Run, SlideInput};
use serde_json::{Map, Value, json};

struct Lab {
    dir: tempfile::TempDir,
}

const POINTS: &str = "outputs = { scored_points = true }";

impl Lab {
    fn new(script: &str, more: &str) -> Self {
        let lab = Self {
            dir: tempfile::tempdir().unwrap(),
        };
        std::fs::create_dir(lab.method_dir()).unwrap();
        std::fs::write(lab.dir.path().join("slide.svs"), "pixels").unwrap();
        lab.write(script, more);
        lab
    }

    fn write(&self, script: &str, more: &str) {
        let toml = format!(
            r#"
schema = 1
id = "lab.test"
name = "Test method"
version = "1"
modalities = ["brightfield"]
scope = "slide"
inputs = {{ slide = "file_ro" }}
{more}
[runtime]
kind = "command"
argv = ["sh", "run.sh"]
env = ["CARGO_PKG_NAME"]
[params_schema]
type = "object"
[params_schema.properties.threshold]
type = "number"
default = 0.5
maximum = 1.0
"#
        );
        std::fs::write(self.method_dir().join("method.toml"), toml).unwrap();
        std::fs::write(self.method_dir().join("run.sh"), script).unwrap();
    }

    fn method_dir(&self) -> PathBuf {
        self.dir.path().join("method")
    }

    fn method(&self) -> Method {
        Method::load(&self.method_dir()).unwrap()
    }

    fn consent(&self) -> Consent {
        Consent::load(&self.dir.path().join("config/methods.json")).unwrap()
    }

    fn allowed(&self) -> Consent {
        let mut c = self.consent();
        c.set_enabled(true).unwrap();
        c.agree(&self.method()).unwrap();
        c
    }

    fn request(&self) -> Request {
        Request {
            slide: SlideInput {
                path: self.dir.path().join("slide.svs"),
                modality: Modality::Brightfield,
                width: 1000,
                height: 800,
                um_per_px: Some(0.25),
                channels: Vec::new(),
            },
            standing: PhiStanding::PublicSource,
            roi: None,
            params: Map::new(),
            annotations: None,
        }
    }

    fn start(&self) -> Result<Run, String> {
        Run::start(&self.method(), &self.allowed(), self.request())
    }

    fn run(&self) -> Result<Results, Failure> {
        self.start().unwrap().wait()
    }

    fn fails(&self) -> String {
        match self.run() {
            Err(Failure::Failed(why)) => why,
            other => panic!("{other:?}"),
        }
    }
}

fn until(what: &str, mut f: impl FnMut() -> bool) {
    let start = Instant::now();
    while !f() {
        assert!(start.elapsed() < Duration::from_secs(20), "never: {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn alive(pid: &Path) -> bool {
    let pid = std::fs::read_to_string(pid).unwrap();
    let out = std::process::Command::new("ps")
        .args(["-o", "stat=", "-p", pid.trim()])
        .output()
        .unwrap();
    let stat = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    // A zombie has ended; only its parent hasn't asked yet.
    !stat.is_empty() && !stat.starts_with('Z')
}

#[test]
fn results_come_back_marked_unreviewed_whatever_the_method_says() {
    let lab = Lab::new(
        r#"
cp "$PATINA_JOB_DIR/request.json" ../seen.json
echo '{"done": 1, "total": 2, "message": "Halfway"}'
echo "a note"
cat > "$PATINA_JOB_DIR/out/scored_points.json" <<J
{"id": "cells", "provenance": {"reviewed": true, "created_by": "Dr A"},
 "points": [{"x": 10, "y": 20, "score": 0.9}]}
J
echo '{"values": [{"name": "Candidates", "value": 1}]}' > "$PATINA_JOB_DIR/out/summary.json"
echo '{"device": "cpu"}' > "$PATINA_JOB_DIR/out/provenance.json"
echo x > "$PATINA_JOB_DIR/out/extra.txt"
"#,
        "outputs = { scored_points = true, summary_table = true }",
    );
    let run = lab.start().unwrap();
    until("progress", || run.progress().message == "Halfway");
    assert_eq!(run.progress().total, 2.0);
    let r = run.wait().unwrap();

    let [layer] = &r.layers[..] else {
        panic!("{r:?}")
    };
    assert!(layer.id.starts_with("method:lab.test:") && layer.id.ends_with(".points"));
    assert_eq!(layer.name, "Test method: points");
    let p = &layer.json["provenance"];
    assert_eq!(p["reviewed"], false);
    assert_eq!(p["created_by"], Value::Null);
    assert_eq!(p["digest"], lab.method().digest);
    assert_eq!(p["run"]["params"], json!({"threshold": 0.5}));
    assert_eq!(p["run"]["area"], Value::Null);
    assert_eq!(p["run"]["says"]["device"], "cpu");
    assert_eq!(p["run"]["numbers"][0]["name"], "Candidates");
    assert_eq!(r.summary[0].name, "Candidates");
    assert_eq!(r.claims["device"], "cpu");
    assert_eq!(r.ignored, ["extra.txt"]);

    let seen = std::fs::read(lab.dir.path().join("seen.json")).unwrap();
    let seen: Value = serde_json::from_slice(&seen).unwrap();
    assert_eq!(seen["slide"]["width"], 1000);
    assert_eq!(seen["params"]["threshold"], 0.5);
    let out = Path::new(seen["out"].as_str().unwrap()).to_owned();
    assert!(!out.exists(), "the job folder is removed");
}

#[test]
fn other_parameters_make_another_layer_and_the_same_ones_do_not() {
    let script = r#"echo '{"points": []}' > "$PATINA_JOB_DIR/out/scored_points.json""#;
    let lab = Lab::new(script, POINTS);
    let id = |threshold: f64| {
        let mut request = lab.request();
        request.params.insert("threshold".into(), json!(threshold));
        let run = Run::start(&lab.method(), &lab.allowed(), request).unwrap();
        run.wait().unwrap().layers[0].id.clone()
    };
    assert_eq!(id(0.5), id(0.5));
    assert_ne!(id(0.5), id(0.6));
}

#[test]
fn nothing_runs_until_a_person_allowed_this_very_method() {
    let lab = Lab::new("touch ../ran", POINTS);
    let start = |c: &Consent| Run::start(&lab.method(), c, lab.request()).err().unwrap();

    let mut consent = lab.consent();
    consent.agree(&lab.method()).unwrap();
    assert!(start(&consent).contains("switched off"));

    consent.withdraw("lab.test").unwrap();
    consent.set_enabled(true).unwrap();
    assert!(start(&consent).contains("has not been allowed"));

    consent.agree(&lab.method()).unwrap();
    lab.write("touch ../ran; true", POINTS);
    assert!(start(&consent).contains("has changed"), "a changed script");
    assert!(lab.consent().enabled(), "kept on disk");

    std::fs::write(lab.dir.path().join("config/methods.json"), "{").unwrap();
    assert!(Consent::load(&lab.dir.path().join("config/methods.json")).is_err());
    assert!(!lab.dir.path().join("ran").exists());
}

#[test]
fn a_script_changed_after_the_list_was_shown_does_not_run() {
    let lab = Lab::new("true", POINTS);
    let (shown, consent) = (lab.method(), lab.allowed());
    lab.write("touch ../ran", POINTS);
    let e = Run::start(&shown, &consent, lab.request()).err().unwrap();
    assert!(e.contains("has changed"), "{e}");
}

#[test]
fn only_slides_cleared_of_patient_details_are_handed_over() {
    let lab = Lab::new("touch ../ran", POINTS);
    use PhiStanding::*;
    for standing in [
        ContainsPhi,
        Original,
        Flagged,
        BlackoutsUnchecked,
        NotChecked,
        NothingFound,
    ] {
        let request = Request {
            standing,
            ..lab.request()
        };
        let e = Run::start(&lab.method(), &lab.allowed(), request).err();
        assert!(e.unwrap().contains("can't open this slide"), "{standing:?}");
    }
    assert!(!lab.dir.path().join("ran").exists());
    assert!(patina_methods::cleared(Deidentified).is_ok());
}

#[test]
fn a_slide_without_a_file_here_is_refused() {
    let lab = Lab::new("true", POINTS);
    let mut request = lab.request();
    request.slide.path = "https://example.org/slide.svs".into();
    let e = Run::start(&lab.method(), &lab.allowed(), request).err();
    assert!(e.unwrap().contains("none on this computer"));
}

#[test]
fn secrets_in_the_environment_stay_with_patina() {
    // Set for every test by cargo: one the manifest names, one it doesn't.
    let lab = Lab::new(
        r#"echo "{\"error\": \"[$CARGO_PKG_NAME][$CARGO_MANIFEST_DIR]\"}"; exit 1"#,
        POINTS,
    );
    assert!(std::env::var_os("CARGO_MANIFEST_DIR").is_some());
    assert_eq!(lab.fails(), "Test method: [patina-methods][]");
}

#[test]
fn cancel_stops_the_command_and_what_it_started() {
    let lab = Lab::new(
        "sleep 60 & echo $! > ../pid.tmp; mv ../pid.tmp ../pid; wait",
        POINTS,
    );
    let pid = lab.dir.path().join("pid");
    let run = lab.start().unwrap();
    until("the command's own child", || pid.exists());
    assert!(alive(&pid));
    run.cancel();
    assert_eq!(run.wait(), Err(Failure::Cancelled));
    until("the child stops", || !alive(&pid));
}

#[test]
fn a_command_that_ignores_cancel_is_ended_when_patina_closes() {
    let lab = Lab::new(
        "trap '' TERM; echo $$ > ../pid.tmp; mv ../pid.tmp ../pid; while :; do sleep 1; done",
        POINTS,
    );
    let pid = lab.dir.path().join("pid");
    let run = lab.start().unwrap();
    until("start", || pid.exists());
    let start = Instant::now();
    drop(run);
    assert!(start.elapsed() < Duration::from_secs(3));
    until("it ends", || !alive(&pid));
}

#[test]
fn the_time_limit_holds() {
    let more = format!("{POINTS}\nresources = {{ max_wall_minutes = 0.005 }}");
    let why = Lab::new("sleep 60", &more).fails();
    assert!(why.contains("ran longer than"), "{why}");
}

#[test]
fn a_failure_says_why() {
    let printed = Lab::new("echo 'No module named torch' >&2; exit 3", POINTS).fails();
    assert!(printed.contains("exit status: 3") && printed.contains("named torch"));

    let nothing = Lab::new("true", POINTS).fails();
    assert!(nothing.contains("without writing out/scored_points.json"));

    let point = |p: &str| {
        let script =
            format!("echo '{{\"points\": [{p}]}}' > \"$PATINA_JOB_DIR/out/scored_points.json\"");
        Lab::new(&script, POINTS).fails()
    };
    let outside = point(r#"{"x": 5000, "y": 1, "score": 1}"#);
    assert!(outside.contains("full-size pixels"), "{outside}");
    let nan = point(r#"{"x": 5, "y": 1, "score": NaN}"#);
    assert!(nan.contains("null, not NaN"), "{nan}");
}

#[test]
fn a_map_must_have_a_value_for_each_tile() {
    let map = |values: &str| {
        let script = format!(
            r#"echo '{{"channels": ["a", "b"], "tiles": [[0, 0, 100, 100]], "values": {values}}}' \
               > "$PATINA_JOB_DIR/out/prediction_map.json""#
        );
        Lab::new(&script, "outputs = { prediction_map = true }").run()
    };
    assert_eq!(map("[1, null]").unwrap().layers[0].json["kind"], "map");
    let Err(Failure::Failed(why)) = map("[1]") else {
        panic!("taken")
    };
    assert!(why.contains("need 2 values, not 1"), "{why}");
}

/// The example in the repository, on a real slide. It needs `uv` and, the
/// first time, the network:
/// docs/outside-methods.md has the command.
#[test]
#[ignore = "needs uv and a slide"]
fn the_example_scores_a_real_slide() {
    let example = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../methods/dark-tiles");
    let slide = std::env::var("PATINA_METHOD_SLIDE").expect("PATINA_METHOD_SLIDE");
    let size = |name: &str| std::env::var(name).unwrap().parse::<u64>().unwrap();
    let method = Method::load(&example).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let mut consent = Consent::load(&dir.path().join("methods.json")).unwrap();
    consent.set_enabled(true).unwrap();
    consent.agree(&method).unwrap();
    let request = Request {
        slide: SlideInput {
            path: slide.into(),
            modality: Modality::Brightfield,
            width: size("PATINA_METHOD_WIDTH"),
            height: size("PATINA_METHOD_HEIGHT"),
            um_per_px: None,
            channels: Vec::new(),
        },
        standing: PhiStanding::PublicSource,
        roi: None,
        params: Map::new(),
        annotations: None,
    };
    let r = Run::start(&method, &consent, request)
        .unwrap()
        .wait()
        .unwrap();
    let [map, points] = &r.layers[..] else {
        panic!("{r:?}")
    };
    println!("{} {}", map.id, points.name);
    println!("tiles {}", map.json["tiles"].as_array().unwrap().len());
    println!("{} {:?} {}", points.json["points"], r.summary, r.claims);
    assert!(r.ignored.is_empty());
}
