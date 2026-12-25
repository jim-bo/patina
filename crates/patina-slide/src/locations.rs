//! Storage locations: named places slides live, such as a shared folder or
//! a bucket on an S3-compatible store.
//!
//! A location is set up once by whoever runs Patina (in `server.toml` for
//! a server, in `storage.toml` in the config folder for the desktop app),
//! and slides inside it are named `loc://<location>/<path>`. The name
//! stays the same when the share is mounted somewhere else or the store
//! moves to a new address; only the location's settings change.
//!
//! Two kinds for now:
//!
//! - `posix`: a folder the computer can read, such as an NFS or SMB share,
//!   GPFS or Lustre. Slides are opened as files.
//! - `s3`: a bucket on any store that speaks the S3 API: AWS, or one on
//!   site through a custom `endpoint` (Versity S3 Gateway, Ceph RGW,
//!   StorageGRID, ECS, Garage, SeaweedFS). Reads are signed with SigV4 when
//!   the location has credentials, and anonymous when it has none.
//!
//! Credentials never sit in the settings file: it names environment
//! variables or a file that hold them.
//!
//! ```toml
//! [[storage]]
//! name = "archive"
//! kind = "posix"
//! root = "/mnt/pathology/archive"
//!
//! [[storage]]
//! name = "lab-s3"
//! kind = "s3"
//! endpoint = "http://s3.lab.example.org:7070"
//! bucket = "slides"
//! credentials_file = "/etc/patina/lab-s3.key"
//! ```

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, OnceLock, RwLock};

use patina_core::{PatinaError, Result};
use serde::Deserialize;

use crate::sigv4::{Credentials, Signer};

/// The URL scheme of a slide in a storage location.
pub const SCHEME: &str = "loc://";

fn err(msg: impl Into<String>) -> PatinaError {
    PatinaError::Backend(format!("storage: {}", msg.into()))
}

/// One `[[storage]]` entry as written in a settings file. Which fields
/// apply depends on `kind`; [`Location::from_config`] checks them.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocationConfig {
    /// Short name used in `loc://<name>/...`: letters, digits, `-` and `_`.
    pub name: String,
    /// `posix` or `s3`.
    pub kind: String,
    /// What the location holds, shown to people picking slides.
    #[serde(default)]
    pub description: Option<String>,
    /// The site the storage belongs to (for placing jobs near it later).
    #[serde(default)]
    pub site: Option<String>,
    /// The data it holds: `identified`, `limited`, `deidentified` or
    /// `public`. It decides which compute may touch it; left out, it counts
    /// as `identified`.
    #[serde(default)]
    pub data_class: Option<String>,
    /// The data also needs a place that says it takes sensitive data.
    #[serde(default)]
    pub sensitive: bool,
    /// Where analysis jobs on this location's slides run: `server` (the
    /// default, on the Patina server's own threads), `worker` (only a
    /// `patina-server worker` that can reach the same storage claims them)
    /// or `auto` (a worker when one has asked for jobs lately, else the
    /// server).
    #[serde(default)]
    pub jobs: Option<String>,

    /// `s3`: folders of this computer with the same files at the same
    /// paths, the nearest first (see [`crate::near`]).
    #[serde(default)]
    pub copies: Vec<PathBuf>,
    /// `s3`: a folder of this computer where slides may be copied to before
    /// long work on them, how many GB of them, and which data.
    #[serde(default)]
    pub keep_in: Option<PathBuf>,
    #[serde(default)]
    pub keep_gb: Option<u64>,
    #[serde(default)]
    pub keep_allows: Option<Vec<String>>,

    /// A folder of this computer for large results made from its slides, such
    /// as embeddings. They stay there; the server keeps where they are.
    #[serde(default)]
    pub results_in: Option<PathBuf>,

    /// `posix`: the folder, an absolute path.
    #[serde(default)]
    pub root: Option<PathBuf>,

    /// `s3`: `https://host[:port]` or `http://host:port` of the store;
    /// leave out for AWS.
    #[serde(default)]
    pub endpoint: Option<String>,
    /// `s3`: the region requests are signed for (default `us-east-1`,
    /// which on-site stores accept).
    #[serde(default)]
    pub region: Option<String>,
    #[serde(default)]
    pub bucket: Option<String>,
    /// `s3`: a folder inside the bucket that the location starts at.
    #[serde(default)]
    pub prefix: Option<String>,
    /// `s3`: address buckets as `endpoint/bucket/key` (the default with an
    /// endpoint, which on-site stores need) rather than
    /// `bucket.endpoint/key`.
    #[serde(default)]
    pub path_style: Option<bool>,
    /// `s3`: environment variables holding the key pair.
    #[serde(default)]
    pub access_key_id_env: Option<String>,
    #[serde(default)]
    pub secret_access_key_env: Option<String>,
    #[serde(default)]
    pub session_token_env: Option<String>,
    /// `s3`: a file holding `access_key_id = "..."` and
    /// `secret_access_key = "..."` (TOML), readable only by Patina.
    #[serde(default)]
    pub credentials_file: Option<PathBuf>,
}

