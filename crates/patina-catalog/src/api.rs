//! The catalog's answers as JSON, shared by the desktop's `catalog.*`
//! commands and the server's `/api/v1/catalog` routes and MCP tools, so an
//! agent sees the same shapes whichever Patina it talks to.
//!
//! Arguments are the commands' own: `query` for a search; `filter` and
//! `where` (a [`SlideQuery`]), `slides` (names or keys) and `limit` for a
//! dataset's slides; `layers` (ids, default all) and `phi_check` for a plan
//! or a load.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use patina_core::scans::{Scan, ScanSet};
use serde_json::{Value, json};

use crate::{Entry, Layer, Lock, LockRow, Query, SlideQuery, SlideRow};

/// Slides per register request: the server opens each one from its bucket
/// (about a second each) before it answers, so batches stay well inside a
/// client's request timeout.
pub const BATCH: usize = 25;

/// A catalog label as a project dataset name ("tumor" → "Tumor").
pub fn dataset_name(label: &str) -> String {
    let mut c = label.trim().chars();
    c.next()
        .map(|f| f.to_uppercase().chain(c).collect())
        .unwrap_or_default()
}

/// One lock row as JSON.
pub fn row_json(r: &LockRow) -> Value {
    json!({
        "key": r.key, "url": r.url, "size": r.size, "checksum": r.checksum,
        "case": r.case, "slide": r.slide, "role": r.role, "dataset": r.dataset,
        "stain": r.stain, "licence": r.licence, "action": r.action,
    })
}

/// The slide query of `args`: `filter` (words, or terms) and `where`
/// (terms such as `organ:ovary -fixative:formalin objective:>=40`).
pub fn slide_query(args: &Value) -> SlideQuery {
    let text = format!(
        "{} {}",
        args["filter"].as_str().unwrap_or(""),
        args["where"].as_str().unwrap_or("")
    );
    SlideQuery::parse(&text)
}

/// A search (`query`: words and `facet:value` terms): the loadable
/// datasets that match, and the facet counts.
pub fn search_json(entries: &[Entry], query: &str) -> Value {
    let q = Query::parse(query);
    let hits: Vec<Value> = crate::search(entries, &q)
        .into_iter()
        .map(|e| {
            let mut j = e.summary();
            j["description"] = e.description.clone().into();
            j
        })
        .collect();
    let facets: serde_json::Map<String, Value> = crate::facet_counts(entries, &q)
        .into_iter()
        .map(|(f, vals)| {
            let list: Vec<Value> = vals
                .iter()
                .map(|c| json!({"value": c.value, "count": c.count, "picked": c.picked}))
                .collect();
            (f.key().to_owned(), Value::Array(list))
        })
        .collect();
    json!({"query": q.text(), "count": hits.len(), "datasets": hits, "facets": facets})
}

/// One dataset: its summary, licence, citation, file rules, layers (with
/// the slides each covers, once resolved) and its lock's totals.
pub fn show_json(e: &Entry, lock: Option<&Lock>) -> Value {
    let mut j = e.summary();
    j["licence_note"] = e.licence_note.clone().into();
    j["citation"] = e.citation.clone().into();
    j["description"] = e.description.clone().into();
    j["files"] = e
        .files
        .iter()
        .map(|r| json!({"match": r.pattern, "role": r.role}))
        .collect();
    j["layers"] = e
        .layers
        .iter()
        .map(|l| {
            json!({
                "id": l.id, "title": l.title, "maker": l.maker,
                "format": l.format, "becomes": l.becomes,
                "description": l.description,
                "on_request": l.on_request,
                "slides": lock.map(|k| l.coverage(k)),
                "bytes": lock.map(|k| l.covers(k).1),
            })
        })
        .collect();
    if let Some(l) = lock {
        let (n, bytes) = l.slide_totals();
        j["lock"] = json!({"resolved": l.resolved, "slides": n, "slide_bytes": bytes, "files": l.rows.len()});
    }
    j
}

