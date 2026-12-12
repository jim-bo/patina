//! Checking an annotation save against the user's permissions.
//!
//! Clients save a slide's whole GeoJSON collection, as the local store
//! does. The server compares it with the stored one, feature by feature
//! (by `id`), and decides per feature: a new one needs the right to
//! annotate and is stamped with the user as author and owner; a changed or
//! deleted one needs the right to edit its owner's annotations. Author and
//! owner are kept from the stored copy, so a client cannot take over
//! someone else's annotation by rewriting its `owner` field.

use std::collections::BTreeMap;

use patina_core::{Access, Action};
use serde_json::Value;

fn features(v: &Value) -> &[Value] {
    v["features"].as_array().map_or(&[], Vec::as_slice)
}

fn id_of(f: &Value) -> Option<&str> {
    f["id"]
        .as_str()
        .or_else(|| f["properties"]["id"].as_str())
        .filter(|s| !s.is_empty())
}

fn patina_field<'a>(f: &'a Value, key: &str) -> Option<&'a str> {
    f["properties"]["patina"][key]
        .as_str()
        .filter(|s| !s.is_empty())
}

/// The owner of a stored feature: its `owner`, else its `author`.
pub fn owner_of(f: &Value) -> Option<&str> {
    patina_field(f, "owner").or_else(|| patina_field(f, "author"))
}

fn name_of(f: &Value) -> String {
    f["properties"]["name"]
        .as_str()
        .map(|n| format!(" \"{n}\""))
        .unwrap_or_default()
}

fn set_patina(f: &mut Value, key: &str, value: Option<&str>) {
    let Some(props) = f.get_mut("properties").and_then(Value::as_object_mut) else {
        return;
    };
    let p = props
        .entry("patina")
        .or_insert_with(|| Value::Object(Default::default()));
    if let Some(p) = p.as_object_mut() {
        match value {
            Some(v) => {
                p.insert(key.into(), v.into());
            }
            None => {
                p.remove(key);
            }
        }
    }
}

/// A feature as compared between saves: every number as a float (clients
/// may write 100 or 100.0), and without the client's own bookkeeping
/// (`patina.revision`) or an empty `patina` object.
fn canonical(v: &Value) -> Value {
    fn walk(v: &Value) -> Value {
        match v {
            Value::Number(n) => n.as_f64().map_or_else(|| v.clone(), Value::from),
            Value::Array(a) => Value::Array(a.iter().map(walk).collect()),
            Value::Object(o) => {
                Value::Object(o.iter().map(|(k, v)| (k.clone(), walk(v))).collect())
            }
            _ => v.clone(),
        }
    }
    let mut v = walk(v);
    if let Some(props) = v.get_mut("properties").and_then(Value::as_object_mut) {
        if let Some(p) = props.get_mut("patina").and_then(Value::as_object_mut) {
            p.remove("revision");
        }
        if props
            .get("patina")
            .and_then(Value::as_object)
            .is_some_and(|p| p.is_empty())
        {
            props.remove("patina");
        }
    }
    v
}

/// True when a save leaves a feature as it was.
fn same(new: &Value, old: &Value) -> bool {
    new == old || canonical(new) == canonical(old)
}

/// What a save changes.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Changes {
    pub added: usize,
    pub changed: usize,
    pub deleted: usize,
}