fn default_region() -> String {
    "us-east-1".into()
}

/// Only `[[storage]]` is read; other tables (the rest of `server.toml`)
/// are left to their own readers.
#[derive(Debug, Default, Deserialize)]
struct StorageFile {
    #[serde(default)]
    storage: Vec<LocationConfig>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct KeyFile {
    access_key_id: String,
    secret_access_key: String,
    #[serde(default)]
    session_token: Option<String>,
}

/// A location ready to use.
#[derive(Debug, Clone)]
pub struct Location {
    pub name: String,
    pub description: Option<String>,
    pub site: Option<String>,
    pub data_class: Option<String>,
    pub sensitive: bool,
    /// Where analysis jobs on this location's slides run.
    pub jobs: JobsAt,
    /// Folders of this computer with the same files.
    pub copies: Vec<PathBuf>,
    /// Where its slides may be kept on this computer.
    pub keep: Option<crate::near::Keep>,
    /// Where large results made from its slides go.
    pub results: Option<PathBuf>,
    pub kind: Kind,
}

/// The data classes, and what else a place can say it takes.
const CLASSES: [&str; 4] = ["identified", "limited", "deidentified", "public"];
const SENSITIVE: &str = "sensitive";

fn keep_of(c: &LocationConfig) -> Result<Option<crate::near::Keep>> {
    let bad = |what: String| Err(err(format!("{}: {what}", c.name)));
    let far = c.kind == "s3";
    if !far && (!c.copies.is_empty() || c.keep_in.is_some()) {
        return bad("copies and keep_in are for kind s3".into());
    }
    let mut folders = c.copies.iter().chain(&c.keep_in).chain(&c.results_in);
    if let Some(p) = folders.find(|p| !p.is_absolute()) {
        return bad(format!("{} is not an absolute path", p.display()));
    }
    let allows = c
        .keep_allows
        .clone()
        .unwrap_or_else(|| vec!["public".into()]);
    let known = |a: &&String| CLASSES.contains(&a.as_str()) || a.as_str() == SENSITIVE;
    if let Some(a) = allows.iter().find(|a| !known(a)) {
        return bad(format!(
            "keep_allows {a:?} is not identified, limited, deidentified, public or sensitive"
        ));
    }
    let Some(folder) = c.keep_in.clone() else {
        if c.keep_gb.is_some() || c.keep_allows.is_some() {
            return bad("keep_gb and keep_allows need keep_in".into());
        }
        return Ok(None);
    };
    Ok(Some(crate::near::Keep {
        folder,
        max_bytes: c.keep_gb.unwrap_or(100) << 30,
        allows,
    }))
}

/// Where analysis jobs on a location's slides run (`jobs` in its table).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum JobsAt {
    /// On the Patina server (the default).
    #[default]
    Server,
    /// Only on a worker that reaches the storage; jobs wait for one.
    Worker,
    /// On a worker when one that reaches the storage asked for jobs
    /// lately, otherwise on the server.
    Auto,
}

#[derive(Debug, Clone)]
pub enum Kind {
    Posix {
        root: PathBuf,
    },
    S3 {
        /// Base URL that keys are appended to, ending in `/`.
        base: String,
        /// Base URL of the bucket for listing, ending in `/`.
        bucket_url: String,
        /// Folder inside the bucket, empty or ending in `/`.
        prefix: String,
        signer: Option<Arc<Signer>>,
    },
}