/// A dataset's slides that `args` chooses (`filter`, `where`), the first
/// `limit` (default 50) with their fields, and the field facets of all.
pub fn slides_json(entry: &Entry, lock: &Lock, args: &Value) -> Value {
    let q = slide_query(args);
    let limit = args["limit"].as_u64().unwrap_or(50) as usize;
    let all = crate::slide_rows(entry, lock);
    let rows: Vec<SlideRow> = all.into_iter().filter(|r| q.matches(r)).collect();
    let facets: serde_json::Map<String, Value> = crate::slide_facets(&rows)
        .into_iter()
        .map(|(k, v)| {
            (
                k,
                v.into_iter()
                    .map(|(value, count)| json!({"value": value, "count": count}))
                    .collect(),
            )
        })
        .collect();
    json!({
        "total": rows.len(),
        "bytes": rows.iter().map(|r| r.lock.size).sum::<u64>(),
        "slides": rows
            .iter()
            .take(limit)
            .map(|r| {
                let mut j = row_json(r.lock);
                for (k, v) in &r.fields {
                    if j.get(k).is_none() && !v.is_empty() {
                        j[k] = json!(v);
                    }
                }
                j
            })
            .collect::<Vec<_>>(),
        "facets": facets,
    })
}

/// The slides of a resolved dataset that `args` chooses: `slides` (names
/// or keys; all when absent) narrowed by `filter` and `where`.
pub fn choose(entry: &Entry, lock: &Lock, args: &Value) -> Result<Vec<LockRow>, String> {
    let q = slide_query(args);
    let wanted: Vec<&str> = args["slides"]
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let named: std::collections::HashSet<&str> = wanted.iter().copied().collect();
    let picked: Vec<LockRow> = crate::slide_rows(entry, lock)
        .into_iter()
        .filter(|r| {
            named.is_empty()
                || named.contains(r.lock.slide.as_str())
                || named.contains(r.lock.key.as_str())
        })
        .filter(|r| q.matches(r))
        .map(|r| r.lock.clone())
        .collect();
    if picked.is_empty() {
        return Err(no_match(entry, lock, args, &wanted));
    }
    Ok(picked)
}

/// Why nothing matched, with what the dataset's names look like, so the
/// next try can do better (N36: "C3L" in a study whose cases are named
/// 01CO001 gave a bare "no slides that match").
fn no_match(entry: &Entry, lock: &Lock, args: &Value, wanted: &[&str]) -> String {
    let rows = crate::slide_rows(entry, lock);
    let mut cases: Vec<&str> = rows.iter().map(|r| r.lock.case.as_str()).collect();
    cases.sort_unstable();
    cases.dedup();
    let asked: Vec<String> = ["filter", "where"]
        .iter()
        .filter_map(|k| args[*k].as_str().filter(|s| !s.trim().is_empty()))
        .map(|s| format!("{s:?}"))
        .chain(wanted.iter().map(|w| format!("slide {w:?}")))
        .collect();
    let example = |v: &[&str]| v.iter().take(3).copied().collect::<Vec<_>>().join(", ");
    let slides: Vec<&str> = rows.iter().map(|r| r.lock.slide.as_str()).collect();
    format!(
        "{} has no slides that match {}. Its {} slides are in {} cases named like {} (slides like {}); \
         a word matches part of a case, slide, label or stain, and field:value matches a column exactly \
         (catalog.slides lists them)",
        entry.id,
        if asked.is_empty() {
            "that".to_owned()
        } else {
            asked.join(" and ")
        },
        rows.len(),
        cases.len(),
        example(&cases),
        example(&slides),
    )
}

/// The layers `args` asks for (`layers`: ids), or all of the entry's.
pub fn pick_layers(entry: &Entry, args: &Value) -> Result<Vec<Layer>, String> {
    let Some(asked) = args["layers"].as_array() else {
        return Ok(entry.usual_layers());
    };
    asked
        .iter()
        .map(|v| {
            let want = v.as_str().unwrap_or_default();
            entry
                .layers
                .iter()
                .find(|l| l.id == want)
                .cloned()
                .ok_or_else(|| {
                    let have: Vec<&str> = entry.layers.iter().map(|l| l.id.as_str()).collect();
                    format!(
                        "{} has no layer {want:?} (it has: {})",
                        entry.id,
                        if have.is_empty() {
                            "none".to_owned()
                        } else {
                            have.join(", ")
                        }
                    )
                })
        })
        .collect()
}

