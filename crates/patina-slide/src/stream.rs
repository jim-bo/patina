//! Streaming slides from object storage and HTTPS, without downloading
//! them.
//!
//! [`HttpSource`] is a [`ByteSource`] over a URL that answers HTTP range
//! requests: public S3 (`s3://bucket/key`), Google Cloud Storage
//! (`gs://bucket/key`) and plain `https://` servers. Reads are rounded out to
//! fixed blocks ([`BLOCK`] bytes). Blocks already held come from memory or
//! from the disk cache; the missing ones next to each other are fetched in
//! one range request (range coalescing), so the IFD of a TIFF or a row of
//! neighbouring tiles costs one round trip. Two threads that need the same
//! block wait for one fetch rather than making two.
//!
//! The disk cache ([`DiskCache`]) keeps blocks between runs in the person's
//! cache folder, keyed by URL, size and ETag (so a file that changes at the
//! source is never mixed with old blocks), capped in size with the least
//! recently used blocks removed first. It is a cache, not a copy: Patina
//! never serves these blocks to anyone else.
//!
//! Range GETs carry `If-Match` with the ETag seen when the slide was
//! opened, so a file replaced at the source mid-session fails loudly instead
//! of returning a mix of old and new bytes.

use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::Duration;

use patina_types::{LruCache, PatinaError, Result, Weigh};

use crate::share::{Pool, Share};
use crate::sigv4::Signer;
use crate::source::{ByteSource, check_range};

/// Bytes per cached block. 256 KiB holds a TIFF's IFD and its tile tables,
/// or a handful of neighbouring JPEG tiles, in one request.
pub const BLOCK: u64 = 256 << 10;
/// Most blocks fetched in one range request.
const MAX_RUN_BLOCKS: u64 = 64;
/// Blocks kept in memory per open file, and per slide of many files (a
/// multiplexed DICOM series has one or more for each channel).
const MEMORY_BYTES: usize = 64 << 20;
const SLIDE_MEMORY_BYTES: usize = 256 << 20;
/// What a file keeps however many there are: only those being looked at fill
/// up.
const LEAST_MEMORY_BYTES: usize = 8 << 20;
/// For all open files together.
static POOL: Pool = Pool::new(512 << 20, LEAST_MEMORY_BYTES);
/// Default size cap of the disk cache.
const DEFAULT_DISK_GB: u64 = 20;
/// Attempts per range request on network errors and 5xx answers.
const ATTEMPTS: u32 = 4;

fn err(msg: impl Into<String>) -> PatinaError {
    PatinaError::Backend(format!("stream: {}", msg.into()))
}

/// True for a URL that is read with the person's own account (`hf://` and
/// `synapse://`, [`crate::accounts`]). Their access is theirs alone: a server must not open one,
/// and it is not public data, wherever [`is_stream_url`] stands for that.
pub fn is_account_url(s: &str) -> bool {
    crate::accounts::Site::of(s).is_some()
}

/// True for a URL that [`HttpSource`] streams: `s3://`, `gs://`, `hf://`,
/// `synapse://`, `crdc://` ([`crate::crdc`]), a storage location's `loc://` (see [`crate::locations`]; one in a shared
/// folder is opened as a file), or `https://` and `http://` hosts that
/// are object stores or public [archives](ARCHIVES). Other `http(s)`
/// URLs may be Patina servers; open those with [`HttpSource::open`]
/// directly to stream them. Also true for an `aspera://` address
/// ([`is_aspera_url`]), whose slide opens from its local copy.
pub fn is_stream_url(s: &str) -> bool {
    s.starts_with("s3://")
        || s.starts_with("gs://")
        || is_account_url(s)
        || crate::crdc::is_crdc_url(s)
        || is_aspera_url(s)
        || crate::locations::is_location_url(s)
        || ((s.starts_with("https://") || s.starts_with("http://")) && is_object_store_host(s))
        || ARCHIVES.iter().any(|a| s.starts_with(a))
}

/// True for a published file that is sent by IBM Aspera. It can't be read
/// from there, only from a local copy ([`crate::copies`]).
pub fn is_aspera_url(s: &str) -> bool {
    s.starts_with("aspera://")
}

/// Where archives of published data keep files that anyone may read, and that
/// the data catalog has slides from.
const ARCHIVES: [&str; 3] = [
    "https://zenodo.org/records/",
    "https://ftp.ebi.ac.uk/biostudies/",
    "https://ki.open.care.snd.se/downloads/public/",
];

fn is_object_store_host(url: &str) -> bool {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let host = rest.split('/').next().unwrap_or("");
    host.ends_with(".amazonaws.com")
        || host == "storage.googleapis.com"
        || host.ends_with(".storage.googleapis.com")
}

/// The HTTPS address of an `s3://` or `gs://` URL; `http(s)` URLs as they
/// are. Keys are percent-encoded except for `/`.
pub fn https_url(url: &str) -> Result<String> {
    let split = |rest: &str| -> Result<(String, String)> {
        let (bucket, key) = rest
            .split_once('/')
            .ok_or_else(|| err(format!("{url}: no object key after the bucket")))?;
        if bucket.is_empty() || key.is_empty() {
            return Err(err(format!("{url}: bucket or key is empty")));
        }
        Ok((bucket.to_owned(), encode_key(key)))
    };
    if let Some(rest) = url.strip_prefix("s3://") {
        let (bucket, key) = split(rest)?;
        // Virtual-hosted style on the global endpoint; DNS sends it to the
        // bucket's region.
        Ok(format!("https://{bucket}.s3.amazonaws.com/{key}"))
    } else if let Some(rest) = url.strip_prefix("gs://") {
        let (bucket, key) = split(rest)?;
        Ok(format!("https://storage.googleapis.com/{bucket}/{key}"))
    } else if url.starts_with("https://") || url.starts_with("http://") {
        Ok(url.to_owned())
    } else {
        Err(err(format!("{url}: not an s3://, gs:// or https:// URL")))
    }
}

