use std::path::Path;

use patina_methods::{Method, load_dir};
use serde_json::{Value, json};

const GOOD: &str = r#"
schema = 1
id = "lab.finder"
name = "Finder"
version = "0.4"
modalities = ["brightfield"]
scope = "slide"
[runtime]
kind = "command"
argv = ["python3", "run.py"]
[inputs]
slide = "file_ro"
[outputs]
scored_points = true
[params_schema]
type = "object"
required = ["stain"]
[params_schema.properties.threshold]
type = "number"
default = 0.5
minimum = 0.0
maximum = 1.0
[params_schema.properties.stain]
type = "string"
enum = ["H&E", "IHC"]
"#;

fn save(dir: &Path, text: &str) {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join("method.toml"), text).unwrap();
}

fn load(text: &str) -> Result<Method, String> {
    let dir = tempfile::tempdir().unwrap();
    save(dir.path(), text);
    Method::load(dir.path())
}

#[test]
fn a_mistake_in_the_file_is_named() {
    load(GOOD).unwrap();
    for (from, to, said) in [
        ("schema = 1", "schema = 2", "schema 2 is not known"),
        ("lab.finder", "Lab/../x", "small letters"),
        (
            "\"command\"",
            "\"container\"",
            "\"container\" is not supported",
        ),
        ("file_ro", "tiles", "\"tiles\" is not supported"),
        (
            "scored_points = true",
            "detections = true",
            "\"detections\" is not supported",
        ),
        (
            "scored_points = true",
            "scored_points = false",
            "names nothing",
        ),
        ("scored_points", "scored_pionts", "scored_pionts"),
        ("[\"python3\", \"run.py\"]", "[]", "needs a program"),
        (
            "kind = \"command\"",
            "kind = \"command\"\nenv = [\"PATINA_TOKEN\"]",
            "Patina's own",
        ),
        ("default = 0.5", "default = 5", "at most 1"),
        (
            "maximum = 1.0",
            "multipleOf = 0.1",
            "`multipleOf` is not supported",
        ),
        ("[\"stain\"]", "[\"dye\"]", "no parameter"),
    ] {
        assert!(GOOD.contains(from), "{from}");
        let e = load(&GOOD.replace(from, to)).unwrap_err();
        assert!(e.contains(said), "{to}: {e}");
    }
}

#[test]
fn parameters_are_checked_before_anything_runs() {
    let m = load(GOOD).unwrap();
    let params = |v: Value| m.params(v.as_object().unwrap());
    let full = params(json!({"stain": "IHC"})).unwrap();
    assert_eq!(
        Value::Object(full),
        json!({"stain": "IHC", "threshold": 0.5})
    );
    for (args, said) in [
        (json!({}), "`stain` is needed"),
        (json!({"stain": "PAS"}), "one of \"H&E\", \"IHC\""),
        (
            json!({"stain": "IHC", "threshold": "high"}),
            "must be a number",
        ),
        (json!({"stain": "IHC", "threshold": -1}), "at least 0"),
        (
            json!({"stain": "IHC", "treshold": 1}),
            "no parameter `treshold`",
        ),
    ] {
        let e = params(args).unwrap_err();
        assert!(e.contains(said), "{e}");
    }
}

#[test]
fn a_broken_or_repeated_method_does_not_hide_the_others() {
    let dir = tempfile::tempdir().unwrap();
    save(&dir.path().join("a"), GOOD);
    save(&dir.path().join("b"), "schema = ");
    save(&dir.path().join("c"), GOOD);
    save(
        &dir.path().join("d"),
        &GOOD.replace("lab.finder", "lab.other"),
    );
    std::fs::create_dir(dir.path().join("not-a-method")).unwrap();
    let all = load_dir(dir.path());
    let ok: Vec<_> = all.iter().map(Result::is_ok).collect();
    assert_eq!(ok, [true, false, false, true]);
    assert!(all[2].as_ref().unwrap_err().contains("already used"));
    assert!(load_dir(&dir.path().join("none")).is_empty());
}

#[test]
fn the_methods_in_the_repository_load() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../methods");
    let all = load_dir(&dir);
    assert!(!all.is_empty());
    for m in all {
        m.unwrap();
    }
}