/// Check `new` against `old` for `access`, and return the collection to
/// store, with authors and owners filled in, plus a summary. `Err` carries
/// the reason the first forbidden change is refused.
pub fn check_save(
    access: &Access,
    old: &Value,
    mut new: Value,
    now: &str,
) -> Result<(Value, Changes), String> {
    if new["type"] != "FeatureCollection" || !new["features"].is_array() {
        return Err("annotations must be a GeoJSON FeatureCollection".into());
    }
    let privileged = access.allows(Action::EditOthersAnnotations);
    let stored: BTreeMap<&str, &Value> = features(old)
        .iter()
        .filter_map(|f| Some((id_of(f)?, f)))
        .collect();
    let mut seen = std::collections::BTreeSet::new();
    let mut changes = Changes::default();
    let list = new["features"].as_array_mut().expect("checked above");
    for f in list.iter_mut() {
        if !f.is_object() {
            return Err("every feature must be a GeoJSON object".into());
        }
        if !f["properties"].is_object() {
            f["properties"] = Value::Object(Default::default());
        }
        let Some(id) = id_of(f).map(str::to_owned) else {
            return Err("every annotation needs an id".into());
        };
        if !seen.insert(id.clone()) {
            return Err(format!("two annotations share the id {id}"));
        }
        match stored.get(id.as_str()) {
            None => {
                access.check(Action::Annotate)?;
                // A new annotation is the user's, unless someone allowed to
                // edit others' work (an agent drawing for a reader, say)
                // names another owner.
                let author = access.user.clone();
                let owner = match owner_of(f) {
                    Some(o) if privileged => o.to_owned(),
                    _ => author.clone(),
                };
                set_patina(f, "author", Some(&author));
                set_patina(f, "owner", Some(&owner));
                if patina_field(f, "created").is_none() {
                    set_patina(f, "created", Some(now));
                }
                changes.added += 1;
            }
            Some(old_f) => {
                let old_owner = owner_of(old_f).map(str::to_owned);
                // Keep the stored author and creation time; keep the owner
                // unless a privileged user changes it.
                set_patina(f, "author", patina_field(old_f, "author"));
                if patina_field(old_f, "created").is_some() {
                    set_patina(f, "created", patina_field(old_f, "created"));
                }
                if !privileged || owner_of(f).is_none() {
                    set_patina(f, "owner", old_owner.as_deref());
                }
                if !same(f, old_f) {
                    access
                        .check_annotation(old_owner.as_deref())
                        .map_err(|why| format!("Cannot change annotation{}: {why}", name_of(f)))?;
                    changes.changed += 1;
                }
            }
        }
    }
    for (id, f) in &stored {
        if !seen.contains(*id) {
            access
                .check_annotation(owner_of(f))
                .map_err(|why| format!("Cannot delete annotation{}: {why}", name_of(f)))?;
            changes.deleted += 1;
        }
    }
    Ok((new, changes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_re_exported_feature_is_unchanged() {
        let stored = json!({"type": "Feature", "id": "a",
            "geometry": {"type": "Point", "coordinates": [100, 5]},
            "properties": {"name": "x", "patina": {"owner": "alice"}}});
        let sent = json!({"type": "Feature", "id": "a",
            "geometry": {"type": "Point", "coordinates": [100.0, 5.0]},
            "properties": {"name": "x", "patina": {"owner": "alice", "revision": 3}}});
        assert!(same(&sent, &stored));
        let moved = json!({"type": "Feature", "id": "a",
            "geometry": {"type": "Point", "coordinates": [101.0, 5.0]},
            "properties": {"name": "x", "patina": {"owner": "alice"}}});
        assert!(!same(&moved, &stored));
    }
    use patina_core::{GroupRole, PermissionLevel};
    use serde_json::json;

    fn access(user: &str, level: PermissionLevel) -> Access {
        Access {
            user: user.into(),
            owner: "alice".into(),
            group: Some("lab".into()),
            level: Some(level),
            role: Some(GroupRole::Member),
            admin: false,
        }
    }

    fn feature(id: &str, owner: Option<&str>, x: f64) -> Value {
        let mut f = json!({
            "type": "Feature", "id": id,
            "geometry": {"type": "Point", "coordinates": [x, 0.0]},
            "properties": {"objectType": "annotation"}
        });
        if let Some(o) = owner {
            f["properties"]["patina"] = json!({"author": o, "owner": o});
        }
        f
    }

    fn fc(fs: Vec<Value>) -> Value {
        json!({"type": "FeatureCollection", "features": fs})
    }

    #[test]
    fn new_annotations_are_stamped_with_the_user() {
        let a = access("bob", PermissionLevel::ReadAnnotate);
        let (out, ch) = check_save(
            &a,
            &fc(vec![]),
            fc(vec![feature("1", Some("alice"), 0.0)]),
            "t",
        )
        .unwrap();
        assert_eq!(ch.added, 1);
        assert_eq!(owner_of(&out["features"][0]), Some("bob"));
        assert_eq!(out["features"][0]["properties"]["patina"]["created"], "t");
    }

    #[test]
    fn read_annotate_cannot_touch_others() {
        let a = access("bob", PermissionLevel::ReadAnnotate);
        let old = fc(vec![
            feature("1", Some("alice"), 0.0),
            feature("2", Some("bob"), 0.0),
        ]);
        // Moving bob's own is fine.
        let new = fc(vec![
            feature("1", Some("alice"), 0.0),
            feature("2", Some("bob"), 5.0),
        ]);
        assert_eq!(check_save(&a, &old, new, "t").unwrap().1.changed, 1);
        // Moving alice's is not.
        let new = fc(vec![
            feature("1", Some("alice"), 5.0),
            feature("2", Some("bob"), 0.0),
        ]);
        let why = check_save(&a, &old, new, "t").unwrap_err();
        assert!(why.contains("belongs to alice"), "{why}");
        // Nor is deleting it.
        let new = fc(vec![feature("2", Some("bob"), 0.0)]);
        assert!(
            check_save(&a, &old, new, "t")
                .unwrap_err()
                .contains("delete")
        );
        // Rewriting the owner does not help: the stored owner counts.
        let new = fc(vec![
            feature("1", Some("bob"), 5.0),
            feature("2", Some("bob"), 0.0),
        ]);
        assert!(check_save(&a, &old, new, "t").is_err());
    }

    #[test]
    fn missing_owner_fields_are_kept_from_the_store() {
        let a = access("bob", PermissionLevel::ReadAnnotate);
        let old = fc(vec![feature("1", Some("alice"), 0.0)]);
        // A client that drops the patina block changes nothing else.
        let new = fc(vec![feature("1", None, 0.0)]);
        let (out, ch) = check_save(&a, &old, new, "t").unwrap();
        assert_eq!(ch, Changes::default());
        assert_eq!(owner_of(&out["features"][0]), Some("alice"));
    }

    #[test]
    fn read_write_edits_everything() {
        let a = access("bob", PermissionLevel::ReadWrite);
        let old = fc(vec![feature("1", Some("alice"), 0.0)]);
        let new = fc(vec![]);
        assert_eq!(check_save(&a, &old, new, "t").unwrap().1.deleted, 1);
    }

    #[test]
    fn bad_input_is_refused() {
        let a = access("alice", PermissionLevel::Private);
        assert!(check_save(&a, &fc(vec![]), json!({"type": "Feature"}), "t").is_err());
        let dup = fc(vec![feature("1", None, 0.0), feature("1", None, 1.0)]);
        assert!(check_save(&a, &fc(vec![]), dup, "t").is_err());
    }
}