/// Percent-encode an object key for a URL path, keeping `/`.
pub fn encode_key(key: &str) -> String {
    let mut out = String::with_capacity(key.len());
    for b in key.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~/".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn decode_component(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16)
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The objects under an `s3://bucket/prefix/` URL (anonymous listing,
/// every page), as `s3://` URLs, sorted. For DICOM series, which are a
/// folder of files.
pub fn list_prefix(url: &str) -> Result<Vec<String>> {
    let rest = url
        .strip_prefix("s3://")
        .ok_or_else(|| err(format!("{url}: only s3:// folders can be listed")))?;
    let (bucket, prefix) = rest
        .split_once('/')
        .ok_or_else(|| err(format!("{url}: no folder after the bucket")))?;
    let base = format!("https://{bucket}.s3.amazonaws.com/");
    let fetcher = HttpFetcher::new(&base);
    let mut out = Vec::new();
    let mut token: Option<String> = None;
    loop {
        let mut q = format!("{base}?list-type=2&prefix={}", encode_query(prefix));
        if let Some(t) = &token {
            q.push_str(&format!("&continuation-token={}", encode_query(t)));
        }
        let body = fetcher.with_retries("list", || {
            let resp = fetcher.agent.get(&q).call().map_err(classify)?;
            resp.into_body()
                .read_to_string()
                .map_err(|e| Retry::Again(e.to_string()))
        })?;
        for k in xml_values(&body, "Key") {
            out.push(format!("s3://{bucket}/{k}"));
        }
        token = xml_values(&body, "NextContinuationToken")
            .into_iter()
            .next();
        if token.is_none() {
            break;
        }
    }
    out.sort();
    Ok(out)
}

/// The keys directly under `prefix` in a bucket (one level: sub-folders
/// come back as keys ending in `/`), with sizes, every page. Signed when
/// there is a signer. `bucket_url` is the bucket's address ending in `/`.
pub fn list_bucket(
    bucket_url: &str,
    prefix: &str,
    signer: Option<Arc<Signer>>,
) -> Result<Vec<(String, u64)>> {
    let fetcher = HttpFetcher::new(bucket_url).signed(signer);
    let mut out = Vec::new();
    let mut token: Option<String> = None;
    loop {
        let mut q = format!(
            "{bucket_url}?delimiter=%2F&list-type=2&prefix={}",
            encode_query(prefix)
        );
        if let Some(t) = &token {
            q.push_str(&format!("&continuation-token={}", encode_query(t)));
        }
        let body = fetcher.with_retries("list", || {
            let resp = fetcher.get(&q, &[]).call().map_err(classify)?;
            resp.into_body()
                .read_to_string()
                .map_err(|e| Retry::Again(e.to_string()))
        })?;
        let doc = roxmltree::Document::parse(&body)
            .map_err(|e| err(format!("{bucket_url}: listing: {e}")))?;
        let child = |n: roxmltree::Node, name: &str| {
            n.children()
                .find(|c| c.tag_name().name() == name)
                .and_then(|c| c.text())
                .map(str::to_owned)
        };
        for n in doc.descendants() {
            match n.tag_name().name() {
                "Contents" => {
                    if let Some(k) = child(n, "Key") {
                        let size = child(n, "Size").and_then(|s| s.parse().ok()).unwrap_or(0);
                        out.push((k, size));
                    }
                }
                "CommonPrefixes" => {
                    if let Some(k) = child(n, "Prefix") {
                        out.push((k, 0));
                    }
                }
                _ => {}
            }
        }
        token = doc
            .descendants()
            .find(|n| n.tag_name().name() == "NextContinuationToken")
            .and_then(|n| n.text())
            .map(str::to_owned);
        if token.is_none() {
            break;
        }
    }
    Ok(out)
}

fn encode_query(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The text of every `<name>…</name>` in an S3 listing, unescaped.
fn xml_values(body: &str, name: &str) -> Vec<String> {
    let (open, close) = (format!("<{name}>"), format!("</{name}>"));
    let mut out = Vec::new();
    let mut rest = body;
    while let Some(i) = rest.find(&open) {
        let after = &rest[i + open.len()..];
        let Some(j) = after.find(&close) else { break };
        out.push(
            after[..j]
                .replace("&amp;", "&")
                .replace("&lt;", "<")
                .replace("&gt;", ">")
                .replace("&quot;", "\"")
                .replace("&apos;", "'"),
        );
        rest = &after[j + close.len()..];
    }
    out
}

/// What a source has fetched and served; for the streaming gate (bytes
/// fetched against file size) and for tests.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StreamStats {
    /// Range requests made.
    pub requests: u64,
    /// Bytes fetched over the network.
    pub fetched: u64,
    /// Blocks served from memory.
    pub memory_hits: u64,
    /// Blocks served from the disk cache.
    pub disk_hits: u64,
}

#[derive(Clone)]
struct Block(Arc<Vec<u8>>);

impl Weigh for Block {
    fn weight(&self) -> usize {
        self.0.len() + 64
    }
}

/// The ranges a source fetches over the network. [`HttpFetcher`] is the
/// real one; tests count and shape requests with their own.
pub trait Fetcher: Send + Sync {
    /// Length and ETag of the object.
    fn head(&self) -> Result<(u64, Option<String>)>;
    /// Bytes `start..end` (end exclusive). Must return exactly that many.
    fn range(&self, start: u64, end: u64) -> Result<Vec<u8>>;
}

/// Range requests with ureq, through the system's proxy settings and
/// trusted certificates.
pub struct HttpFetcher {
    url: String,
    /// What messages call it.
    name: String,
    /// An `authorization` header to send.
    authorization: Option<String>,
    agent: ureq::Agent,
    etag: Mutex<Option<String>>,
    /// `Last-Modified`, for stores that send no ETag (Versity S3 Gateway
    /// on files put in its folder from outside).
    last_modified: Mutex<Option<String>>,
    /// Signs every request when the store needs credentials.
    signer: Option<Arc<Signer>>,
}

/// One agent for every file, so files of one bucket share connections: a
/// DICOM series is dozens to hundreds of files.
fn agent() -> ureq::Agent {
    static AGENT: std::sync::OnceLock<ureq::Agent> = std::sync::OnceLock::new();
    AGENT
        .get_or_init(|| {
            let tls = ureq::tls::TlsConfig::builder()
                .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                .build();
            ureq::Agent::config_builder()
                .tls_config(tls)
                .user_agent(concat!("patina/", env!("CARGO_PKG_VERSION")))
                .timeout_connect(Some(Duration::from_secs(15)))
                .timeout_recv_body(Some(Duration::from_secs(120)))
                .max_idle_connections(64)
                .max_idle_connections_per_host(32)
                .build()
                .new_agent()
        })
        .clone()
}

impl HttpFetcher {
    pub fn new(https_url: &str) -> Self {
        Self {
            url: https_url.to_owned(),
            name: https_url.to_owned(),
            authorization: None,
            agent: agent(),
            etag: Mutex::new(None),
            last_modified: Mutex::new(None),
            signer: None,
        }
    }

    /// Call the file `name` in messages, as its address is not for showing.
    pub(crate) fn named(mut self, name: &str) -> Self {
        self.name = name.to_owned();
        self
    }

    /// Send this `authorization` header, and read only the file with `etag`.
    pub(crate) fn with(mut self, authorization: Option<String>, etag: Option<String>) -> Self {
        self.authorization = authorization;
        self.etag = Mutex::new(etag);
        self
    }

    /// Sign every request with `signer` (none: anonymous).
    pub fn signed(mut self, signer: Option<Arc<Signer>>) -> Self {
        self.signer = signer;
        self
    }

    /// A GET of `url` with these headers, signed when there is a signer.
    fn get(
        &self,
        url: &str,
        headers: &[(&str, &str)],
    ) -> ureq::RequestBuilder<ureq::typestate::WithoutBody> {
        let mut req = self.agent.get(url);
        for (k, v) in headers {
            req = req.header(*k, *v);
        }
        if let Some(a) = &self.authorization {
            req = req.header("authorization", a);
        }
        if let Some(s) = &self.signer {
            for (k, v) in s.sign_get(url, headers) {
                req = req.header(k, v);
            }
        }
        req
    }

    fn with_retries<T>(
        &self,
        what: &str,
        f: impl Fn() -> std::result::Result<T, Retry>,
    ) -> Result<T> {
        let mut last = String::new();
        for attempt in 0..ATTEMPTS {
            if attempt > 0 {
                std::thread::sleep(Duration::from_millis(200 << attempt));
            }
            match f() {
                Ok(v) => return Ok(v),
                Err(Retry::Fatal(e)) => return Err(err(format!("{}: {what}: {e}", self.name))),
                Err(Retry::Again(e)) => last = e,
            }
        }
        Err(err(format!(
            "{}: {what}: {last} (after {ATTEMPTS} tries)",
            self.name
        )))
    }
}

enum Retry {
    Again(String),
    Fatal(String),
}

fn classify(e: ureq::Error) -> Retry {
    match e {
        ureq::Error::StatusCode(c) if c >= 500 || c == 429 => Retry::Again(format!("HTTP {c}")),
        ureq::Error::StatusCode(403) => {
            Retry::Fatal("HTTP 403: the source refuses access to this file".into())
        }
        ureq::Error::StatusCode(404) => Retry::Fatal("HTTP 404: no such file at the source".into()),
        ureq::Error::StatusCode(412) => {
            Retry::Fatal("the file changed at the source since it was opened".into())
        }
        ureq::Error::StatusCode(c) => Retry::Fatal(format!("HTTP {c}")),
        e @ (ureq::Error::Io(_)
        | ureq::Error::Timeout(_)
        | ureq::Error::ConnectionFailed
        | ureq::Error::HostNotFound) => Retry::Again(e.to_string()),
        e => Retry::Fatal(e.to_string()),
    }
}

impl Fetcher for HttpFetcher {
    fn head(&self) -> Result<(u64, Option<String>)> {
        // A one-byte range GET rather than HEAD: every range server answers
        // it, and its Content-Range carries the length.
        let (len, etag, last_modified) = self.with_retries("size", || {
            let resp = self
                .get(&self.url, &[("range", "bytes=0-0")])
                .call()
                .map_err(classify)?;
            let status = resp.status().as_u16();
            let h = resp.headers();
            let header = |name: &str| {
                h.get(name)
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_owned)
                    .filter(|v| !v.is_empty() && v != "\"\"")
            };
            let etag = header("etag");
            let last_modified = header("last-modified");
            if status != 206 {
                return Err(Retry::Fatal(format!(
                    "the server answered {status} to a range request; it cannot be streamed, download it instead"
                )));
            }
            let total = h
                .get("content-range")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.rsplit('/').next())
                .and_then(|v| v.trim().parse::<u64>().ok())
                .ok_or_else(|| Retry::Fatal("no length in Content-Range".into()))?;
            // Read the one byte: a connection with an unread body is closed,
            // and the next read would pay for a new one.
            std::io::copy(
                &mut resp.into_body().into_reader().take(1024),
                &mut std::io::sink(),
            )
            .map_err(|e| Retry::Again(e.to_string()))?;
            Ok((total, etag, last_modified))
        })?;
        *self.etag.lock().map_err(|_| err("lock poisoned"))? = etag.clone();
        *self
            .last_modified
            .lock()
            .map_err(|_| err("lock poisoned"))? = last_modified.clone();
        // With no ETag, the modification time stands in for it in the cache
        // key, so a file changed in place is not mixed with old blocks.
        Ok((len, etag.or(last_modified.map(|l| format!("modified {l}")))))
    }

    fn range(&self, start: u64, end: u64) -> Result<Vec<u8>> {
        let want = end - start;
        let etag = self.etag.lock().map_err(|_| err("lock poisoned"))?.clone();
        let modified = self
            .last_modified
            .lock()
            .map_err(|_| err("lock poisoned"))?
            .clone();
        let range = format!("bytes={start}-{}", end - 1);
        self.with_retries("range read", || {
            let mut headers = vec![("range", range.as_str())];
            match (&etag, &modified) {
                (Some(e), _) => headers.push(("if-match", e.as_str())),
                (None, Some(m)) => headers.push(("if-unmodified-since", m.as_str())),
                (None, None) => {}
            }
            let resp = self.get(&self.url, &headers).call().map_err(classify)?;
            if resp.status().as_u16() != 206 {
                return Err(Retry::Fatal(format!(
                    "the server answered {} to a range request",
                    resp.status().as_u16()
                )));
            }
            let mut buf = Vec::with_capacity(want as usize);
            resp.into_body()
                .into_with_config()
                .limit(want + 1)
                .reader()
                .read_to_end(&mut buf)
                .map_err(|e| Retry::Again(e.to_string()))?;
            if buf.len() as u64 != want {
                return Err(Retry::Again(format!(
                    "asked for {want} bytes, got {}",
                    buf.len()
                )));
            }
            Ok(buf)
        })
    }
}

