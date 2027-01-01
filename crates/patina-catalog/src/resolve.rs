//! Resolving an entry: list the source, apply the file rules, attach
//! checksums, and return a [`Lock`].

use std::collections::HashMap;
use std::io::Read;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::lock::{Lock, LockRow};
use crate::{Entry, Pattern, fill, streams};

/// One object in a listing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Object {
    /// The full key, prefix included.
    pub key: String,
    pub size: u64,
    /// Without quotes.
    pub etag: String,
}

/// A source's file list and the checksums its publisher keeps.
#[derive(Debug, Clone, Default)]
pub struct Listing {
    pub objects: Vec<Object>,
    /// Path relative to the prefix to lower-case hex, with the kind
    /// (`md5`, `sha256`) and the list's name.
    pub checksums: Option<(String, String, HashMap<String, String>)>,
    /// When the source was listed, RFC 3339 UTC.
    pub listed_at: String,
}

pub(crate) fn agent() -> ureq::Agent {
    let tls = ureq::tls::TlsConfig::builder()
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .build();
    ureq::Agent::config_builder()
        .tls_config(tls)
        .user_agent(concat!("patina-catalog/", env!("CARGO_PKG_VERSION")))
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_global(Some(Duration::from_secs(120)))
        .build()
        .new_agent()
}

/// The text at `url`. A connection that breaks is tried twice more, since
/// some archives drop one now and then; a refusal is not.
pub(crate) fn get_text(agent: &ureq::Agent, url: &str, limit: u64) -> Result<String, String> {
    let once = || -> Result<String, (bool, String)> {
        let resp = agent.get(url).call().map_err(|e| {
            let broke = !matches!(e, ureq::Error::StatusCode(_));
            (broke, format!("{url}: {e}"))
        })?;
        let mut s = String::new();
        resp.into_body()
            .into_with_config()
            .limit(limit)
            .reader()
            .read_to_string(&mut s)
            .map_err(|e| (true, format!("{url}: {e}")))?;
        Ok(s)
    };
    let mut tries = 0;
    loop {
        match once() {
            Err((true, _)) if tries < 2 => tries += 1,
            r => return r.map_err(|(_, e)| e),
        }
        std::thread::sleep(Duration::from_secs(tries));
    }
}