impl Location {
    /// Check a settings entry and read its credentials.
    pub fn from_config(c: LocationConfig) -> Result<Self> {
        let keep = keep_of(&c)?;
        if c.name.is_empty()
            || !c
                .name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return Err(err(format!(
                "location name {:?}: use letters, digits, - and _ only",
                c.name
            )));
        }
        if let Some(d) = &c.data_class
            && !CLASSES.contains(&d.as_str())
        {
            return Err(err(format!(
                "{}: data_class {d:?} is not identified, limited, deidentified or public",
                c.name
            )));
        }
        let jobs = match c.jobs.as_deref() {
            None | Some("server") => JobsAt::Server,
            Some("worker") => JobsAt::Worker,
            Some("auto") => JobsAt::Auto,
            Some(other) => {
                return Err(err(format!(
                    "{}: jobs {other:?} is not server, worker or auto",
                    c.name
                )));
            }
        };
        let s3_only = c.endpoint.is_some()
            || c.region.is_some()
            || c.bucket.is_some()
            || c.prefix.is_some()
            || c.path_style.is_some()
            || c.access_key_id_env.is_some()
            || c.secret_access_key_env.is_some()
            || c.session_token_env.is_some()
            || c.credentials_file.is_some();
        let kind = match c.kind.as_str() {
            "posix" => {
                if s3_only {
                    return Err(err(format!(
                        "{}: a posix location takes root, not bucket or endpoint settings",
                        c.name
                    )));
                }
                let root = c
                    .root
                    .clone()
                    .ok_or_else(|| err(format!("{}: a posix location needs root", c.name)))?;
                if !root.is_absolute() {
                    return Err(err(format!(
                        "{}: root {} must be an absolute path",
                        c.name,
                        root.display()
                    )));
                }
                Kind::Posix { root }
            }
            "s3" => {
                if c.root.is_some() {
                    return Err(err(format!(
                        "{}: an s3 location takes bucket, not root",
                        c.name
                    )));
                }
                let bucket = c.bucket.clone().unwrap_or_default();
                if bucket.is_empty() || bucket.contains('/') {
                    return Err(err(format!("{}: bucket {bucket:?} is not valid", c.name)));
                }
                let (base_host, custom) = match &c.endpoint {
                    Some(e) => {
                        let e = e.trim_end_matches('/');
                        if !(e.starts_with("https://") || e.starts_with("http://")) {
                            return Err(err(format!(
                                "{}: endpoint {e} must start with https:// or http://",
                                c.name
                            )));
                        }
                        (e.to_owned(), true)
                    }
                    None => ("https://s3.amazonaws.com".to_owned(), false),
                };
                let bucket_url = if c.path_style.unwrap_or(custom) {
                    format!("{base_host}/{bucket}/")
                } else {
                    let (scheme, host) = base_host.split_once("://").unwrap_or(("https", ""));
                    format!("{scheme}://{bucket}.{host}/")
                };
                let prefix = match c.prefix.as_deref().map(|p| p.trim_matches('/')) {
                    None | Some("") => String::new(),
                    Some(p) => format!("{p}/"),
                };
                let base = format!("{bucket_url}{}", crate::stream::encode_key(&prefix));
                let creds = credentials(
                    &c.name,
                    c.access_key_id_env.clone(),
                    c.secret_access_key_env.clone(),
                    c.session_token_env.clone(),
                    c.credentials_file.clone(),
                )?;
                let region = c.region.clone().unwrap_or_else(default_region);
                Kind::S3 {
                    base,
                    bucket_url,
                    prefix,
                    signer: creds.map(|credentials| {
                        Arc::new(Signer {
                            region,
                            credentials,
                        })
                    }),
                }
            }
            other => {
                return Err(err(format!(
                    "{}: kind {other:?} is not posix or s3",
                    c.name
                )));
            }
        };
        Ok(Self {
            name: c.name,
            description: c.description,
            site: c.site,
            data_class: c.data_class,
            sensitive: c.sensitive,
            jobs,
            copies: c.copies,
            keep,
            results: c.results_in,
            kind,
        })
    }

    /// `posix` or `s3`.
    pub fn kind_name(&self) -> &'static str {
        match self.kind {
            Kind::Posix { .. } => "posix",
            Kind::S3 { .. } => "s3",
        }
    }
}