/// A [`ByteSource`] over a URL, with range coalescing and a block cache.
pub struct HttpSource {
    url: String,
    name: String,
    len: u64,
    fetcher: Box<dyn Fetcher>,
    disk: Option<(Arc<DiskCache>, PathBuf)>,
    memory: Mutex<LruCache<u64, Block>>,
    /// How many files the slide has.
    files: AtomicUsize,
    share: Share,
    in_flight: Mutex<HashSet<u64>>,
    landed: Condvar,
    requests: AtomicU64,
    fetched: AtomicU64,
    memory_hits: AtomicU64,
    disk_hits: AtomicU64,
}

impl HttpSource {
    /// Open `url` (`s3://`, `gs://` or `https://`) with the default disk
    /// cache ([`default_cache`]).
    pub fn open(url: &str) -> Result<Self> {
        if crate::locations::is_location_url(url) {
            return match crate::locations::resolve(url)? {
                crate::locations::Resolved::Object { url: https, signer } => {
                    Self::open_signed(url, &https, signer)
                }
                crate::locations::Resolved::File(p) => Err(err(format!(
                    "{url} is the file {} in a shared folder; open it as a file",
                    p.display()
                ))),
            };
        }
        if let Some(site) = crate::accounts::Site::of(url) {
            let fetcher = Box::new(crate::accounts::SignedFetcher::account(site, url, None));
            return Self::with_fetcher(url, fetcher, default_cache());
        }
        if crate::crdc::is_crdc_url(url) {
            let fetcher = Box::new(crate::accounts::SignedFetcher::crdc(url));
            return Self::with_fetcher(url, fetcher, default_cache());
        }
        if is_aspera_url(url) {
            return Err(err(format!(
                "{url} comes only by IBM Aspera and does not stream. Keep a copy of it from the Data catalog, and it opens from there"
            )));
        }
        let https = https_url(url)?;
        Self::with_fetcher(url, Box::new(HttpFetcher::new(&https)), default_cache())
    }

