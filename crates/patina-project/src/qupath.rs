//! Import a QuPath project (`project.qpproj`) into a Patina project.
//!
//! QuPath's project file is JSON (see `DefaultProject.writeProject` in the
//! QuPath source): `uri` (where the project was when last saved), and
//! `images`, each with a `serverBuilder` naming the image URI and reader
//! arguments, plus `imageName`, `description`, `metadata` (a string map)
//! and `tags`. Patina takes the slides, names, descriptions, metadata and
//! tags. It does not read `data/<id>/data.qpdata` (Java-serialised objects);
//! annotations come across as GeoJSON exported from QuPath.
//!
//! If the project folder has moved since QuPath saved it, image paths that
//! were inside the old folder are looked for at the same place inside the
//! new one, as QuPath itself does.

use std::path::{Path, PathBuf};

use patina_core::project::{NewSlide, ProjectId, ProjectStore};
use patina_core::{PatinaError, Result};
use serde::Serialize;
use serde_json::Value;

/// The source QuPath metadata is filed under.
pub const SOURCE: &str = "import:qupath";

/// One image of a QuPath project.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Entry {
    pub name: String,
    /// A file path (decoded from QuPath's `file:` URI), or the URI as given
    /// for anything else.
    pub uri: String,
    pub series: Option<u32>,
    pub description: String,
    pub metadata: Vec<(String, String)>,
    pub tags: Vec<String>,
    /// The file is not where the project says.
    pub missing: bool,
}

/// What an import did.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Report {
    pub project_name: String,
    pub added: usize,
    /// Images whose files were not found; they are still added, so they
    /// can be relinked later.
    pub missing: Vec<String>,
}

/// Decode a `file:` URI to a path; other URIs come back unchanged.
pub fn uri_to_path(uri: &str) -> String {
    let Some(rest) = uri.strip_prefix("file:") else {
        return uri.to_owned();
    };
    let rest = rest.strip_prefix("//").unwrap_or(rest);
    let decoded = percent_decode(rest);
    // `/C:/data/x.svs` on Windows.
    let b = decoded.as_bytes();
    if b.len() > 2 && b[0] == b'/' && b[1].is_ascii_alphabetic() && b[2] == b':' {
        return decoded[1..].to_owned();
    }
    decoded
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let Some(v) = std::str::from_utf8(&b[i + 1..i + 3])
                .ok()
                .and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            out.push(v);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The first `uri` in a (possibly wrapped) server builder, and its series.
fn builder_uri(b: &Value) -> Option<(String, Option<u32>)> {
    if let Some(u) = b["uri"].as_str() {
        let args: Vec<&str> = b["args"]
            .as_array()
            .map(|a| a.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        let series = args
            .windows(2)
            .find(|w| w[0] == "--series")
            .and_then(|w| w[1].parse().ok());
        return Some((u.to_owned(), series));
    }
    for key in ["builder", "serverBuilder"] {
        if let Some(r) = builder_uri(&b[key]) {
            return Some(r);
        }
    }
    if let Some(list) = b["builders"].as_array() {
        return list.iter().find_map(builder_uri);
    }
    if let Some(u) = b["uris"].as_array().and_then(|a| a.first()?.as_str()) {
        return Some((u.to_owned(), None));
    }
    None
}

/// Find `project.qpproj` given the file or its folder.
pub fn project_file(path: &Path) -> PathBuf {
    if path.is_dir() {
        path.join("project.qpproj")
    } else {
        path.to_path_buf()
    }
}

/// Read the images of a QuPath project.
pub fn read(path: &Path) -> Result<(String, Vec<Entry>)> {
    let file = project_file(path);
    let text = std::fs::read_to_string(&file)?;
    let v: Value = serde_json::from_str(&text)
        .map_err(|e| PatinaError::Backend(format!("{}: {e}", file.display())))?;
    let images = v["images"].as_array().ok_or_else(|| {
        PatinaError::Backend(format!(
            "{}: no images list; is it a QuPath project?",
            file.display()
        ))
    })?;
    let dir = file.parent().unwrap_or(Path::new("."));
    let name = dir.file_name().map_or_else(
        || "QuPath project".into(),
        |n| n.to_string_lossy().into_owned(),
    );
    // Where QuPath last saved the project, to fix up moved projects.
    let old_dir = v["uri"]
        .as_str()
        .map(uri_to_path)
        .and_then(|p| Path::new(&p).parent().map(Path::to_path_buf));
    let mut out = Vec::new();
    for img in images {
        let Some((uri, series)) = builder_uri(&img["serverBuilder"]) else {
            continue;
        };
        let mut path = uri_to_path(&uri);
        let is_file = uri.starts_with("file:");
        let mut missing = is_file && !Path::new(&path).exists();
        if missing
            && let Some(old) = &old_dir
            && let Ok(rel) = Path::new(&path).strip_prefix(old)
        {
            let moved = dir.join(rel);
            if moved.exists() {
                path = moved.to_string_lossy().into_owned();
                missing = false;
            }
        }
        let metadata = img["metadata"]
            .as_object()
            .map(|m| {
                m.iter()
                    .map(|(k, v)| {
                        let v = v.as_str().map_or_else(|| v.to_string(), str::to_owned);
                        (k.clone(), v)
                    })
                    .collect()
            })
            .unwrap_or_default();
        let tags = img["tags"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        let name = img["imageName"].as_str().map_or_else(
            || {
                Path::new(&path)
                    .file_name()
                    .map_or_else(|| path.clone(), |n| n.to_string_lossy().into_owned())
            },
            str::to_owned,
        );
        out.push(Entry {
            name,
            uri: path,
            series,
            description: img["description"].as_str().unwrap_or("").to_owned(),
            metadata,
            tags,
            missing,
        });
    }
    Ok((name, out))
}

/// Add a QuPath project's images to `project`, with their names,
/// descriptions, metadata (under [`SOURCE`]) and tags.
pub async fn import(store: &dyn ProjectStore, project: &ProjectId, path: &Path) -> Result<Report> {
    let (name, entries) = read(path)?;
    let mut report = Report {
        project_name: name,
        ..Default::default()
    };
    for e in entries {
        let id = store
            .add_slide(
                project,
                NewSlide {
                    name: e.name.clone(),
                    uri: e.uri.clone(),
                    description: e.description.clone(),
                    series: e.series,
                    ..Default::default()
                },
            )
            .await?;
        let ids = [id];
        if !e.metadata.is_empty() {
            store
                .set_metadata(project, &ids, SOURCE, &e.metadata)
                .await?;
        }
        if !e.tags.is_empty() {
            store.tag_slides(project, &ids, &e.tags, &[]).await?;
        }
        if e.missing {
            report.missing.push(e.name);
        }
        report.added += 1;
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_file_uris() {
        assert_eq!(
            uri_to_path("file:/data/my%20slide.svs"),
            "/data/my slide.svs"
        );
        assert_eq!(uri_to_path("file:///data/a.svs"), "/data/a.svs");
        assert_eq!(uri_to_path("file:/C:/x/a%25.svs"), "C:/x/a%.svs");
        assert_eq!(uri_to_path("https://h/x"), "https://h/x");
    }

    #[test]
    fn finds_wrapped_builders_and_series() {
        let b = serde_json::json!({
            "builderType": "rotated",
            "builder": {"builderType": "uri", "uri": "file:/a.czi", "args": ["--series", "2"]}
        });
        assert_eq!(builder_uri(&b), Some(("file:/a.czi".into(), Some(2))));
    }
}
