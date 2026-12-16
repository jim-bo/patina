//! A dataset as [Croissant](https://mlcommons.org/croissant/) 1.0 JSON-LD,
//! the MLCommons format for describing machine-learning datasets, so tools
//! that read Croissant (Hugging Face, Kaggle, OpenML, `mlcroissant`) can
//! find a catalog dataset and its files.
//!
//! Without a lock the files are described by the entry's rules
//! (`cr:FileSet` per rule, `includes` a glob of the pattern); with a lock
//! each slide is a `cr:FileObject` (URL, size and MD5 or SHA-256), or a
//! `cr:FileSet` when the source gives no checksum (IDC series folders), and the `slides` record set carries case, slide, label and stain
//! inline. Patina never hosts the files: every URL is the publisher's.

use serde_json::{Value, json};

use crate::{Entry, Lock};

/// The Croissant 1.0 JSON-LD context.
fn context() -> Value {
    json!({
        "@language": "en",
        "@vocab": "https://schema.org/",
        "citeAs": "cr:citeAs",
        "column": "cr:column",
        "conformsTo": "dct:conformsTo",
        "cr": "http://mlcommons.org/croissant/",
        "rai": "http://mlcommons.org/croissant/RAI/",
        "data": { "@id": "cr:data", "@type": "@json" },
        "equivalentProperty": "cr:equivalentProperty",
        "dataType": { "@id": "cr:dataType", "@type": "@vocab" },
        "dct": "http://purl.org/dc/terms/",
        "examples": { "@id": "cr:examples", "@type": "@json" },
        "extract": "cr:extract",
        "field": "cr:field",
        "fileProperty": "cr:fileProperty",
        "fileObject": "cr:fileObject",
        "fileSet": "cr:fileSet",
        "format": "cr:format",
        "includes": "cr:includes",
        "isLiveDataset": "cr:isLiveDataset",
        "jsonPath": "cr:jsonPath",
        "key": "cr:key",
        "md5": "cr:md5",
        "parentField": "cr:parentField",
        "path": "cr:path",
        "recordSet": "cr:recordSet",
        "references": "cr:references",
        "regex": "cr:regex",
        "repeated": "cr:repeated",
        "replace": "cr:replace",
        "samplingRate": "cr:samplingRate",
        "sc": "https://schema.org/",
        "separator": "cr:separator",
        "source": "cr:source",
        "subField": "cr:subField",
        "transform": "cr:transform"
    })
}

/// A file's media type from its name.
fn media_type(name: &str) -> &'static str {
    let n = name.to_ascii_lowercase();
    if n.ends_with('/') || n.ends_with(".dcm") {
        "application/dicom"
    } else if n.ends_with(".svs") || n.ends_with(".tif") || n.ends_with(".tiff") {
        "image/tiff"
    } else if n.ends_with(".ndpi") {
        "image/x-ndpi"
    } else if n.ends_with(".xml") {
        "application/xml"
    } else if n.ends_with(".json") || n.ends_with(".geojson") {
        "application/geo+json"
    } else if n.ends_with(".csv") {
        "text/csv"
    } else {
        "application/octet-stream"
    }
}

/// An SPDX id as its licence URL.
fn licence_url(spdx: &str) -> String {
    if spdx.is_empty() || spdx.contains(' ') || spdx.contains("://") {
        spdx.to_owned()
    } else {
        format!("https://spdx.org/licenses/{spdx}.html")
    }
}

/// A rule's pattern as a glob: `{name}` and `{name:regex}` become `*`.
fn glob(pattern: &str) -> String {
    let mut out = String::new();
    let mut depth = 0;
    for c in pattern.chars() {
        match c {
            '{' => {
                if depth == 0 {
                    out.push('*');
                }
                depth += 1;
            }
            '}' if depth > 0 => depth -= 1,
            _ if depth > 0 => {}
            _ => out.push(c),
        }
    }
    out
}