    /// Open a file that needs an account ([`is_account_url`]) with the token
    /// `account` gives, keeping nothing of it on disk: only that person may
    /// read it.
    pub fn open_as(url: &str, account: crate::hf::Account) -> Result<Self> {
        let site = crate::accounts::Site::of(url)
            .ok_or_else(|| err(format!("{url} is not read with an account")))?;
        let fetcher = Box::new(crate::accounts::SignedFetcher::account(
            site,
            url,
            Some(account),
        ));
        Self::with_fetcher(url, fetcher, None)
    }

    /// Open an object at `https_url`, signing requests with `signer`;
    /// `url` is the name the slide is known by (its `loc://` URL).
    pub fn open_signed(url: &str, https_url: &str, signer: Option<Arc<Signer>>) -> Result<Self> {
        Self::with_fetcher(
            url,
            Box::new(HttpFetcher::new(https_url).signed(signer)),
            default_cache(),
        )
    }

    /// Open with a given fetcher and cache.
    pub fn with_fetcher(
        url: &str,
        fetcher: Box<dyn Fetcher>,
        cache: Option<Arc<DiskCache>>,
    ) -> Result<Self> {
        let (len, etag) = fetcher.head()?;
        let path = url.split(['?', '#']).next().unwrap_or(url);
        let name = decode_component(path.rsplit('/').next().unwrap_or(path));
        let disk = cache.map(|c| {
            let dir = c.root.join(cache_key(url, len, etag.as_deref()));
            (c, dir)
        });
        if let Some((_, dir)) = &disk {
            // Best effort: a cache that cannot be written is skipped.
            if std::fs::create_dir_all(dir).is_ok() {
                let _ = std::fs::write(
                    dir.join("source.txt"),
                    format!("{url}\n{len}\n{}\n", etag.as_deref().unwrap_or("")),
                );
            }
        }
        Ok(Self {
            url: url.to_owned(),
            name,
            len,
            fetcher,
            disk,
            memory: Mutex::new(LruCache::new(MEMORY_BYTES)),
            files: AtomicUsize::new(1),
            share: POOL.join(),
            in_flight: Mutex::new(HashSet::new()),
            landed: Condvar::new(),
            requests: AtomicU64::new(0),
            fetched: AtomicU64::new(0),
            memory_hits: AtomicU64::new(0),
            disk_hits: AtomicU64::new(0),
        })
    }