fn credentials(
    name: &str,
    id_env: Option<String>,
    secret_env: Option<String>,
    token_env: Option<String>,
    file: Option<PathBuf>,
) -> Result<Option<Credentials>> {
    if let Some(f) = file {
        let text = std::fs::read_to_string(&f)
            .map_err(|e| err(format!("{name}: {}: {e}", f.display())))?;
        let k: KeyFile =
            toml::from_str(&text).map_err(|e| err(format!("{name}: {}: {e}", f.display())))?;
        return Ok(Some(Credentials {
            access_key_id: k.access_key_id,
            secret_access_key: k.secret_access_key,
            session_token: k.session_token,
        }));
    }
    match (id_env, secret_env) {
        (None, None) => Ok(None),
        (Some(i), Some(s)) => {
            let get = |v: &str| {
                std::env::var(v)
                    .map_err(|_| err(format!("{name}: environment variable {v} is not set")))
            };
            Ok(Some(Credentials {
                access_key_id: get(&i)?,
                secret_access_key: get(&s)?,
                session_token: token_env.map(|t| get(&t)).transpose()?,
            }))
        }
        _ => Err(err(format!(
            "{name}: give both access_key_id_env and secret_access_key_env, or credentials_file"
        ))),
    }
}

/// Read the `[[storage]]` entries of a settings file. Other tables in the
/// file are ignored, so `server.toml` can be read as it is.
pub fn load_file(path: &Path) -> Result<Vec<Location>> {
    let text =
        std::fs::read_to_string(path).map_err(|e| err(format!("{}: {e}", path.display())))?;
    parse(&text).map_err(|e| err(format!("{}: {e}", path.display())))
}

/// The `[[storage]]` entries of settings text.
pub fn parse(text: &str) -> Result<Vec<Location>> {
    let file: StorageFile = toml::from_str(text).map_err(|e| err(e.to_string()))?;
    let mut seen = std::collections::HashSet::new();
    file.storage
        .into_iter()
        .map(|c| {
            if !seen.insert(c.name.clone()) {
                return Err(err(format!("two locations are named {}", c.name)));
            }
            Location::from_config(c)
        })
        .collect()
}

fn registry() -> &'static RwLock<BTreeMap<String, Arc<Location>>> {
    static R: OnceLock<RwLock<BTreeMap<String, Arc<Location>>>> = OnceLock::new();
    R.get_or_init(Default::default)
}

/// Make these locations the ones `loc://` URLs resolve against, replacing
/// any set before.
pub fn set(locations: Vec<Location>) {
    let map = locations
        .into_iter()
        .map(|l| (l.name.clone(), Arc::new(l)))
        .collect();
    if let Ok(mut r) = registry().write() {
        *r = map;
    }
}

/// The locations in use, by name.
pub fn all() -> Vec<Arc<Location>> {
    registry()
        .read()
        .map(|r| r.values().cloned().collect())
        .unwrap_or_default()
}

/// One location by name.
pub fn get(name: &str) -> Option<Arc<Location>> {
    registry().read().ok()?.get(name).cloned()
}

/// True for a `loc://` URL.
pub fn is_location_url(s: &str) -> bool {
    s.starts_with(SCHEME)
}

/// The location a `loc://` URL is in, if it is one and that location is
/// set up here.
pub fn location_of(url: &str) -> Option<Arc<Location>> {
    split(url).ok().map(|(l, _)| l)
}

/// The location name in a `loc://` URL, whether or not it is set up here.
pub fn name_in(url: &str) -> Option<&str> {
    let rest = url.strip_prefix(SCHEME)?;
    Some(rest.split_once('/').map_or(rest, |(n, _)| n))
}

/// What a `loc://` URL points at.
pub enum Resolved {
    /// A file or folder on this computer.
    File(PathBuf),
    /// An object to stream: its HTTP address and how to sign requests.
    Object {
        url: String,
        signer: Option<Arc<Signer>>,
    },
}