/// The dataset as Croissant JSON-LD, with its files from `lock` when given.
pub fn croissant(entry: &Entry, lock: Option<&Lock>) -> Value {
    let mut keywords: Vec<&str> = Vec::new();
    for list in [&entry.organs, &entry.stains, &entry.modalities] {
        keywords.extend(list.iter().map(String::as_str));
    }
    keywords.push("whole-slide imaging");
    keywords.push("digital pathology");
    let mut doc = json!({
        "@context": context(),
        "@type": "sc:Dataset",
        "conformsTo": "http://mlcommons.org/croissant/1.0",
        "name": entry.id,
        "alternateName": entry.title,
        "description": entry.description,
        "license": licence_url(&entry.licence),
        "url": entry.homepage,
        "citeAs": entry.citation,
        "version": entry.version,
        "keywords": keywords,
        "isLiveDataset": false,
    });
    if !entry.terms.is_empty() && entry.terms != "none" {
        doc["usageInfo"] = json!(entry.terms);
    }
    let Some(lock) = lock else {
        let base = entry.source_url();
        doc["distribution"] = entry
            .files
            .iter()
            .enumerate()
            .map(|(i, r)| {
                json!({
                    "@type": "cr:FileSet",
                    "@id": format!("{}-{i}", r.role),
                    "name": format!("{} files", r.role),
                    "description": format!("Under {base}"),
                    "encodingFormat": media_type(&r.pattern),
                    "includes": glob(&r.pattern),
                })
            })
            .collect();
        return doc;
    };
    doc["dateModified"] = json!(lock.resolved);
    let slides: Vec<&crate::LockRow> = lock.rows.iter().filter(|r| r.role == "slide").collect();
    doc["distribution"] = slides
        .iter()
        .map(|r| {
            let url = crate::fetch::https(&r.url).unwrap_or_else(|_| r.url.clone());
            let (md5, sha) = (
                r.checksum.strip_prefix("md5:"),
                r.checksum.strip_prefix("sha256:"),
            );
            // Croissant wants a checksum on a file object; a file without
            // one (or a DICOM series folder) is described as a file set.
            if md5.is_none() && sha.is_none() {
                return json!({
                    "@type": "cr:FileSet",
                    "@id": r.key,
                    "name": r.slide,
                    "encodingFormat": media_type(&r.key),
                    "includes": if url.ends_with('/') { format!("{url}*.dcm") } else { url },
                });
            }
            let mut f = json!({
                "@type": "cr:FileObject",
                "@id": r.key,
                "name": r.slide,
                "contentUrl": url,
                "encodingFormat": media_type(&r.key),
            });
            if r.size > 0 {
                f["contentSize"] = json!(format!("{} B", r.size));
            }
            if let Some(m) = md5 {
                f["md5"] = json!(m);
            } else if let Some(h) = sha {
                f["sha256"] = json!(h);
            }
            f
        })
        .collect();
    let fields = ["case", "slide", "label", "stain", "file"];
    doc["recordSet"] = json!([{
        "@type": "cr:RecordSet",
        "@id": "slides",
        "name": "slides",
        "description": "One record per slide: its case, name, the publisher's label, stain and file.",
        "key": { "@id": "slides/slide" },
        "field": fields.iter().map(|f| json!({
            "@type": "cr:Field",
            "@id": format!("slides/{f}"),
            "name": f,
            "dataType": if *f == "file" { "sc:URL" } else { "sc:Text" },
        })).collect::<Vec<_>>(),
        "data": slides.iter().map(|r| json!({
            "slides/case": r.case,
            "slides/slide": r.slide,
            "slides/label": r.dataset,
            "slides/stain": r.stain,
            "slides/file": crate::fetch::https(&r.url).unwrap_or_else(|_| r.url.clone()),
        })).collect::<Vec<_>>(),
    }]);
    doc
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::LockRow;

    #[test]
    fn camelyon16_as_croissant() {
        let entries = crate::builtin();
        let e = crate::find(&entries, "camelyon16").unwrap();
        let bare = croissant(e, None);
        assert_eq!(bare["conformsTo"], "http://mlcommons.org/croissant/1.0");
        assert_eq!(bare["license"], "https://spdx.org/licenses/CC0-1.0.html");
        assert_eq!(bare["distribution"][0]["@type"], "cr:FileSet");
        assert_eq!(bare["distribution"][0]["includes"], "images/*_*.tif");

        let lock = Lock {
            catalog: "camelyon16".into(),
            version: "2016.1".into(),
            resolved: "2026-12-16T00:00:00Z".into(),
            rows: vec![LockRow {
                key: "images/tumor_001.tif".into(),
                url: "s3://camelyon-dataset/CAMELYON16/images/tumor_001.tif".into(),
                size: 42,
                checksum: "md5:abc".into(),
                case: "tumor_001".into(),
                slide: "tumor_001".into(),
                role: "slide".into(),
                dataset: "tumor".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let c = croissant(e, Some(&lock));
        let f = &c["distribution"][0];
        assert_eq!(f["@type"], "cr:FileObject");
        assert_eq!(
            f["contentUrl"],
            "https://camelyon-dataset.s3.amazonaws.com/CAMELYON16/images/tumor_001.tif"
        );
        assert_eq!(f["contentSize"], "42 B");
        assert_eq!(f["md5"], "abc");
        assert_eq!(f["encodingFormat"], "image/tiff");
        assert_eq!(c["recordSet"][0]["data"][0]["slides/label"], "tumor");
        assert_eq!(c["recordSet"][0]["field"].as_array().unwrap().len(), 5);
    }

    #[test]
    fn globs_drop_named_parts() {
        assert_eq!(
            glob("images/{label:normal|tumor}_{n:\\d+}.tif"),
            "images/*_*.tif"
        );
        assert_eq!(glob("{uuid}/{name}.svs"), "*/*.svs");
    }
}