    /// What this file may keep in memory now.
    fn memory_budget(&self) -> usize {
        let of_slide = SLIDE_MEMORY_BYTES / self.files.load(Ordering::Relaxed);
        of_slide
            .min(self.share.bytes())
            .clamp(LEAST_MEMORY_BYTES, MEMORY_BYTES)
    }

    /// What this source has fetched and served so far.
    pub fn stats(&self) -> StreamStats {
        StreamStats {
            requests: self.requests.load(Ordering::Relaxed),
            fetched: self.fetched.load(Ordering::Relaxed),
            memory_hits: self.memory_hits.load(Ordering::Relaxed),
            disk_hits: self.disk_hits.load(Ordering::Relaxed),
        }
    }

    fn block_len(&self, b: u64) -> u64 {
        BLOCK.min(self.len - b * BLOCK)
    }

    fn block_path(&self, b: u64) -> Option<(&Arc<DiskCache>, PathBuf)> {
        self.disk
            .as_ref()
            .map(|(c, dir)| (c, dir.join(format!("{b:08x}.blk"))))
    }

    /// The block from memory or disk, if held.
    fn held(&self, b: u64) -> Result<Option<Block>> {
        if let Some(v) = self
            .memory
            .lock()
            .map_err(|_| err("lock poisoned"))?
            .get(&b)
        {
            self.memory_hits.fetch_add(1, Ordering::Relaxed);
            return Ok(Some(v.clone()));
        }
        if let Some((cache, path)) = self.block_path(b)
            && let Some(data) = cache.get(&path, self.block_len(b))
        {
            self.disk_hits.fetch_add(1, Ordering::Relaxed);
            let block = Block(Arc::new(data));
            let mut mem = self.memory.lock().map_err(|_| err("lock poisoned"))?;
            mem.set_budget(self.memory_budget());
            mem.insert(b, block.clone());
            return Ok(Some(block));
        }
        Ok(None)
    }

    /// Fetch blocks `first..=last` in one request, keep them and add them to
    /// `have`.
    fn fetch_run(&self, first: u64, last: u64, have: &mut HashMap<u64, Block>) -> Result<()> {
        let start = first * BLOCK;
        let end = (last * BLOCK + self.block_len(last)).min(self.len);
        let data = self.fetcher.range(start, end)?;
        self.requests.fetch_add(1, Ordering::Relaxed);
        self.fetched.fetch_add(end - start, Ordering::Relaxed);
        let mut mem = self.memory.lock().map_err(|_| err("lock poisoned"))?;
        mem.set_budget(self.memory_budget());
        for b in first..=last {
            let s = ((b - first) * BLOCK) as usize;
            let e = s + self.block_len(b) as usize;
            let block = Block(Arc::new(data[s..e].to_vec()));
            if let Some((cache, path)) = self.block_path(b) {
                cache.put(&path, &block.0);
            }
            mem.insert(b, block.clone());
            have.insert(b, block);
        }
        Ok(())
    }

    fn fetch_mine(&self, mine: &[u64], have: &mut HashMap<u64, Block>) -> Result<()> {
        let mut i = 0;
        while i < mine.len() {
            let mut j = i;
            while j + 1 < mine.len()
                && mine[j + 1] == mine[j] + 1
                && mine[j + 1] - mine[i] < MAX_RUN_BLOCKS
            {
                j += 1;
            }
            self.fetch_run(mine[i], mine[j], have)?;
            i = j + 1;
        }
        Ok(())
    }
}

impl ByteSource for HttpSource {
    fn len(&self) -> u64 {
        self.len
    }