fn query_escape(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Parse one page of an S3 ListObjectsV2 answer: the objects and the
/// continuation token, if the listing goes on.
pub fn parse_list_xml(xml: &str) -> Result<(Vec<Object>, Option<String>), String> {
    let doc = roxmltree::Document::parse(xml).map_err(|e| format!("S3 listing: {e}"))?;
    let root = doc.root_element();
    if root.has_tag_name("Error") {
        let code = root
            .children()
            .find(|n| n.has_tag_name("Code"))
            .and_then(|n| n.text())
            .unwrap_or("unknown");
        return Err(format!("S3 refused the listing: {code}"));
    }
    let text = |n: roxmltree::Node, tag: &str| -> String {
        n.children()
            .find(|c| c.has_tag_name(tag))
            .and_then(|c| c.text())
            .unwrap_or("")
            .to_owned()
    };
    let mut out = Vec::new();
    for c in root.children().filter(|n| n.has_tag_name("Contents")) {
        let key = text(c, "Key");
        if key.ends_with('/') {
            continue; // folder marker
        }
        out.push(Object {
            size: text(c, "Size").parse().unwrap_or(0),
            etag: text(c, "ETag").trim_matches('"').to_owned(),
            key,
        });
    }
    let truncated = text(root, "IsTruncated") == "true";
    let token = text(root, "NextContinuationToken");
    Ok((out, (truncated && !token.is_empty()).then_some(token)))
}

/// List every object under `prefix` in a public S3 bucket.
pub fn list_s3(bucket: &str, prefix: &str) -> Result<Vec<Object>, String> {
    let agent = agent();
    let mut out = Vec::new();
    let mut token: Option<String> = None;
    for _page in 0..10_000 {
        let mut url = format!(
            "https://{bucket}.s3.amazonaws.com/?list-type=2&prefix={}",
            query_escape(prefix)
        );
        if let Some(t) = &token {
            url.push_str(&format!("&continuation-token={}", query_escape(t)));
        }
        let xml = get_text(&agent, &url, 64 << 20)?;
        let (objs, next) = parse_list_xml(&xml)?;
        out.extend(objs);
        match next {
            Some(t) => token = Some(t),
            None => return Ok(out),
        }
    }
    Err(format!("s3://{bucket}/{prefix}: listing did not end"))
}

/// The files of a Zenodo record, from its API's answer. Zenodo publishes an
/// MD5 for each, which goes where a single-part S3 upload has its ETag.
fn parse_zenodo(json: &str) -> Result<Vec<Object>, String> {
    let v: serde_json::Value =
        serde_json::from_str(json).map_err(|e| format!("Zenodo record: {e}"))?;
    let files = v["files"]
        .as_array()
        .ok_or("Zenodo lists no files for this record; they may be restricted")?;
    files
        .iter()
        .map(|f| {
            let sum = f["checksum"].as_str().unwrap_or("");
            Some(Object {
                key: f["key"].as_str()?.to_owned(),
                size: f["size"].as_u64()?,
                etag: sum.strip_prefix("md5:").unwrap_or(sum).to_owned(),
            })
        })
        .collect::<Option<_>>()
        .ok_or_else(|| "Zenodo record: a file has no name or size".into())
}

/// Look up each of `keys` (relative to `prefix`) in a public S3 bucket, a
/// few at a time: one listing request per key, which also returns its size
/// and ETag. Keys the bucket does not have are reported together.
pub fn list_keys(bucket: &str, prefix: &str, keys: &[String]) -> Result<Vec<Object>, String> {
    const THREADS: usize = 8;
    let agent = agent();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let results: Vec<Result<Option<Object>, String>> = std::thread::scope(|s| {
        let workers: Vec<_> = (0..THREADS.min(keys.len()))
            .map(|_| {
                s.spawn(|| {
                    let mut out = Vec::new();
                    loop {
                        let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some(rel) = keys.get(i) else { break };
                        let full = format!("{prefix}{rel}");
                        let url = format!(
                            "https://{bucket}.s3.amazonaws.com/?list-type=2&max-keys=2&prefix={}",
                            query_escape(&full)
                        );
                        let found = get_text(&agent, &url, 1 << 20)
                            .and_then(|xml| parse_list_xml(&xml))
                            .map(|(objs, _)| objs.into_iter().find(|o| o.key == full));
                        out.push((i, found));
                    }
                    out
                })
            })
            .collect();
        let mut all: Vec<(usize, Result<Option<Object>, String>)> = workers
            .into_iter()
            .flat_map(|w| w.join().unwrap_or_default())
            .collect();
        all.sort_by_key(|(i, _)| *i);
        all.into_iter().map(|(_, r)| r).collect()
    });
    let mut out = Vec::with_capacity(keys.len());
    let mut missing = Vec::new();
    for (key, r) in keys.iter().zip(results) {
        match r? {
            Some(o) => out.push(o),
            None => missing.push(key.as_str()),
        }
    }
    if !missing.is_empty() {
        return Err(format!(
            "s3://{bucket}/{prefix}: {} of {} listed keys are gone: {}",
            missing.len(),
            keys.len(),
            missing.join(", ")
        ));
    }
    Ok(out)
}

/// Parse an `md5sum` / `sha256sum` list: path to lower-case hex.
pub fn parse_checksums(text: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for line in text.lines() {
        let line = line.trim_end();
        let Some((hex, path)) = line.split_once(char::is_whitespace) else {
            continue;
        };
        let path = path
            .trim_start()
            .trim_start_matches('*')
            .trim_start_matches("./");
        if !hex.is_empty() && hex.chars().all(|c| c.is_ascii_hexdigit()) && !path.is_empty() {
            out.insert(path.to_owned(), hex.to_ascii_lowercase());
        }
    }
    out
}

/// Ask the entry's source for its files and build the lock.
pub fn resolve(entry: &Entry) -> Result<Lock, String> {
    let s = &entry.source;
    if [
        "idc",
        "aspera",
        "xenium",
        "visium-hd",
        "synapse",
        "general-commons",
    ]
    .contains(&s.adapter.as_str())
    {
        return crate::table::resolve_table(entry);
    }
    if s.adapter == "zenodo" {
        let listed_at = now_rfc3339();
        let url = format!("https://zenodo.org/api/records/{}", s.record);
        let objects = parse_zenodo(&get_text(&agent(), &url, 64 << 20)?)?;
        return Ok(resolve_listing(
            entry,
            &Listing {
                objects,
                checksums: None,
                listed_at,
            },
        ));
    }
    if s.adapter == "biostudies" {
        return resolve_study(entry);
    }
    if s.adapter == "zip" {
        return resolve_archives(entry);
    }
    if s.adapter == "huggingface" {
        return resolve_hf(entry);
    }
    if s.adapter != "s3" {
        return Err(format!(
            "{}: the {} adapter is not built yet",
            entry.id, s.adapter
        ));
    }
    if !s.anonymous {
        return Err(format!(
            "{}: sources that need sign-in are not supported yet",
            entry.id
        ));
    }
    let listed_at = now_rfc3339();
    let objects = if s.keys.is_empty() {
        list_s3(&s.bucket, &s.prefix)?
    } else {
        list_keys(&s.bucket, &s.prefix, &s.keys)?
    };
    let checksums = match &s.checksums {
        Some(c) => {
            let url = format!(
                "https://{}.s3.amazonaws.com/{}{}",
                s.bucket,
                encode_path(&s.prefix),
                encode_path(&c.file)
            );
            let text = get_text(&agent(), &url, 64 << 20)?;
            Some((c.kind.clone(), c.file.clone(), parse_checksums(&text)))
        }
        None => None,
    };
    Ok(resolve_listing(
        entry,
        &Listing {
            objects,
            checksums,
            listed_at,
        },
    ))
}

/// A BioImage Archive study: the files its list names, over HTTPS from the
/// archive's own server. It publishes sizes and no checksums.
fn resolve_study(entry: &Entry) -> Result<Lock, String> {
    let s = &entry.source;
    let agent = agent();
    let listed_at = now_rfc3339();
    let info = get_text(
        &agent,
        &format!(
            "https://www.ebi.ac.uk/biostudies/api/v1/studies/{}/info",
            s.record
        ),
        16 << 20,
    )?;
    let info: serde_json::Value =
        serde_json::from_str(&info).map_err(|e| format!("{}: {e}", s.record))?;
    let base = info["httpLink"]
        .as_str()
        .filter(|u| u.starts_with("https://ftp.ebi.ac.uk/"))
        .ok_or_else(|| format!("{}: the archive gives no address for its files", s.record))?;
    let list = format!("{base}/Files/{}", encode_path(&s.list));
    let objects = parse_study_list(&get_text(&agent, &list, 64 << 20)?)?;
    let mut lock = resolve_listing(
        entry,
        &Listing {
            objects,
            checksums: None,
            listed_at,
        },
    );
    lock.checksums = "none published; size check only".into();
    for r in &mut lock.rows {
        r.url = format!("{base}/Files/{}", encode_path(&r.key));
    }
    Ok(lock)
}

/// A Hugging Face dataset repository at the entry's commit. Its file list is
/// public even when the files need access; it has a SHA-256 for each large one.
fn resolve_hf(entry: &Entry) -> Result<Lock, String> {
    let s = &entry.source;
    let listed_at = now_rfc3339();
    let files =
        patina_slide::hf::list(&s.repo, &s.revision, &s.prefix).map_err(|e| e.to_string())?;
    Ok(hf_lock(entry, files, listed_at))
}

fn hf_lock(entry: &Entry, files: Vec<patina_slide::hf::Listed>, listed_at: String) -> Lock {
    let s = &entry.source;
    let mut sums = HashMap::new();
    let mut objects = Vec::new();
    for f in files {
        if let (Some(rel), Some(sum)) = (f.path.strip_prefix(&s.prefix), f.sha256) {
            sums.insert(rel.to_owned(), sum);
        }
        objects.push(Object {
            key: f.path,
            size: f.size,
            etag: String::new(),
        });
    }
    let mut lock = resolve_listing(
        entry,
        &Listing {
            objects,
            checksums: Some(("sha256".into(), "Hugging Face".into(), sums)),
            listed_at,
        },
    );
    lock.checksums = "sha256 from Hugging Face for large files; size only for the rest".into();
    lock
}

/// A BioStudies file list: `[{"path": …, "size": …, "attributes": …}]`.
fn parse_study_list(json: &str) -> Result<Vec<Object>, String> {
    #[derive(serde::Deserialize)]
    struct File {
        path: String,
        size: u64,
    }
    let files: Vec<File> = serde_json::from_str(json).map_err(|e| format!("file list: {e}"))?;
    // Some lists name a file twice.
    let mut seen = std::collections::HashSet::new();
    Ok(files
        .into_iter()
        .filter(|f| seen.insert(f.path.clone()))
        .map(|f| Object {
            key: f.path,
            size: f.size,
            etag: String::new(),
        })
        .collect())
}

/// Files inside zip archives, each with the checksum its archive keeps.
fn resolve_archives(entry: &Entry) -> Result<Lock, String> {
    let listed_at = now_rfc3339();
    let mut from: HashMap<String, (String, u32)> = HashMap::new();
    let mut objects = Vec::new();
    for zip in &entry.source.archives {
        for m in crate::zipped::members(zip).map_err(|e| e.to_string())? {
            if m.name.ends_with('/') {
                continue;
            }
            let had = from.insert(m.name.clone(), (format!("{zip}#{}", m.name), m.crc32));
            if had.is_some() {
                return Err(format!("{}: {} is in two archives", entry.id, m.name));
            }
            objects.push(Object {
                key: m.name,
                size: m.size,
                etag: String::new(),
            });
        }
    }
    let mut lock = resolve_listing(
        entry,
        &Listing {
            objects,
            checksums: None,
            listed_at,
        },
    );
    lock.checksums = "crc32 from the archives, for every file".into();
    for r in &mut lock.rows {
        if let Some((url, crc)) = from.remove(&r.key) {
            r.url = url;
            r.checksum = format!("crc32:{crc:08x}");
        }
    }
    Ok(lock)
}

fn encode_path(p: &str) -> String {
    let mut out = String::new();
    for b in p.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~/".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Build the lock from a listing (no network).
pub fn resolve_listing(entry: &Entry, listing: &Listing) -> Lock {
    let rules: Vec<(Pattern, &crate::FileRule)> = entry
        .files
        .iter()
        .filter_map(|r| Pattern::compile(&r.pattern).ok().map(|p| (p, r)))
        .collect();
    let prefix = &entry.source.prefix;
    let mut rows = Vec::new();
    let mut from_list = 0usize;
    for o in &listing.objects {
        let Some(rel) = o.key.strip_prefix(prefix.as_str()) else {
            continue;
        };
        let Some((vars, rule)) = rules
            .iter()
            .find_map(|(p, r)| p.captures(rel).map(|v| (v, *r)))
        else {
            continue;
        };
        let checksum = match listing
            .checksums
            .as_ref()
            .and_then(|(kind, _, m)| m.get(rel).map(|h| format!("{kind}:{h}")))
        {
            Some(c) => {
                from_list += 1;
                c
            }
            // A single-part S3 upload's ETag is the MD5 of the object.
            None if o.etag.len() == 32 && o.etag.chars().all(|c| c.is_ascii_hexdigit()) => {
                format!("md5:{}", o.etag.to_ascii_lowercase())
            }
            None if !o.etag.is_empty() => format!("etag:{}", o.etag),
            None => String::new(),
        };
        let action = if !rule.action.is_empty() {
            rule.action.clone()
        } else if rule.role == "slide" && streams(rel) {
            "stream".into()
        } else {
            "download".into()
        };
        rows.push(LockRow {
            key: rel.to_owned(),
            url: match entry.source.adapter.as_str() {
                "gcs" => format!("gs://{}/{}", entry.source.bucket, o.key),
                "huggingface" => patina_slide::hf::HfFile {
                    repo: entry.source.repo.clone(),
                    revision: entry.source.revision.clone(),
                    path: o.key.clone(),
                }
                .url(),
                "zenodo" => format!(
                    "https://zenodo.org/records/{}/files/{}",
                    entry.source.record,
                    encode_path(&o.key)
                ),
                _ => format!("s3://{}/{}", entry.source.bucket, o.key),
            },
            size: o.size,
            kept: 0,
            checksum,
            case: fill(&rule.case, &vars),
            slide: fill(&rule.slide, &vars),
            role: rule.role.clone(),
            dataset: fill(&rule.dataset, &vars),
            stain: fill(&rule.stain, &vars),
            licence: entry.licence.clone(),
            action,
        });
    }
    rows.sort_by(|a, b| a.key.cmp(&b.key));
    let checksums = match &listing.checksums {
        Some((kind, file, _)) => format!(
            "{kind} from {file} for {from_list} of {} files; S3 ETags otherwise (etag: = multipart, size check only)",
            rows.len()
        ),
        None if entry.source.adapter == "zenodo" => "md5 from Zenodo for every file".into(),
        None => "S3 ETags (md5: = single-part upload; etag: = multipart, size check only)".into(),
    };
    Lock {
        catalog: entry.id.clone(),
        version: entry.version.clone(),
        source: entry.source_url(),
        resolved: listing.listed_at.clone(),
        checksums,
        rows,
    }
}

/// Now, UTC, as `YYYY-MM-DDTHH:MM:SSZ`.
pub fn now_rfc3339() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    rfc3339(secs)
}

fn rfc3339(secs: u64) -> String {
    patina_core::time::rfc3339(i64::try_from(secs).unwrap_or(i64::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<ListBucketResult xmlns="http://s3.amazonaws.com/doc/2006-03-01/"><Name>camelyon-dataset</Name><Prefix>CAMELYON16/</Prefix><NextContinuationToken>tok+/=</NextContinuationToken><KeyCount>6</KeyCount><MaxKeys>6</MaxKeys><IsTruncated>true</IsTruncated>
<Contents><Key>CAMELYON16/</Key><ETag>&quot;d41d8cd98f00b204e9800998ecf8427e&quot;</ETag><Size>0</Size></Contents>
<Contents><Key>CAMELYON16/README.md</Key><ETag>&quot;294379eb7070edaa110ad4b58f5ab242&quot;</ETag><Size>3642</Size></Contents>
<Contents><Key>CAMELYON16/annotations/tumor_001.xml</Key><ETag>&quot;0123456789abcdef0123456789abcdef&quot;</ETag><Size>2000</Size></Contents>
<Contents><Key>CAMELYON16/images/normal_001.tif</Key><ETag>&quot;b62995593242b1e8a559c76e0df630b0-150&quot;</ETag><Size>1255854916</Size></Contents>
<Contents><Key>CAMELYON16/images/tumor_001.tif</Key><ETag>&quot;aaaa5593242b1e8a559c76e0df630b0-10&quot;</ETag><Size>1000</Size></Contents>
<Contents><Key>CAMELYON16/masks/tumor_001_mask.tif</Key><ETag>&quot;ffff5593242b1e8a559c76e0df630b0-2&quot;</ETag><Size>500</Size></Contents>
</ListBucketResult>"#;

    #[test]
    fn parses_an_s3_page() {
        let (objs, next) = parse_list_xml(PAGE).unwrap();
        assert_eq!(objs.len(), 5, "folder marker skipped");
        assert_eq!(next.as_deref(), Some("tok+/="));
        assert_eq!(objs[2].etag, "b62995593242b1e8a559c76e0df630b0-150");
        assert!(parse_list_xml("<Error><Code>AccessDenied</Code></Error>").is_err());
    }

    #[test]
    fn resolves_camelyon16_from_a_listing() {
        let entry = crate::find(&crate::builtin(), "camelyon16")
            .unwrap()
            .clone();
        let (objects, _) = parse_list_xml(PAGE).unwrap();
        let sums = parse_checksums(
            "3714c9bb0d83aa0702aa48526dc340c1 *images/normal_001.tif\nnot a line\n",
        );
        let lock = resolve_listing(
            &entry,
            &Listing {
                objects,
                checksums: Some(("md5".into(), "checksums.md5".into(), sums)),
                listed_at: "2026-12-13T00:00:00Z".into(),
            },
        );
        let keys: Vec<&str> = lock.rows.iter().map(|r| r.key.as_str()).collect();
        assert_eq!(
            keys,
            [
                "annotations/tumor_001.xml",
                "images/normal_001.tif",
                "images/tumor_001.tif",
                "masks/tumor_001_mask.tif"
            ]
        );
        let n = lock.row("normal_001").unwrap();
        assert_eq!(
            n.url,
            "s3://camelyon-dataset/CAMELYON16/images/normal_001.tif"
        );
        assert_eq!(n.checksum, "md5:3714c9bb0d83aa0702aa48526dc340c1");
        assert_eq!((n.role.as_str(), n.action.as_str()), ("slide", "stream"));
        assert_eq!(
            (n.case.as_str(), n.dataset.as_str()),
            ("normal_001", "normal")
        );
        assert_eq!(n.licence, "CC0-1.0");
        let t = lock.row("images/tumor_001.tif").unwrap();
        assert_eq!(t.checksum, "etag:aaaa5593242b1e8a559c76e0df630b0-10");
        let a = lock.row("annotations/tumor_001.xml").unwrap();
        assert_eq!(
            (a.role.as_str(), a.action.as_str()),
            ("annotation", "download")
        );
        assert_eq!(a.checksum, "md5:0123456789abcdef0123456789abcdef");
        assert_eq!(a.slide, "tumor_001");
        // Re-resolving the same listing reports no drift.
        assert!(lock.diff(&lock.clone()).is_empty());
        let back = Lock::parse(&lock.to_tsv()).unwrap();
        assert_eq!(back, lock);
    }

    #[test]
    fn resolves_orion_pairs() {
        let entry = crate::find(&crate::builtin(), "orion-crc").unwrap().clone();
        let o = |k: &str| Object {
            key: format!("data/{k}"),
            size: 10,
            etag: "x-2".into(),
        };
        let lock = resolve_listing(
            &entry,
            &Listing {
                objects: vec![
                    o("CRC01/18459_LSP10353_US_SCAN_OR_001__093059-registered.ome.tif"),
                    o("CRC01/P37_S29-CRC01-mask.ome.tif"),
                    o("CRC01/P37_S29-CRC01.csv"),
                    o("CRC01/P37_S29_A24_C59kX_E15_20220106_014304_946511-zlib.ome.tiff"),
                    o("CRC01/markers.csv"),
                    o("CRC33_01/markers.csv"),
                ],
                checksums: None,
                listed_at: "2026-12-13T00:00:00Z".into(),
            },
        );
        let he = lock.row("CRC01-he").unwrap();
        assert_eq!(
            (he.case.as_str(), he.stain.as_str(), he.action.as_str()),
            ("CRC01", "H&E", "stream")
        );
        let ifr = lock.row("CRC01-orion").unwrap();
        assert_eq!(ifr.action, "stream");
        let mask = lock.row("CRC01/P37_S29-CRC01-mask.ome.tif").unwrap();
        assert_eq!(
            (mask.role.as_str(), mask.action.as_str()),
            ("mask", "download")
        );
        let m = lock.row("CRC01/markers.csv").unwrap();
        assert_eq!(m.role, "sidecar");
        assert_eq!(lock.row("CRC33_01/markers.csv").unwrap().case, "CRC33_01");
        assert_eq!(lock.rows.len(), 6);
    }

    #[test]
    fn dates() {
        assert_eq!(rfc3339(0), "1970-01-01T00:00:00Z");
        assert_eq!(rfc3339(1_796_000_000), "2026-11-30T00:53:20Z");
    }

    #[test]
    fn a_hugging_face_dataset_lists_its_slides() {
        let entry = Entry::parse(include_str!("../../../catalog/hest-1k.toml")).unwrap();
        assert!(entry.needs_account() && entry.server_refusal(false).is_some());
        let file = |path: &str, sum: Option<&str>| patina_slide::hf::Listed {
            path: path.into(),
            size: 10,
            sha256: sum.map(Into::into),
        };
        let files = vec![
            file("wsis/TENX95.tif", Some("ab12")),
            file("wsis/notes.txt", None),
        ];
        let lock = hf_lock(&entry, files, String::new());
        assert_eq!(lock.rows.len(), 1);
        let r = &lock.rows[0];
        assert_eq!(
            r.url,
            format!(
                "hf://datasets/MahmoodLab/hest@{}/wsis/TENX95.tif",
                entry.source.revision
            )
        );
        assert_eq!(
            (r.checksum.as_str(), r.action.as_str(), r.slide.as_str()),
            ("sha256:ab12", "stream", "TENX95")
        );
        // Terms and access go together.
        let text = include_str!("../../../catalog/hest-1k.toml");
        assert!(Entry::parse(&text.replace("anonymous = false", "")).is_err());
        assert!(Entry::parse(&text.replace(&entry.source.revision, "main")).is_err());
    }

    #[test]
    fn a_zenodo_record_lists_its_files() {
        let entry = Entry::parse(include_str!("../../../catalog/multi-scanner-scc.toml")).unwrap();
        let objects = parse_zenodo(
            r#"{"id": 7418555, "files": [
              {"key": "scc_34_nz20.tif", "size": 21870912, "checksum": "md5:1c3ff6d61d4a4f515308ab7f67ec95ed"},
              {"key": "scc_34_cs2.tif", "size": 20591630, "checksum": "md5:00000000000000000000000000000000"},
              {"key": "scc.sqlite", "size": 9, "checksum": "md5:00000000000000000000000000000000"}]}"#,
        )
        .unwrap();
        let lock = resolve_listing(
            &entry,
            &Listing {
                objects,
                ..Default::default()
            },
        );
        assert_eq!(lock.rows.len(), 2, "the label database is left out");
        let r = &lock.rows[1];
        assert_eq!(
            r.url,
            "https://zenodo.org/records/7418555/files/scc_34_nz20.tif"
        );
        assert_eq!(r.checksum, "md5:1c3ff6d61d4a4f515308ab7f67ec95ed");
        assert_eq!(
            (r.case.as_str(), r.slide.as_str()),
            ("scc_34", "scc_34_nz20")
        );
        assert_eq!(lock.rows[0].case, r.case, "one sample, two scanners");
        assert_eq!(r.action, "stream");
        assert!(parse_zenodo(r#"{"id": 1}"#).is_err());
    }

    /// S-BIAD1352's own list names each of its 39 files twice.
    #[test]
    fn a_study_list_that_repeats_a_file_gives_it_once() {
        let objects = parse_study_list(
            r#"[{"path": "b.ome.tif", "size": 7}, {"path": "a.ome.tif", "size": 5},
                {"path": "b.ome.tif", "size": 7}]"#,
        )
        .unwrap();
        let keys: Vec<_> = objects.iter().map(|o| o.key.as_str()).collect();
        assert_eq!(keys, ["b.ome.tif", "a.ome.tif"]);
    }
}