/// The scans among `picked` that can be read from where they are published:
/// the Imaging Data Commons' public buckets.
pub fn scans_of(entry: &Entry, lock: &Lock, picked: &[LockRow]) -> ScanSet {
    let keys: BTreeSet<&str> = picked
        .iter()
        .filter(|r| r.role == "series")
        .map(|r| r.key.as_str())
        .collect();
    let rows = if keys.is_empty() {
        Vec::new()
    } else {
        crate::slide_rows(entry, lock)
    };
    let scans = rows
        .iter()
        .filter(|r| keys.contains(r.lock.key.as_str()))
        .filter_map(|r| {
            let (bucket, uuid) = r.lock.url.strip_prefix("s3://")?.split_once('/')?;
            let kind = match bucket {
                "idc-open-data" => "idc",
                "idc-open-data-cr" => "idc-nc",
                "idc-open-data-two" => "idc-2",
                _ => return None,
            };
            Some(Scan {
                key: format!("{kind}:{}", uuid.trim_end_matches('/')),
                case: r.lock.case.clone(),
                name: r.lock.slide.clone(),
                modality: r.get("modality").unwrap_or_default().to_owned(),
                images: r.get("images").and_then(|n| n.parse().ok()).unwrap_or(0),
            })
        })
        .collect();
    ScanSet {
        catalog: entry.id.clone(),
        title: entry.title.clone(),
        version: lock.version.clone(),
        licence: entry.licence.clone(),
        citation: entry.citation.clone(),
        scans,
        ..ScanSet::default()
    }
}

/// What loading `picked` with `layers` would do, without doing it: the
/// slides (streamed, nothing copied) and those that are download-only,
/// cases and datasets, each layer's files still to fetch into `dir` against
/// the free space there, and whether the slides are checked for PHI.
/// `target` says where they would go.
pub fn plan_json(
    entry: &Entry,
    lock: &Lock,
    picked: &[LockRow],
    layers: &[Layer],
    dir: &Path,
    phi_check: bool,
    target: Value,
) -> Value {
    let (rows, skipped): (Vec<_>, Vec<_>) = picked.iter().partition(|r| crate::copies::opens(r));
    let cases: BTreeSet<&str> = rows.iter().map(|r| r.case.as_str()).collect();
    let mut datasets: BTreeMap<String, usize> = BTreeMap::new();
    for r in &rows {
        let n = dataset_name(&r.dataset);
        if !n.is_empty() {
            *datasets.entry(n).or_default() += 1;
        }
    }
    let free = {
        let mut d = dir;
        loop {
            if d.exists() || d.parent().is_none() {
                break crate::free_space(d);
            }
            d = d.parent().unwrap_or(d);
        }
    };
    let mut fetch_total = 0u64;
    let layers: Vec<Value> = layers
        .iter()
        .map(|l| {
            let files: Vec<LockRow> = rows
                .iter()
                .filter_map(|r| l.row_for(lock, &r.slide))
                .collect();
            let refs: Vec<&LockRow> = files
                .iter()
                .filter(|r| crate::copies::held(r).is_none())
                .collect();
            let need = crate::bytes_needed(&refs, dir);
            fetch_total += need;
            json!({
                "id": l.id,
                "title": l.title,
                "becomes": l.becomes,
                "slides": files.len(),
                "bytes": files.iter().map(|f| f.size).sum::<u64>(),
                "bytes_to_fetch": need,
            })
        })
        .collect();
    // The same 1 GB spare `patina catalog fetch` keeps.
    let fits = free.is_none_or(|f| fetch_total.saturating_add(1 << 30) <= f);
    json!({
        "id": entry.id,
        "title": entry.title,
        "version": lock.version,
        "licence": entry.licence,
        "terms": entry.terms,
        "target": target,
        "slides": rows.len(),
        "cases": cases.len(),
        "datasets": datasets,
        "stream_bytes": rows.iter().map(|r| r.size).sum::<u64>(),
        "copied_bytes": 0,
        "download_only": skipped.iter().map(|r| r.slide.as_str()).collect::<Vec<_>>(),
        "layers": layers,
        "fetch_bytes": fetch_total,
        "free_bytes": free,
        "fits": fits,
        "phi": if phi_check {
            json!({"check": true, "state": "flagged or no_findings, as the check finds"})
        } else {
            json!({"check": false, "state": patina_core::setup::PUBLIC_SOURCE})
        },
    })
}