/// Split `loc://name/path` and check the path cannot climb out of the
/// location.
fn split(url: &str) -> Result<(Arc<Location>, String)> {
    let rest = url
        .strip_prefix(SCHEME)
        .ok_or_else(|| err(format!("{url}: not a loc:// URL")))?;
    let (name, path) = rest.split_once('/').unwrap_or((rest, ""));
    let loc = get(name).ok_or_else(|| {
        err(format!(
            "{url}: no storage location named {name:?} is set up here"
        ))
    })?;
    if path.contains('\\') || path.split('/').any(|p| p == ".." || p == ".") {
        return Err(err(format!(
            "{url}: the path may not contain . or .. parts"
        )));
    }
    Ok((loc, path.trim_start_matches('/').to_owned()))
}

/// Resolve a `loc://` URL against the locations in use.
pub fn resolve(url: &str) -> Result<Resolved> {
    let (loc, path) = split(url)?;
    match &loc.kind {
        Kind::Posix { root } => {
            let p = if path.is_empty() {
                root.clone()
            } else {
                root.join(&path)
            };
            // A symlink inside the share may not lead out of it.
            if let (Ok(real), Ok(real_root)) = (p.canonicalize(), root.canonicalize())
                && !real.starts_with(&real_root)
            {
                return Err(err(format!("{url}: leads outside the location")));
            }
            debug_assert!(p.components().all(|c| c != Component::ParentDir));
            Ok(Resolved::File(p))
        }
        Kind::S3 { base, signer, .. } => {
            if path.is_empty() || path.ends_with('/') {
                return Err(err(format!("{url}: names a folder, not a file")));
            }
            Ok(Resolved::Object {
                url: format!("{base}{}", crate::stream::encode_key(&path)),
                signer: signer.clone(),
            })
        }
    }
}

/// One entry of a folder listing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// The last part of the path.
    pub name: String,
    /// The entry's `loc://` URL; folders end in `/`.
    pub url: String,
    pub dir: bool,
    pub size: Option<u64>,
}

