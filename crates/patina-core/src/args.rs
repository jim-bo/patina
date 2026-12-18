//! Checking a command's or tool's arguments against its JSON Schema
//! before it runs, so a mistyped or unknown argument is an error rather
//! than silently ignored (overnight findings N11, N29, N47).
//!
//! Deliberately small: top-level property names and their JSON types.
//! Allowed values (enums) and nested values are left to the command,
//! which can say more about why a value is wrong.

use serde_json::Value;

/// Check `args` against `schema` (an object schema with `properties`).
/// Refuses arguments the schema does not name (unless it allows
/// `additionalProperties`) and values of the wrong type. `null` counts as not given. A schema with no `properties`
/// is not checked.
pub fn check(schema: &Value, args: &Value) -> Result<(), String> {
    let obj = match args {
        Value::Null => return Ok(()),
        Value::Object(o) => o,
        other => return Err(format!("arguments must be an object, not {}", kind(other))),
    };
    let Some(props) = schema.get("properties").and_then(Value::as_object) else {
        return Ok(());
    };
    let open = schema
        .get("additionalProperties")
        .is_some_and(|a| *a != Value::Bool(false));
    for (k, v) in obj {
        let Some(p) = props.get(k) else {
            if open {
                continue;
            }
            let mut names: Vec<&str> = props.keys().map(String::as_str).collect();
            names.sort_unstable();
            let hint = match closest(k, &names) {
                Some(n) => format!("; did you mean {n}?"),
                None => String::new(),
            };
            return Err(if names.is_empty() {
                format!("unknown argument {k}: this takes no arguments")
            } else {
                format!(
                    "unknown argument {k}{hint} (arguments: {})",
                    names.join(", ")
                )
            });
        };
        if v.is_null() {
            continue;
        }
        check_value(k, p, v)?;
    }
    Ok(())
}

/// Refuse any argument: for commands that take none.
pub fn none(args: &Value) -> Result<(), String> {
    match args {
        Value::Null => Ok(()),
        Value::Object(o) if o.is_empty() => Ok(()),
        Value::Object(o) => {
            let mut k: Vec<&str> = o.keys().map(String::as_str).collect();
            k.sort_unstable();
            Err(format!(
                "unknown argument {}: this takes no arguments",
                k.join(", ")
            ))
        }
        other => Err(format!("arguments must be an object, not {}", kind(other))),
    }
}

fn check_value(name: &str, schema: &Value, v: &Value) -> Result<(), String> {
    // oneOf / anyOf: fine if any branch takes it.
    for key in ["oneOf", "anyOf"] {
        if let Some(alts) = schema.get(key).and_then(Value::as_array) {
            if alts.iter().any(|s| check_value(name, s, v).is_ok()) {
                return Ok(());
            }
            return Err(format!(
                "{name}: {} does not fit any allowed form",
                short(v)
            ));
        }
    }
    let types: Vec<&str> = match schema.get("type") {
        Some(Value::String(t)) => vec![t.as_str()],
        Some(Value::Array(a)) => a.iter().filter_map(Value::as_str).collect(),
        _ => Vec::new(),
    };
    if !types.is_empty() && !types.iter().any(|t| is(t, v)) {
        return Err(format!(
            "{name} must be {}, not {} {}",
            types.join(" or "),
            kind(v),
            short(v)
        ));
    }
    Ok(())
}

fn is(t: &str, v: &Value) -> bool {
    match t {
        "string" => v.is_string(),
        "number" => v.is_number(),
        "integer" => v.is_i64() || v.is_u64() || v.as_f64().is_some_and(|f| f.fract() == 0.0),
        "boolean" => v.is_boolean(),
        "array" => v.is_array(),
        "object" => v.is_object(),
        "null" => v.is_null(),
        _ => true,
    }
}

fn kind(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "a boolean",
        Value::Number(_) => "a number",
        Value::String(_) => "a string",
        Value::Array(_) => "an array",
        Value::Object(_) => "an object",
    }
}

fn short(v: &Value) -> String {
    let s = v.to_string();
    if s.chars().count() > 40 {
        format!("{}…", s.chars().take(40).collect::<String>())
    } else {
        s
    }
}

/// The known name closest to `k`, if it is close (a typo, or singular for
/// plural).
fn closest<'a>(k: &str, names: &[&'a str]) -> Option<&'a str> {
    names
        .iter()
        .map(|n| (edits(k, n), *n))
        .filter(|(d, n)| *d <= 2.max(n.len() / 4) || n.starts_with(k) || k.starts_with(n))
        .min_by_key(|(d, _)| *d)
        .map(|(_, n)| n)
}

fn edits(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut cur = vec![i + 1];
        for (j, cb) in b.iter().enumerate() {
            let sub = prev[j] + usize::from(ca != *cb);
            cur.push(sub.min(prev[j + 1] + 1).min(cur[j] + 1));
        }
        prev = cur;
    }
    prev[b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn schema() -> Value {
        json!({"type": "object", "properties": {
            "name": {"type": "string"},
            "markers": {"type": "array"},
            "slides": {"type": "array"},
            "zoom": {"type": "number"},
            "level": {"type": "integer"},
            "state": {"type": "string", "enum": ["flagged", "contains_phi"]},
            "parent": {"type": ["string", "null"]},
            "at": {"oneOf": [{"type": "array"}, {"type": "null"}]}
        }})
    }

    #[test]
    fn unknown_arguments_are_refused_with_a_hint() {
        let e = check(&schema(), &json!({"name": "CD8 T", "rule": "CD3+ CD8+"})).unwrap_err();
        assert!(e.contains("unknown argument rule"), "{e}");
        assert!(e.contains("markers"), "{e}");
        let e = check(&schema(), &json!({"slide": "21"})).unwrap_err();
        assert!(e.contains("did you mean slides?"), "{e}");
        let e = check(&schema(), &json!({"nmae": "x"})).unwrap_err();
        assert!(e.contains("did you mean name?"), "{e}");
    }

    #[test]
    fn types_are_checked() {
        let e = check(&schema(), &json!({"zoom": "big"})).unwrap_err();
        assert!(e.contains("zoom must be number"), "{e}");
        assert!(check(&schema(), &json!({"level": 2.5})).is_err());
        assert!(check(&schema(), &json!({"level": 2})).is_ok());
        // Values are the command's to judge.
        assert!(check(&schema(), &json!({"state": "clear"})).is_ok());
        assert!(check(&schema(), &json!({"at": "here"})).is_err());
        assert!(check(&schema(), &json!({"at": [1, 2]})).is_ok());
    }

    #[test]
    fn null_open_and_schemaless_pass() {
        assert!(check(&schema(), &json!({"zoom": null, "parent": null})).is_ok());
        assert!(check(&schema(), &Value::Null).is_ok());
        assert!(check(&json!({"type": "object"}), &json!({"x": 1})).is_ok());
        let open = json!({"properties": {}, "additionalProperties": {"type": "string"}});
        assert!(check(&open, &json!({"x": "y"})).is_ok());
        assert!(check(&schema(), &json!([1])).is_err());
    }

    #[test]
    fn none_refuses_any_argument() {
        assert!(none(&json!({})).is_ok());
        assert!(none(&Value::Null).is_ok());
        let e = none(&json!({"path": "/x"})).unwrap_err();
        assert!(e.contains("takes no arguments"), "{e}");
    }
}