/// Register requests (the body of `POST /projects/{p}/slides/register`)
/// for streamable `rows` of `lock`: one dataset per label, at most
/// [`BATCH`] slides each, every slide with its case and what the catalog
/// says about it as key-values. Each comes with its dataset name and the
/// number of slides in it.
pub fn register_bodies(
    lock: &Lock,
    rows: &[&LockRow],
    phi_check: bool,
) -> Vec<(String, usize, Value)> {
    let catalog = format!("{} {}", lock.catalog, lock.version);
    let mut by_label: BTreeMap<String, Vec<&LockRow>> = BTreeMap::new();
    for r in rows {
        by_label
            .entry(dataset_name(&r.dataset))
            .or_default()
            .push(r);
    }
    let mut out = Vec::new();
    for (label, group) in &by_label {
        for chunk in group.chunks(BATCH) {
            let slides: Vec<Value> = chunk
                .iter()
                .map(|r| {
                    let mut kv = serde_json::Map::new();
                    for (k, v) in [
                        ("Catalog", catalog.as_str()),
                        ("Label", r.dataset.as_str()),
                        ("Stain", r.stain.as_str()),
                        ("Licence", r.licence.as_str()),
                        ("Source file", r.key.as_str()),
                    ] {
                        if !v.is_empty() {
                            kv.insert(k.into(), v.into());
                        }
                    }
                    json!({ "path": r.url, "name": r.slide, "case": r.case, "metadata": kv })
                })
                .collect();
            let mut body = json!({
                "slides": slides,
                "source": format!("catalog:{}", lock.catalog),
                "phi_check": phi_check,
            });
            if !label.is_empty() {
                body["dataset"] = label.clone().into();
            }
            out.push((label.clone(), chunk.len(), body));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn uvm() -> (Entry, Lock) {
        let entries = crate::builtin();
        let e = crate::find(&entries, "tcga-uvm").unwrap().clone();
        let rows = (0..30)
            .map(|i| LockRow {
                key: format!("k{i}/s{i}.svs"),
                url: format!("s3://tcga-2-open/k{i}/s{i}.svs"),
                size: 100,
                case: format!("C{}", i / 2),
                slide: format!("s{i}"),
                role: "slide".into(),
                dataset: if i < 27 {
                    "tumor".into()
                } else {
                    String::new()
                },
                action: "stream".into(),
                ..Default::default()
            })
            .collect();
        let lock = Lock {
            catalog: "tcga-uvm".into(),
            version: "1".into(),
            rows,
            ..Default::default()
        };
        (e, lock)
    }

    #[test]
    fn register_bodies_batch_by_label() {
        let (_, lock) = uvm();
        let rows: Vec<&LockRow> = lock.rows.iter().collect();
        let b = register_bodies(&lock, &rows, false);
        let sizes: Vec<(String, usize)> = b.iter().map(|(l, n, _)| (l.clone(), *n)).collect();
        assert_eq!(
            sizes,
            [("".into(), 3), ("Tumor".into(), 25), ("Tumor".into(), 2)]
        );
        assert_eq!(b[1].2["dataset"], "Tumor");
        assert_eq!(b[1].2["source"], "catalog:tcga-uvm");
        assert_eq!(b[1].2["slides"][0]["metadata"]["Catalog"], "tcga-uvm 1");
        assert!(b[0].2.get("dataset").is_none());
    }

    /// N36: a filter that matches nothing says what the names look like.
    #[test]
    fn no_match_shows_what_names_look_like() {
        let (e, lock) = uvm();
        let err = choose(&e, &lock, &json!({"filter": "C3L"})).unwrap_err();
        assert!(err.contains("\"C3L\""), "{err}");
        assert!(
            err.contains("30 slides are in 15 cases named like C0, C1, C10"),
            "{err}"
        );
        assert!(err.contains("slides like s0, s1, s2"), "{err}");
        assert!(choose(&e, &lock, &json!({"filter": "c1"})).is_ok());
    }

    #[test]
    fn choose_by_name_and_where() {
        let (e, lock) = uvm();
        let one = choose(&e, &lock, &json!({"slides": ["s3"]})).unwrap();
        assert_eq!(one.len(), 1);
        assert!(choose(&e, &lock, &json!({"slides": ["nope"]})).is_err());
        assert_eq!(choose(&e, &lock, &json!({})).unwrap().len(), 30);
        assert!(pick_layers(&e, &json!({"layers": ["nope"]})).is_err());
        let plan = plan_json(
            &e,
            &lock,
            &one,
            &[],
            Path::new("/tmp"),
            false,
            json!({"kind": "x"}),
        );
        assert_eq!(plan["slides"], 1);
        assert_eq!(plan["phi"]["state"], "public_source");
    }
}