/// The files and folders directly inside a `loc://name/folder/` URL (one
/// level), folders first, then by name.
pub fn list(url: &str) -> Result<Vec<Entry>> {
    let (loc, path) = split(url)?;
    let folder = match path.trim_end_matches('/') {
        "" => String::new(),
        p => format!("{p}/"),
    };
    let mut out = match &loc.kind {
        Kind::Posix { root } => {
            let dir = root.join(&folder);
            if let (Ok(real), Ok(real_root)) = (dir.canonicalize(), root.canonicalize())
                && !real.starts_with(&real_root)
            {
                return Err(err(format!("{url}: leads outside the location")));
            }
            let mut v = Vec::new();
            for e in std::fs::read_dir(&dir).map_err(|e| err(format!("{url}: {e}")))? {
                let e = e.map_err(|e| err(format!("{url}: {e}")))?;
                let name = e.file_name().to_string_lossy().into_owned();
                if name.starts_with('.') {
                    continue;
                }
                let md = e.metadata().ok();
                let dir = md.as_ref().is_some_and(|m| m.is_dir());
                v.push(Entry {
                    url: format!(
                        "{SCHEME}{}/{folder}{name}{}",
                        loc.name,
                        if dir { "/" } else { "" }
                    ),
                    size: md.filter(|m| m.is_file()).map(|m| m.len()),
                    name,
                    dir,
                });
            }
            v
        }
        Kind::S3 {
            bucket_url,
            prefix,
            signer,
            ..
        } => {
            let full = format!("{prefix}{folder}");
            crate::stream::list_bucket(bucket_url, &full, signer.clone())?
                .into_iter()
                .filter_map(|(key, size)| {
                    let rel = key.strip_prefix(&full)?.to_owned();
                    if rel.is_empty() {
                        return None;
                    }
                    let dir = rel.ends_with('/');
                    let name = rel.trim_end_matches('/').to_owned();
                    Some(Entry {
                        url: format!("{SCHEME}{}/{folder}{rel}", loc.name),
                        name,
                        dir,
                        size: (!dir).then_some(size),
                    })
                })
                .collect()
        }
    };
    out.sort_by(|a, b| {
        b.dir
            .cmp(&a.dir)
            .then_with(|| patina_core::project::natural_cmp(&a.name, &b.name))
    });
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_storage_tables_and_ignores_the_rest() {
        let locs = parse(
            r#"
[server]
public_url = "https://x"

[[storage]]
name = "archive"
kind = "posix"
root = "/mnt/archive"
site = "dc1"
data_class = "identified"

[[storage]]
name = "lab-s3"
kind = "s3"
endpoint = "http://127.0.0.1:7070/"
bucket = "slides"
prefix = "/scans/"
"#,
        )
        .unwrap();
        assert_eq!(locs.len(), 2);
        assert_eq!(locs[0].kind_name(), "posix");
        match &locs[1].kind {
            Kind::S3 {
                base,
                bucket_url,
                prefix,
                signer,
            } => {
                assert_eq!(bucket_url, "http://127.0.0.1:7070/slides/");
                assert_eq!(base, "http://127.0.0.1:7070/slides/scans/");
                assert_eq!(prefix, "scans/");
                assert!(signer.is_none());
            }
            _ => panic!("not s3"),
        }
        assert!(parse("").unwrap().is_empty());
    }

    #[test]
    fn aws_buckets_default_to_virtual_hosts() {
        let l = &parse("[[storage]]\nname = \"a\"\nkind = \"s3\"\nbucket = \"b\"\n").unwrap()[0];
        match &l.kind {
            Kind::S3 { bucket_url, .. } => assert_eq!(bucket_url, "https://b.s3.amazonaws.com/"),
            _ => panic!(),
        }
    }

    #[test]
    fn refuses_bad_settings() {
        for bad in [
            "[[storage]]\nname = \"a b\"\nkind = \"posix\"\nroot = \"/x\"\n",
            "[[storage]]\nname = \"a\"\nkind = \"posix\"\nroot = \"relative\"\n",
            "[[storage]]\nname = \"a\"\nkind = \"posix\"\nroot = \"/x\"\nmystery = 1\n",
            "[[storage]]\nname = \"a\"\nkind = \"tape\"\n",
            "[[storage]]\nname = \"a\"\nkind = \"posix\"\nroot = \"/x\"\ndata_class = \"secret\"\n",
            "[[storage]]\nname = \"a\"\nkind = \"s3\"\nbucket = \"b\"\naccess_key_id_env = \"X\"\n",
            "[[storage]]\nname = \"a\"\nkind = \"s3\"\nbucket = \"b\"\nendpoint = \"ftp://x\"\n",
            "[[storage]]\nname = \"a\"\nkind = \"posix\"\nroot = \"/x\"\n[[storage]]\nname = \"a\"\nkind = \"posix\"\nroot = \"/y\"\n",
        ] {
            assert!(parse(bad).is_err(), "accepted: {bad}");
        }
    }

    #[test]
    fn posix_paths_stay_inside() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("case1")).unwrap();
        std::fs::write(dir.path().join("case1/a.svs"), b"x").unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("secret.svs"), b"y").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(outside.path(), dir.path().join("escape")).unwrap();
        let cfg = format!(
            "[[storage]]\nname = \"t-posix\"\nkind = \"posix\"\nroot = {:?}\n",
            dir.path().display().to_string()
        );
        let mut locs = parse(&cfg).unwrap();
        locs.extend(all().iter().map(|l| (**l).clone()));
        set(locs);

        match resolve("loc://t-posix/case1/a.svs").unwrap() {
            Resolved::File(p) => assert_eq!(p, dir.path().join("case1/a.svs")),
            Resolved::Object { .. } => panic!(),
        }
        assert!(resolve("loc://t-posix/../etc/passwd").is_err());
        assert!(resolve("loc://t-posix/case1/./a.svs").is_err());
        assert!(resolve("loc://nowhere/a.svs").is_err());
        #[cfg(unix)]
        assert!(resolve("loc://t-posix/escape/secret.svs").is_err());

        let top = list("loc://t-posix/").unwrap();
        assert!(top.iter().any(|e| e.dir && e.url == "loc://t-posix/case1/"));
        let inner = list("loc://t-posix/case1/").unwrap();
        assert_eq!(
            inner,
            vec![Entry {
                name: "a.svs".into(),
                url: "loc://t-posix/case1/a.svs".into(),
                dir: false,
                size: Some(1),
            }]
        );
        #[cfg(unix)]
        assert!(list("loc://t-posix/escape/").is_err());
    }
}
