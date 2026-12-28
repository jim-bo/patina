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
use serde_json::{Value, json};

pub(crate) fn features(v: &Value) -> &[Value] {
    v["features"].as_array().map_or(&[], Vec::as_slice)
}

pub(crate) fn id_of(f: &Value) -> Option<&str> {
    f["id"]
        .as_str()
        .or_else(|| f["properties"]["id"].as_str())
        .filter(|s| !s.is_empty())
}

/// An id for a feature that came without one: a hash of its geometry and
/// properties.
fn content_id(f: &Value) -> String {
    use sha2::Digest;
    let body =
        json!({"geometry": canonical(&f["geometry"]), "properties": canonical(&f["properties"])});
    let digest = sha2::Sha256::digest(body.to_string().as_bytes());
    let hex: String = digest[..8].iter().map(|b| format!("{b:02x}")).collect();
    format!("a-{hex}")
}

pub(crate) fn patina_field<'a>(f: &'a Value, key: &str) -> Option<&'a str> {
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

/// True when a feature is locked (`properties.isLocked` or `properties.locked`).
pub(crate) fn is_locked(f: &Value) -> bool {
    f["properties"]["isLocked"].as_bool().unwrap_or(false)
        || f["properties"]["locked"].as_bool().unwrap_or(false)
}

/// True when two features differ only in their lock flag.
fn same_except_lock(new: &Value, old: &Value) -> bool {
    let strip = |v: &Value| {
        let mut c = canonical(v);
        if let Some(props) = c.get_mut("properties").and_then(Value::as_object_mut) {
            props.remove("isLocked");
            props.remove("locked");
        }
        c
    };
    strip(new) == strip(old)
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
    new: Value,
    now: &str,
) -> Result<(Value, Changes), String> {
    check_save_with(access, old, new, now, false)
}

/// Like [`check_save`], optionally refusing changes to or deletions of locked
/// annotations unless they are unlocked first (used for server MCP agent saves).
pub fn check_save_with(
    access: &Access,
    old: &Value,
    mut new: Value,
    now: &str,
    enforce_locked: bool,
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
        // Older QuPath exports have no ids (N65): give each one made from
        // its geometry and properties, so saving the same file again
        // names the same annotations rather than adding them twice.
        if id_of(f).is_none() {
            let mut id = content_id(f);
            let base = id.clone();
            let mut n = 1;
            while seen.contains(&id) {
                n += 1;
                id = format!("{base}-{n}");
            }
            f["id"] = Value::String(id);
        }
        let id = id_of(f).expect("set above").to_owned();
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
                    if enforce_locked
                        && is_locked(old_f)
                        && !(!is_locked(f) && same_except_lock(f, old_f))
                    {
                        return Err(format!(
                            "Cannot change annotation{}: it is locked; unlock it first",
                            name_of(old_f)
                        ));
                    }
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
            if enforce_locked && is_locked(f) {
                return Err(format!(
                    "Cannot delete annotation{}: it is locked; unlock it first",
                    name_of(f)
                ));
            }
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

    fn access(user: &str, level: PermissionLevel) -> Access {
        Access {
            user: user.into(),
            owner: "alice".into(),
            group: Some("lab".into()),
            level: Some(level),
            role: Some(GroupRole::Member),
            admin: false,
            shared: None,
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

    /// N65: features with no id (older QuPath exports) refused the whole
    /// save. They get ids from their content, the same on every save.
    #[test]
    fn features_without_ids_get_stable_ones() {
        let a = access("bob", PermissionLevel::ReadAnnotate);
        let bare = |x: f64| {
            json!({"type": "Feature",
                   "geometry": {"type": "Point", "coordinates": [x, 0.0]},
                   "properties": {"objectType": "annotation"}})
        };
        let sent = fc(vec![bare(1.0), bare(2.0), bare(2.0)]);
        let (stored, ch) = check_save(&a, &fc(vec![]), sent.clone(), "t").unwrap();
        assert_eq!(ch.added, 3);
        let ids: Vec<&str> = features(&stored).iter().filter_map(id_of).collect();
        assert_eq!(ids.len(), 3);
        assert!(ids[0].starts_with("a-") && ids[1] != ids[2], "{ids:?}");
        // Saving the same file again changes nothing.
        let (again, ch) = check_save(&a, &stored, sent, "t2").unwrap();
        assert_eq!(ch, Changes::default());
        let ids2: Vec<&str> = features(&again).iter().filter_map(id_of).collect();
        assert_eq!(ids, ids2);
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

    #[test]
    fn enforce_locked_refuses_changes_and_deletions_until_unlocked() {
        let a = access("alice", PermissionLevel::Private);
        let locked = json!({
            "type": "Feature",
            "id": "a1",
            "geometry": {"type": "Point", "coordinates": [1.0, 2.0]},
            "properties": {
                "objectType": "annotation",
                "name": "Margin",
                "isLocked": true,
                "classification": {"name": "Tumor"},
                "patina": {"author": "alice", "owner": "alice"}
            }
        });
        let old = fc(vec![locked.clone()]);

        // Changing class while still locked is refused.
        let mut reclassed = locked.clone();
        reclassed["properties"]["classification"] = json!({"name": "Stroma"});
        let why = check_save_with(&a, &old, fc(vec![reclassed.clone()]), "t", true).unwrap_err();
        assert!(why.contains("locked"), "{why}");
        assert!(why.contains("Margin"), "{why}");

        // Dropping isLocked and changing class in the same save is also refused.
        let mut drop_and_edit = reclassed.clone();
        drop_and_edit["properties"]
            .as_object_mut()
            .unwrap()
            .remove("isLocked");
        let why = check_save_with(&a, &old, fc(vec![drop_and_edit]), "t", true).unwrap_err();
        assert!(why.contains("locked"), "{why}");

        // Deleting a locked feature is refused.
        let why = check_save_with(&a, &old, fc(vec![]), "t", true).unwrap_err();
        assert!(why.contains("delete") && why.contains("locked"), "{why}");

        // Non-agent saves (enforce_locked = false) still allow editing/deleting.
        assert!(check_save(&a, &old, fc(vec![reclassed]), "t").is_ok());

        // Leaving the locked feature untouched while adding another succeeds.
        let extra = feature("a2", Some("alice"), 5.0);
        let (_, ch) =
            check_save_with(&a, &old, fc(vec![locked.clone(), extra]), "t", true).unwrap();
        assert_eq!(ch.added, 1);
        assert_eq!(ch.changed, 0);

        // Unlocking it first (changing only isLocked) succeeds.
        let mut unlocked = locked.clone();
        unlocked["properties"]["isLocked"] = json!(false);
        let (after_unlock, ch) =
            check_save_with(&a, &old, fc(vec![unlocked.clone()]), "t", true).unwrap();
        assert_eq!(ch.changed, 1);

        // Once unlocked, editing and deleting succeed.
        let mut edited = unlocked;
        edited["properties"]["classification"] = json!({"name": "Stroma"});
        assert!(check_save_with(&a, &after_unlock, fc(vec![edited]), "t", true).is_ok());
        assert!(check_save_with(&a, &after_unlock, fc(vec![]), "t", true).is_ok());
    }
}
