//! A method's parameters: the part of JSON Schema a form can show, checked
//! before anything runs. A rule this can't enforce is refused in the
//! manifest, not skipped.

use serde_json::{Map, Value};

const KINDS: [&str; 4] = ["number", "integer", "string", "boolean"];

pub(crate) fn check_schema(schema: &Value) -> Result<(), String> {
    if schema.is_null() {
        return Ok(());
    }
    let top = schema
        .as_object()
        .ok_or("`params_schema` must be a table")?;
    if let Some(key) = unknown(top, &["type", "properties", "required", "description"]) {
        return Err(format!("`params_schema.{key}` is not supported"));
    }
    if schema["type"] != "object" {
        return Err("`params_schema.type` must be \"object\"".into());
    }
    let none = Map::new();
    let props = match &schema["properties"] {
        Value::Null => &none,
        v => v
            .as_object()
            .ok_or("`params_schema.properties` must be a table")?,
    };
    for (name, p) in props {
        let at = |what: String| format!("parameter `{name}`: {what}");
        let table = p.as_object().ok_or_else(|| at("must be a table".into()))?;
        let known = [
            "type",
            "title",
            "description",
            "default",
            "enum",
            "minimum",
            "maximum",
        ];
        if let Some(key) = unknown(table, &known) {
            return Err(at(format!("`{key}` is not supported")));
        }
        let kind = p["type"].as_str().unwrap_or_default();
        if !KINDS.contains(&kind) {
            return Err(at(format!("`type` must be one of {}", KINDS.join(", "))));
        }
        for limit in ["minimum", "maximum"] {
            if let Some(v) = table.get(limit)
                && !(v.is_number() && ["number", "integer"].contains(&kind))
            {
                return Err(at(format!("`{limit}` goes with a number")));
            }
        }
        if let Some(choices) = table.get("enum")
            && choices.as_array().is_none_or(Vec::is_empty)
        {
            return Err(at("`enum` must be a list of choices".into()));
        }
        if let Some(default) = table.get("default") {
            check(name, p, default).map_err(|e| format!("the default of {e}"))?;
        }
    }
    if !schema["required"].is_null() {
        let list = schema["required"].as_array();
        let names = list.ok_or("`params_schema.required` must be a list")?;
        for n in names {
            if !n.as_str().is_some_and(|n| props.contains_key(n)) {
                return Err(format!(
                    "`params_schema.required` names {n}, which is no parameter"
                ));
            }
        }
    }
    Ok(())
}

fn unknown<'a>(table: &'a Map<String, Value>, known: &[&str]) -> Option<&'a String> {
    table.keys().find(|k| !known.contains(&k.as_str()))
}

fn check(name: &str, p: &Value, v: &Value) -> Result<(), String> {
    let kind = p["type"].as_str().unwrap_or_default();
    let right = match kind {
        "number" => v.is_number(),
        "integer" => v.is_i64() || v.is_u64() || v.as_f64().is_some_and(|f| f.fract() == 0.0),
        "string" => v.is_string(),
        _ => v.is_boolean(),
    };
    if !right {
        return Err(
            format!("`{name}` must be a {kind}, not {v}").replace("a integer", "an integer")
        );
    }
    if let Some(choices) = p["enum"].as_array()
        && !choices.contains(v)
    {
        let all: Vec<_> = choices.iter().map(Value::to_string).collect();
        return Err(format!("`{name}` must be one of {}", all.join(", ")));
    }
    if let Some(n) = v.as_f64() {
        if p["minimum"].as_f64().is_some_and(|min| n < min) {
            return Err(format!(
                "`{name}` must be at least {}, not {v}",
                p["minimum"]
            ));
        }
        if p["maximum"].as_f64().is_some_and(|max| n > max) {
            return Err(format!(
                "`{name}` must be at most {}, not {v}",
                p["maximum"]
            ));
        }
    }
    Ok(())
}

pub(crate) fn resolve(
    schema: &Value,
    args: &Map<String, Value>,
) -> Result<Map<String, Value>, String> {
    let none = Map::new();
    let props = schema["properties"].as_object().unwrap_or(&none);
    if let Some(name) = args.keys().find(|k| !props.contains_key(*k)) {
        return Err(format!("the method has no parameter `{name}`"));
    }
    let required = |n: &str| {
        let list = schema["required"].as_array();
        list.is_some_and(|l| l.iter().any(|v| v == n))
    };
    let mut out = Map::new();
    for (name, p) in props {
        match args.get(name).or_else(|| p.get("default")) {
            Some(v) => {
                check(name, p, v)?;
                out.insert(name.clone(), v.clone());
            }
            None if required(name) => return Err(format!("`{name}` is needed")),
            None => {}
        }
    }
    Ok(out)
}