    fn read_at(&self, offset: u64, len: usize) -> Result<Vec<u8>> {
        check_range(self.len, offset, len)?;
        if len == 0 {
            return Ok(Vec::new());
        }
        let first = offset / BLOCK;
        let last = (offset + len as u64 - 1) / BLOCK;
        let mut have: HashMap<u64, Block> = HashMap::new();
        loop {
            let mut missing = Vec::new();
            for b in first..=last {
                if have.contains_key(&b) {
                    continue;
                }
                match self.held(b)? {
                    Some(v) => {
                        have.insert(b, v);
                    }
                    None => missing.push(b),
                }
            }
            if missing.is_empty() {
                break;
            }
            // Claim the blocks nobody is fetching; wait for the rest.
            let mine: Vec<u64> = {
                let mut fl = self.in_flight.lock().map_err(|_| err("lock poisoned"))?;
                // A fetch may have landed since the check above.
                let mem = self.memory.lock().map_err(|_| err("lock poisoned"))?;
                if missing.iter().all(|b| mem.contains(b)) {
                    continue;
                }
                let mine: Vec<u64> = missing
                    .iter()
                    .copied()
                    .filter(|b| !fl.contains(b) && !mem.contains(b))
                    .collect();
                drop(mem);
                fl.extend(mine.iter().copied());
                if mine.is_empty() {
                    // Someone else is fetching all of them.
                    let _ = self
                        .landed
                        .wait_timeout(fl, Duration::from_secs(30))
                        .map_err(|_| err("lock poisoned"))?;
                    continue;
                }
                mine
            };
            // Straight into `have`: memory may be too small for them all.
            let result = self.fetch_mine(&mine, &mut have);
            {
                let mut fl = self.in_flight.lock().map_err(|_| err("lock poisoned"))?;
                for b in &mine {
                    fl.remove(b);
                }
            }
            self.landed.notify_all();
            result?;
        }
        let mut out = Vec::with_capacity(len);
        for b in first..=last {
            let block = &have[&b].0;
            let bs = b * BLOCK;
            let s = offset.max(bs) - bs;
            let e = (offset + len as u64).min(bs + block.len() as u64) - bs;
            out.extend_from_slice(&block[s as usize..e as usize]);
        }
        Ok(out)
    }

    fn fetch_ahead(&self, ranges: &[(u64, u64)]) {
        let mut blocks: Vec<u64> = ranges
            .iter()
            .filter(|&&(off, len)| len > 0 && off < self.len)
            .flat_map(|&(off, len)| {
                off / BLOCK..=(off.saturating_add(len).min(self.len) - 1) / BLOCK
            })
            .collect();
        blocks.sort_unstable();
        blocks.dedup();
        // More than memory holds would push out what was just fetched.
        let most = self.memory.lock().map_or(0, |m| m.budget_bytes());
        blocks.truncate(most / 2 / BLOCK as usize);
        blocks.retain(|&b| !matches!(self.held(b), Ok(Some(_))));
        // One after another: a second connection costs a handshake, more
        // than the few requests a slide's index takes.
        for run in blocks.chunk_by(|a, b| *b == *a + 1) {
            let start = run[0] * BLOCK;
            let last = run[run.len() - 1];
            let end = last * BLOCK + self.block_len(last);
            // The read that needs it reports the error.
            let _ = self.read_at(start, (end - start) as usize);
        }
    }

    fn one_of(&self, files: usize) {
        if let Ok(mut m) = self.memory.lock() {
            self.files.store(files.max(1), Ordering::Relaxed);
            m.set_budget(self.memory_budget());
        }
    }

    fn name(&self) -> &str {
        &self.name
    }

    fn side_path(&self, name: &str) -> Option<PathBuf> {
        self.disk.as_ref().map(|(_, dir)| dir.join(name))
    }

    fn location(&self) -> &str {
        &self.url
    }

    fn sibling(&self, name: &str) -> Result<Arc<dyn ByteSource>> {
        let url = crate::source::sibling_url(self.location(), name)?;
        Ok(Arc::new(HttpSource::open(&url)?))
    }
}

/// A stable 64-bit FNV-1a hash, as hex: the cache folder of one version of
/// one file.
pub(crate) fn cache_key(url: &str, len: u64, etag: Option<&str>) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in url
        .bytes()
        .chain([0])
        .chain(len.to_le_bytes())
        .chain(etag.unwrap_or("").bytes())
    {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{h:016x}")
}

/// Blocks of streamed slides on disk, shared by every open slide, with a
/// size cap; the least recently used blocks go first.
pub struct DiskCache {
    root: PathBuf,
    cap: u64,
    state: Mutex<DiskState>,
}

#[derive(Default)]
struct DiskState {
    loaded: bool,
    tick: u64,
    total: u64,
    /// Block file to (size, last use).
    entries: HashMap<PathBuf, (u64, u64)>,
}

impl DiskCache {
    pub fn new(root: impl Into<PathBuf>, cap_bytes: u64) -> Self {
        Self {
            root: root.into(),
            cap: cap_bytes,
            state: Mutex::new(DiskState::default()),
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Bytes of blocks held now.
    pub fn used(&self) -> u64 {
        self.state
            .lock()
            .map(|mut s| {
                self.load(&mut s);
                s.total
            })
            .unwrap_or(0)
    }

    /// Read what is on disk once, oldest first, so the cap holds across
    /// runs.
    fn load(&self, s: &mut DiskState) {
        if s.loaded {
            return;
        }
        s.loaded = true;
        let mut found = Vec::new();
        if let Ok(dirs) = std::fs::read_dir(&self.root) {
            for d in dirs.flatten() {
                let Ok(files) = std::fs::read_dir(d.path()) else {
                    continue;
                };
                for f in files.flatten() {
                    let p = f.path();
                    if p.extension().is_some_and(|e| e == "blk")
                        && let Ok(m) = f.metadata()
                    {
                        let t = m.modified().ok();
                        found.push((t, p, m.len()));
                    }
                }
            }
        }
        found.sort_by_key(|(t, ..)| *t);
        for (_, p, size) in found {
            s.tick += 1;
            s.total += size;
            s.entries.insert(p, (size, s.tick));
        }
    }

    fn get(&self, path: &Path, expect: u64) -> Option<Vec<u8>> {
        let data = std::fs::read(path).ok()?;
        if data.len() as u64 != expect {
            return None;
        }
        if let Ok(mut s) = self.state.lock() {
            self.load(&mut s);
            s.tick += 1;
            let t = s.tick;
            if let Some(e) = s.entries.get_mut(path) {
                e.1 = t;
            } else {
                s.total += expect;
                s.entries.insert(path.to_owned(), (expect, t));
            }
        }
        Some(data)
    }

    fn put(&self, path: &Path, data: &[u8]) {
        let size = data.len() as u64;
        if size > self.cap {
            return;
        }
        let tmp = path.with_extension("part");
        if std::fs::write(&tmp, data).is_err() || std::fs::rename(&tmp, path).is_err() {
            let _ = std::fs::remove_file(&tmp);
            return;
        }
        let Ok(mut s) = self.state.lock() else {
            return;
        };
        self.load(&mut s);
        s.tick += 1;
        let t = s.tick;
        if let Some((old, _)) = s.entries.insert(path.to_owned(), (size, t)) {
            s.total -= old;
        }
        s.total += size;
        if s.total > self.cap {
            let mut by_age: Vec<(u64, PathBuf, u64)> = s
                .entries
                .iter()
                .map(|(p, (sz, t))| (*t, p.clone(), *sz))
                .collect();
            by_age.sort_unstable_by_key(|e| e.0);
            for (_, p, sz) in by_age {
                if s.total <= self.cap * 9 / 10 {
                    break;
                }
                let _ = std::fs::remove_file(&p);
                s.entries.remove(&p);
                s.total -= sz;
            }
        }
    }
}

/// The disk cache streamed slides use: `PATINA_STREAM_CACHE`, else
/// `Patina/stream` in the system's cache folder; capped at
/// `PATINA_STREAM_CACHE_GB` gigabytes (default 20; "0.25" works too). `None` when there is no
/// cache folder, or when `PATINA_STREAM_CACHE` is `off`.
pub fn default_cache() -> Option<Arc<DiskCache>> {
    static CACHE: OnceLock<Option<Arc<DiskCache>>> = OnceLock::new();
    CACHE
        .get_or_init(|| {
            let root = match std::env::var("PATINA_STREAM_CACHE") {
                Ok(v) if v == "off" => return None,
                Ok(v) if !v.trim().is_empty() => PathBuf::from(v),
                _ => system_cache_dir()?.join("stream"),
            };
            let cap = cap_bytes(std::env::var("PATINA_STREAM_CACHE_GB").ok().as_deref());
            std::fs::create_dir_all(&root).ok()?;
            Some(Arc::new(DiskCache::new(root, cap)))
        })
        .clone()
}

/// The cache's cap in bytes for a `PATINA_STREAM_CACHE_GB` value, which may
/// be a fraction ("0.25"); the default for none, or one that makes no sense.
fn cap_bytes(gb: Option<&str>) -> u64 {
    let gb = gb
        .and_then(|v| v.trim().parse::<f64>().ok())
        .filter(|gb| gb.is_finite() && *gb >= 0.0)
        .unwrap_or(DEFAULT_DISK_GB as f64);
    (gb * (1u64 << 30) as f64) as u64
}

fn system_cache_dir() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    if cfg!(target_os = "macos") {
        return home.map(|h| h.join("Library/Caches/Patina"));
    }
    if cfg!(windows) {
        return std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("Patina/cache"));
    }
    std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| home.map(|h| h.join(".cache")))
        .map(|d| d.join("patina"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Serves a byte vector and records every range asked for.
    struct Fake {
        data: Vec<u8>,
        ranges: Arc<Mutex<Vec<(u64, u64)>>>,
    }

    impl Fetcher for Fake {
        fn head(&self) -> Result<(u64, Option<String>)> {
            Ok((self.data.len() as u64, Some("\"v1\"".into())))
        }
        fn range(&self, start: u64, end: u64) -> Result<Vec<u8>> {
            self.ranges.lock().unwrap().push((start, end));
            Ok(self.data[start as usize..end as usize].to_vec())
        }
    }

    fn data(n: usize) -> Vec<u8> {
        (0..n).map(|i| (i * 7 + i / 251) as u8).collect()
    }

    type Ranges = Arc<Mutex<Vec<(u64, u64)>>>;

    fn source(n: usize, cache: Option<Arc<DiskCache>>) -> (HttpSource, Ranges, Vec<u8>) {
        let d = data(n);
        let ranges = Arc::new(Mutex::new(Vec::new()));
        let f = Fake {
            data: d.clone(),
            ranges: ranges.clone(),
        };
        let s = HttpSource::with_fetcher("s3://b/dir/a%20b.tif", Box::new(f), cache).unwrap();
        (s, ranges, d)
    }

    #[test]
    fn cache_cap() {
        assert_eq!(cap_bytes(None), 20 << 30);
        assert_eq!(cap_bytes(Some("2")), 2 << 30);
        assert_eq!(cap_bytes(Some(" 0.25 ")), 256 << 20);
        assert_eq!(cap_bytes(Some("lots")), 20 << 30);
        assert_eq!(cap_bytes(Some("-1")), 20 << 30);
    }

    #[test]
    fn archives_of_published_data_stream() {
        assert!(is_stream_url(
            "https://zenodo.org/records/7418555/files/scc_34_nz20.tif"
        ));
        assert!(!is_stream_url("https://zenodo.org.example.org/records/1"));
        assert!(!is_stream_url("https://example.org/a.tif"));
    }

    #[test]
    fn urls() {
        assert_eq!(
            https_url("s3://camelyon-dataset/CAMELYON16/images/normal_001.tif").unwrap(),
            "https://camelyon-dataset.s3.amazonaws.com/CAMELYON16/images/normal_001.tif"
        );
        assert_eq!(
            https_url("gs://idc-open-data/a b/c.dcm").unwrap(),
            "https://storage.googleapis.com/idc-open-data/a%20b/c.dcm"
        );
        assert!(https_url("s3://bucket-only").is_err());
        assert!(is_stream_url("s3://x/y"));
        let sent = "aspera://example.org/collection/x/#1/a.svs";
        assert!(is_stream_url(sent));
        let e = HttpSource::open(sent).err().unwrap().to_string();
        assert!(e.contains("Keep a copy"), "{e}");
        assert!(is_stream_url("https://x.s3.amazonaws.com/y"));
        assert!(!is_stream_url("https://patina.example.org/slides/1"));
        assert!(!is_stream_url("/tmp/a.tif"));
    }

    #[test]
    fn a_slide_of_many_files_shares_the_memory() {
        let n = 20 << 20;
        let (s, ranges, d) = source(n, None);
        s.read_at(0, n).unwrap();
        assert!(s.memory.lock().unwrap().used_bytes() > n);
        s.one_of(36);
        let used = || s.memory.lock().unwrap().used_bytes();
        assert!(used() <= LEAST_MEMORY_BYTES, "{}", used());
        // A read larger than its share is still answered, asking once.
        ranges.lock().unwrap().clear();
        assert_eq!(s.read_at(0, 12 << 20).unwrap(), d[..12 << 20]);
        assert_eq!(ranges.lock().unwrap().len(), 1);
        assert!(used() <= LEAST_MEMORY_BYTES, "{}", used());
    }

    #[test]
    fn many_open_slides_share_the_memory() {
        let n = 20 << 20;
        let (s, _, _) = source(n, None);
        s.read_at(0, 15 << 20).unwrap();
        let used = || s.memory.lock().unwrap().used_bytes();
        assert!(used() >= 15 << 20);
        let others: Vec<_> = (0..64).map(|_| source(10, None)).collect();
        // Room is made at the next addition.
        s.read_at(n as u64 - 10, 10).unwrap();
        assert!(used() <= LEAST_MEMORY_BYTES, "{}", used());
        drop(others);
    }

    #[test]
    fn reads_match_the_bytes_and_coalesce() {
        let n = (BLOCK * 10 + 1234) as usize;
        let (s, ranges, d) = source(n, None);
        assert_eq!(s.name(), "a b.tif");
        assert_eq!(s.len(), n as u64);
        // Spans blocks 1..=3: one request for all three.
        let off = BLOCK + 100;
        let got = s.read_at(off, (BLOCK * 2) as usize).unwrap();
        assert_eq!(got, d[off as usize..(off + BLOCK * 2) as usize]);
        assert_eq!(ranges.lock().unwrap().len(), 1);
        assert_eq!(ranges.lock().unwrap()[0], (BLOCK, BLOCK * 4));
        // Inside held blocks: no request.
        s.read_at(BLOCK * 2, 10).unwrap();
        assert_eq!(ranges.lock().unwrap().len(), 1);
        // Blocks 0..=4 with 1..=3 held: two one-block requests.
        let got = s.read_at(10, (BLOCK * 4) as usize).unwrap();
        assert_eq!(got, d[10..10 + (BLOCK * 4) as usize]);
        assert_eq!(ranges.lock().unwrap().len(), 3);
        // The short last block.
        let got = s.read_at(n as u64 - 5, 5).unwrap();
        assert_eq!(got, d[n - 5..]);
        assert!(s.read_at(n as u64 - 5, 6).is_err());
        let st = s.stats();
        assert_eq!(st.requests, 4);
        assert!(st.memory_hits > 0);
    }

    #[test]
    fn disk_cache_survives_a_new_source_and_keeps_its_cap() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Arc::new(DiskCache::new(dir.path(), BLOCK * 6));
        let n = (BLOCK * 8) as usize;
        let (s, ranges, d) = source(n, Some(cache.clone()));
        s.read_at(0, (BLOCK * 3) as usize).unwrap();
        assert_eq!(ranges.lock().unwrap().len(), 1);
        drop(s);
        let (s2, ranges2, _) = source(n, Some(cache.clone()));
        let got = s2.read_at(5, 100).unwrap();
        assert_eq!(got, d[5..105]);
        assert!(ranges2.lock().unwrap().is_empty(), "served from disk");
        assert_eq!(s2.stats().disk_hits, 1);
        // Fill past the cap: the oldest blocks go.
        s2.read_at(BLOCK * 3, (BLOCK * 5) as usize).unwrap();
        assert!(cache.used() <= BLOCK * 6);
    }

    #[test]
    fn threads_share_one_fetch() {
        let n = (BLOCK * 4) as usize;
        let (s, ranges, _) = source(n, None);
        let s = Arc::new(s);
        let hs: Vec<_> = (0..8)
            .map(|i| {
                let s = s.clone();
                std::thread::spawn(move || s.read_at(i * 1000, 500).unwrap())
            })
            .collect();
        for h in hs {
            h.join().unwrap();
        }
        assert_eq!(ranges.lock().unwrap().len(), 1);
    }
}
