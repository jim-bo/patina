//! Fetching one file of a lock whole, from its source, checked.
//!
//! The file lands as `<name>.part`, resumed with a range request if a
//! partial download is there. Its size is checked first, so a truncated
//! transfer is caught before hashing; then its checksum when the lock has an
//! `md5:` or `sha256:` one. Only then is it renamed into place.

use std::fs::OpenOptions;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use md5::Md5;
use patina_slide::accounts::{Place, Site};
use sha2::{Digest, Sha256};

use crate::lock::LockRow;

/// Why a fetch did not finish, so a long download can tell what is worth
/// trying again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FetchError {
    /// Asked to stop.
    Stopped,
    /// The connection failed or the source is down: later may work.
    Network(String),
    /// This computer can't take it yet: the disk is full, read-only or gone,
    /// or a program the download needs is not installed.
    Disk(String),
    /// This file cannot be had as the lock describes it.
    File(String),
}

impl std::fmt::Display for FetchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Stopped => f.write_str("stopped"),
            Self::Network(e) | Self::Disk(e) | Self::File(e) => f.write_str(e),
        }
    }
}

impl FetchError {
    /// An answer from the source: a refusal (4xx) is about the file, except
    /// being asked to slow down; anything else is the connection's fault.
    pub(crate) fn from_source(e: String) -> Self {
        let refused = e
            .split("http status: 4")
            .nth(1)
            .is_some_and(|rest| !rest.starts_with("29") && !rest.starts_with("08"));
        if refused {
            Self::File(e)
        } else {
            Self::Network(e)
        }
    }
}

/// How a fetch is watched: whether to stop, and bytes as they land
/// (including those of a partial file it carries on from).
#[derive(Clone, Copy)]
pub struct Watch<'a> {
    pub stop: &'a (dyn Fn() -> bool + Sync),
    pub bytes: &'a (dyn Fn(u64) + Sync),
}

/// What [`fetch`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FetchOutcome {
    pub path: PathBuf,
    /// False when the file was already there and checked.
    pub downloaded: bool,
    /// `size+md5`, `size+sha256`, or `size` when the lock has no checksum
    /// that can be checked (multipart S3 ETags).
    pub checked: String,
}

pub(crate) fn https(url: &str) -> Result<String, String> {
    if let Some(site) = Site::of(url) {
        // Where a person signed in there gets it; Patina asks `Site::locate`.
        match site {
            Site::HuggingFace => patina_slide::hf::HfFile::parse(url).map(|f| f.web_url()),
            Site::Synapse => patina_slide::synapse::SynapseFile::parse(url).map(|f| f.web_url()),
        }
        .map_err(|e| e.to_string())
    } else if patina_slide::crdc::is_crdc_url(url) {
        // Where the commons hands out the file's address for the next hour.
        patina_slide::crdc::CrdcFile::parse(url)
            .map(|f| f.web_url())
            .map_err(|e| e.to_string())
    } else if let Some(rest) = url.strip_prefix("s3://") {
        let (b, k) = rest.split_once('/').ok_or("bad s3 URL")?;
        Ok(format!("https://{b}.s3.amazonaws.com/{}", encode(k)))
    } else if let Some(rest) = url.strip_prefix("gs://") {
        let (b, k) = rest.split_once('/').ok_or("bad gs URL")?;
        Ok(format!("https://storage.googleapis.com/{b}/{}", encode(k)))
    } else if url.starts_with("https://") || url.starts_with("http://") {
        Ok(url.to_owned())
    } else {
        Err(format!("{url}: not a URL Patina can fetch"))
    }
}

fn encode(k: &str) -> String {
    let mut out = String::new();
    for b in k.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~/".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// An HTTP client for whole-file downloads: no overall time limit (a slide
/// can take many minutes), but a server that does not answer, or sends
/// nothing for a minute in the middle of a file, still fails.
///
/// Shared, so the many small files of a scan reuse their connections.
pub(crate) fn download_agent() -> ureq::Agent {
    use std::time::Duration;
    static AGENT: std::sync::OnceLock<ureq::Agent> = std::sync::OnceLock::new();
    AGENT
        .get_or_init(|| {
            let tls = ureq::tls::TlsConfig::builder()
                .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                .build();
            ureq::Agent::config_builder()
                .tls_config(tls)
                .user_agent(concat!("patina-catalog/", env!("CARGO_PKG_VERSION")))
                .timeout_connect(Some(Duration::from_secs(15)))
                .timeout_recv_response(Some(Duration::from_secs(60)))
                .timeout_per_read(Some(Duration::from_secs(if cfg!(test) { 2 } else { 60 })))
                .max_idle_connections_per_host(FILES_AT_ONCE)
                .build()
                .new_agent()
        })
        .clone()
}

/// An error if `resp`, asked for at `url`, is a web page and not the file:
/// EMBL-EBI's server takes a file for an empty folder now and then, and sends
/// the folder's page as if all were well.
pub(crate) fn no_page(
    resp: &ureq::http::Response<ureq::Body>,
    url: &str,
) -> Result<(), FetchError> {
    let page = (resp.headers().get("content-type"))
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.to_ascii_lowercase().starts_with("text/html"));
    if page && !url.ends_with(".html") {
        return Err(FetchError::Network(format!(
            "{url}: the host sent a web page instead of the file"
        )));
    }
    Ok(())
}

/// Files of one folder fetched side by side.
const FILES_AT_ONCE: usize = 8;

/// Bytes free for this user on the disk that holds `dir` (or its nearest
/// existing parent). `None` where it cannot be found out.
pub fn free_space(dir: &Path) -> Option<u64> {
    let mut d = Some(dir);
    while let Some(p) = d {
        if p.exists() {
            return free_at(p);
        }
        d = p.parent();
    }
    None
}

#[cfg(unix)]
fn free_at(p: &Path) -> Option<u64> {
    let s = rustix::fs::statvfs(p).ok()?;
    Some(s.f_bavail.saturating_mul(s.f_frsize))
}

#[cfg(not(unix))]
fn free_at(_p: &Path) -> Option<u64> {
    None
}

/// Where [`fetch`] puts `row` in `dir`: its key's file name, or for a
/// folder row (a DICOM series or a Xenium run, key ending in `/`) its folder
/// name.
pub fn destination(row: &LockRow, dir: &Path) -> Option<PathBuf> {
    row.key
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .filter(|n| !n.is_empty() && *n != "." && *n != "..")
        .map(|n| dir.join(n))
}

/// Bytes that have come so far of the file that [`fetch`] is putting at
/// `dest`: its `.part`, which for Aspera is a folder with the file in it.
pub fn landed(dest: &Path) -> u64 {
    let mut part = dest.as_os_str().to_owned();
    part.push(".part");
    let part = PathBuf::from(part);
    match std::fs::metadata(&part) {
        Ok(m) if m.is_dir() => crate::aspera::held(&part),
        Ok(m) => m.len(),
        Err(_) => 0,
    }
}

/// Bytes of disk space still needed to fetch `rows` into `dir`: files already
/// there at the right size count nothing, partial downloads count what is left,
/// and archive runs count what is kept on disk (`disk_size`) rather than the
/// discarded parts of the download.
pub fn bytes_needed(rows: &[&LockRow], dir: &Path) -> u64 {
    rows.iter()
        .map(|r| {
            let need = r.disk_size();
            let Some(dest) = destination(r, dir) else {
                return need;
            };
            if r.key.ends_with('/') {
                let have: u64 = std::fs::read_dir(&dest)
                    .map(|rd| {
                        rd.flatten()
                            .filter_map(|e| e.metadata().ok())
                            .map(|m| m.len())
                            .sum()
                    })
                    .unwrap_or(0);
                return need.saturating_sub(have.min(need));
            }
            if std::fs::metadata(&dest).is_ok_and(|m| m.len() == need) {
                return 0;
            }
            let have = landed(&dest);
            need.saturating_sub(have.min(need))
        })
        .sum()
}

/// Whether `need` bytes fit in `dir`, keeping 1 GB spare. `Err` says how
/// much is needed and free; unknown free space passes.
pub fn check_space(need: u64, dir: &Path) -> Result<Option<u64>, String> {
    check_space_against(need, free_space(dir), dir)
}

/// Like [`check_space`], given an explicit free-space reading.
pub fn check_space_against(
    need: u64,
    free: Option<u64>,
    dir: &Path,
) -> Result<Option<u64>, String> {
    const SPARE: u64 = 1 << 30;
    match free {
        Some(free) if need.saturating_add(SPARE) > free => Err(format!(
            "not enough space: this needs {:.1} GB and {} has {:.1} GB free (1 GB is kept spare)",
            need as f64 / 1e9,
            dir.display(),
            free as f64 / 1e9
        )),
        free => Ok(free),
    }
}

/// Whether all of `row` is at `path`, by size: a file has its final name
/// only once its checksum was checked, and a folder is whole when its files
/// add up and none is partial.
pub fn complete(row: &LockRow, path: &Path) -> bool {
    if row.is_run() {
        return crate::runs::complete(row, path);
    }
    if !row.key.ends_with('/') {
        return std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() == row.size);
    }
    let Ok(rd) = std::fs::read_dir(path) else {
        return false;
    };
    let mut have = 0;
    for f in rd.flatten() {
        if f.file_name().to_string_lossy().ends_with(".part") {
            return false;
        }
        have += f
            .metadata()
            .map_or(0, |m| if m.is_file() { m.len() } else { 0 });
    }
    have > 0 && have == row.size
}

/// Check a local file against a lock row: size, then checksum.
pub fn verify(path: &Path, row: &LockRow) -> Result<String, String> {
    let size = std::fs::metadata(path)
        .map_err(|e| format!("{}: {e}", path.display()))?
        .len();
    if size != row.size {
        return Err(format!(
            "{}: {size} bytes, the lock says {} (truncated or changed)",
            path.display(),
            row.size
        ));
    }
    let (kind, want) = row.checksum.split_once(':').unwrap_or(("", ""));
    let got = match kind {
        "md5" => hash::<Md5>(path)?,
        "sha256" => hash::<Sha256>(path)?,
        "crc32" => crc32(path)?,
        _ => return Ok("size".into()),
    };
    if !got.eq_ignore_ascii_case(want) {
        return Err(format!(
            "{}: {kind} {got}, the lock says {want}",
            path.display()
        ));
    }
    Ok(format!("size+{kind}"))
}

/// The checksum a zip archive keeps of each file.
fn crc32(path: &Path) -> Result<String, String> {
    let f = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut r = flate2::CrcReader::new(std::io::BufReader::with_capacity(1 << 20, f));
    std::io::copy(&mut r, &mut std::io::sink()).map_err(|e| e.to_string())?;
    Ok(format!("{:08x}", r.crc().sum()))
}

fn hash<D: Digest>(path: &Path) -> Result<String, String> {
    let mut f = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut d = D::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        d.update(&buf[..n]);
    }
    Ok(d.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Download `row` into `dir` (as its key's file name), resuming a partial
/// download, and check it. A file already there that checks out is kept.
pub fn fetch(row: &LockRow, dir: &Path) -> Result<FetchOutcome, String> {
    fetch_unless(row, dir, &|| false)
}

/// [`fetch`], giving up once `stop` says so. What was fetched stays, so
/// fetching again picks up the rest.
pub fn fetch_unless(
    row: &LockRow,
    dir: &Path,
    stop: &(dyn Fn() -> bool + Sync),
) -> Result<FetchOutcome, String> {
    let w = Watch {
        stop,
        bytes: &|_| {},
    };
    fetch_watched(row, dir, w).map_err(|e| e.to_string())
}

/// [`fetch`], watched by `w`.
pub fn fetch_watched(row: &LockRow, dir: &Path, w: Watch<'_>) -> Result<FetchOutcome, FetchError> {
    let dest =
        destination(row, dir).ok_or_else(|| FetchError::File(format!("bad key {:?}", row.key)))?;
    if row.is_run() {
        return crate::runs::fetch(row, &dest, w);
    }
    if row.key.ends_with('/') {
        return fetch_folder(row, &dest, w);
    }
    let disk = |p: &Path, e: std::io::Error| FetchError::Disk(format!("{}: {e}", p.display()));
    let name = dest
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    std::fs::create_dir_all(dir).map_err(|e| disk(dir, e))?;
    if dest.exists()
        && let Ok(checked) = verify(&dest, row)
    {
        (w.bytes)(row.size);
        return Ok(FetchOutcome {
            path: dest,
            downloaded: false,
            checked,
        });
    }
    let part = dir.join(format!("{name}.part"));
    if let Some((zip, member)) = crate::zipped::split(&row.url) {
        crate::zipped::unpack(zip, member, &part, w)?;
        return keep(row, &part, dest);
    }
    if let Some((page, package, path)) = crate::aspera::split(&row.url) {
        let got = crate::aspera::fetch(&page, package, path, &part, w)?;
        let done = keep(row, &got, dest)?;
        let _ = std::fs::remove_dir_all(&part);
        return Ok(done);
    }
    let have = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
    let account = Site::of(&row.url);
    let commons = patina_slide::crdc::is_crdc_url(&row.url);
    let place = if let Some(site) = account {
        site.locate(&row.url)
            .map_err(|e| from_account(&e.to_string()))?
    } else if commons {
        patina_slide::crdc::locate(&row.url).map_err(|e| from_account(&e.to_string()))?
    } else {
        Place {
            address: https(&row.url).map_err(FetchError::File)?,
            authorization: None,
        }
    };
    // A signed address is not for showing.
    let url = if account.is_some() || commons {
        &row.url
    } else {
        &place.address
    };
    let agent = download_agent();
    let mut req = agent.get(&place.address);
    if let Some(a) = &place.authorization {
        req = req.header("Authorization", a);
    }
    let resume = have > 0 && have < row.size;
    if resume {
        req = req.header("Range", &format!("bytes={have}-"));
    }
    let resp = req
        .call()
        .map_err(|e| FetchError::from_source(format!("{url}: {e}")))?;
    no_page(&resp, url)?;
    let status = resp.status().as_u16();
    let append = resume && status == 206;
    let mut out = OpenOptions::new()
        .create(true)
        .write(true)
        .append(append)
        .truncate(!append)
        .open(&part)
        .map_err(|e| disk(&part, e))?;
    let mut body = resp
        .into_body()
        .into_with_config()
        .limit(row.size.saturating_add(1))
        .reader();
    if append {
        (w.bytes)(have);
    }
    let mut got = if append { have } else { 0 };
    let mut buf = vec![0u8; 256 << 10];
    loop {
        if (w.stop)() {
            return Err(FetchError::Stopped);
        }
        let n = match body.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(FetchError::Network(format!("{url}: {e}"))),
        };
        got += n as u64;
        if got > row.size {
            drop(out);
            let _ = std::fs::remove_file(&part);
            return Err(FetchError::File(format!(
                "{url}: longer than the {} bytes the lock says (changed since it was listed)",
                row.size
            )));
        }
        out.write_all(&buf[..n]).map_err(|e| disk(&part, e))?;
        (w.bytes)(n as u64);
    }
    out.sync_all().map_err(|e| disk(&part, e))?;
    drop(out);
    keep(row, &part, dest)
}

/// Not reaching Hugging Face may pass; being refused by it is about the file.
fn from_account(e: &str) -> FetchError {
    if ["could not ask", "not answering", "answered HTTP"]
        .iter()
        .any(|s| e.contains(s))
    {
        FetchError::Network(e.to_owned())
    } else {
        FetchError::File(e.to_owned())
    }
}

/// Check a finished download, and give it its name.
fn keep(row: &LockRow, part: &Path, dest: PathBuf) -> Result<FetchOutcome, FetchError> {
    let checked = match verify(part, row) {
        Ok(c) => c,
        Err(e) => {
            // A wrong size may be a dropped connection: keep it to resume.
            // A wrong checksum is bad data: remove it.
            if !e.contains("bytes, the lock says") {
                let _ = std::fs::remove_file(part);
            }
            return Err(FetchError::File(e));
        }
    };
    std::fs::rename(part, &dest)
        .map_err(|e| FetchError::Disk(format!("{}: {e}", dest.display())))?;
    Ok(FetchOutcome {
        path: dest,
        downloaded: true,
        checked,
    })
}

/// A folder row (a DICOM series): list the folder, check its total size
/// against the lock, and fetch each file into `dest`, checked by its MD5
/// when S3 gives one. A folder fetched before (its files add up to the
/// lock's size, none partial) is kept without asking the source again.
fn fetch_folder(row: &LockRow, dest: &Path, w: Watch<'_>) -> Result<FetchOutcome, FetchError> {
    if complete(row, dest) {
        (w.bytes)(row.size);
        return Ok(FetchOutcome {
            path: dest.to_path_buf(),
            downloaded: false,
            checked: "size (fetched before)".into(),
        });
    }
    let rest = row.url.strip_prefix("s3://").ok_or_else(|| {
        FetchError::File(format!("{}: only s3:// folders can be fetched", row.url))
    })?;
    let (bucket, prefix) = rest
        .split_once('/')
        .ok_or_else(|| FetchError::File(format!("{}: no folder", row.url)))?;
    // Some folders have an empty object standing for the folder itself.
    let objects: Vec<crate::Object> = crate::list_s3(bucket, prefix)
        .map_err(FetchError::from_source)?
        .into_iter()
        .filter(|o| !o.key.ends_with('/'))
        .collect();
    let total: u64 = objects.iter().map(|o| o.size).sum();
    if total != row.size {
        return Err(FetchError::File(format!(
            "{}: {total} bytes at the source, the lock says {} (changed since it was listed)",
            row.url, row.size
        )));
    }
    let one = |o: &crate::Object| {
        let checksum = if o.etag.len() == 32 && o.etag.chars().all(|c| c.is_ascii_hexdigit()) {
            format!("md5:{}", o.etag.to_ascii_lowercase())
        } else {
            String::new()
        };
        let file = LockRow {
            key: o.key.clone(),
            url: format!("s3://{bucket}/{}", o.key),
            size: o.size,
            checksum,
            ..row.clone()
        };
        fetch_watched(&file, dest, w).map(|f| f.downloaded)
    };
    let next = AtomicUsize::new(0);
    let failed = AtomicBool::new(false);
    let work = || -> Result<bool, FetchError> {
        let mut downloaded = false;
        while !failed.load(Ordering::Relaxed) {
            let Some(o) = objects.get(next.fetch_add(1, Ordering::Relaxed)) else {
                break;
            };
            let got = if (w.stop)() {
                Err(FetchError::Stopped)
            } else {
                one(o)
            };
            downloaded |= got.inspect_err(|_| failed.store(true, Ordering::Relaxed))?;
        }
        Ok(downloaded)
    };
    let mut downloaded = false;
    for r in std::thread::scope(|s| {
        let workers: Vec<_> = (0..FILES_AT_ONCE).map(|_| s.spawn(work)).collect();
        workers
            .into_iter()
            .map(|w| {
                w.join()
                    .unwrap_or_else(|_| Err(FetchError::File("a download thread failed".into())))
            })
            .collect::<Vec<_>>()
    }) {
        downloaded |= r?;
    }
    Ok(FetchOutcome {
        path: dest.to_path_buf(),
        downloaded,
        checked: "size+md5".into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(size: u64, checksum: &str) -> LockRow {
        LockRow {
            key: "images/a.tif".into(),
            url: "s3://b/images/a.tif".into(),
            size,
            kept: 0,
            checksum: checksum.into(),
            case: String::new(),
            slide: String::new(),
            role: "slide".into(),
            dataset: String::new(),
            stain: String::new(),
            licence: String::new(),
            action: "download".into(),
        }
    }

    #[test]
    fn size_is_checked_before_the_checksum() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.tif");
        std::fs::write(&p, b"hello").unwrap();
        // md5("hello")
        let md5 = "md5:5d41402abc4b2a76b9719d911017c592";
        assert_eq!(verify(&p, &row(5, md5)).unwrap(), "size+md5");
        let e = verify(&p, &row(6, md5)).unwrap_err();
        assert!(e.contains("truncated"), "{e}");
        assert!(verify(&p, &row(5, "md5:00000000000000000000000000000000")).is_err());
        assert_eq!(verify(&p, &row(5, "etag:abc-3")).unwrap(), "size");
        let sha = "sha256:2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";
        assert_eq!(verify(&p, &row(5, sha)).unwrap(), "size+sha256");
        // Already there and good: kept, not downloaded.
        let out = fetch(&row(5, md5), dir.path()).unwrap();
        assert!(!out.downloaded);
    }

    #[test]
    fn space_needed_counts_what_is_left() {
        let dir = tempfile::tempdir().unwrap();
        let a = row(10, "");
        let mut b = row(20, "");
        b.key = "images/b.tif".into();
        let mut c = row(30, "");
        c.key = "images/c.tif".into();
        std::fs::write(dir.path().join("a.tif"), [0u8; 10]).unwrap(); // done
        std::fs::write(dir.path().join("b.tif.part"), [0u8; 5]).unwrap(); // partial
        assert_eq!(bytes_needed(&[&a, &b, &c], dir.path()), 15 + 30);
        assert!(check_space(u64::MAX / 2, dir.path()).is_err());
        assert!(check_space(1, dir.path()).is_ok());
        #[cfg(unix)]
        assert!(free_space(&dir.path().join("not/yet/made")).is_some());
    }

    #[test]
    fn visium_hd_space_check_uses_kept_size() {
        let dir = tempfile::tempdir().unwrap();
        let entry = crate::builtin()
            .into_iter()
            .find(|e| e.id == "visium-hd-10x")
            .expect("visium-hd-10x entry");
        let lock = crate::table::resolve_table(&entry).unwrap();
        let colon = lock
            .rows
            .iter()
            .find(|r| r.key == "Visium_HD_11mm_Human_Colon_Cancer_Fresh_Frozen/")
            .expect("colon run");
        assert!(colon.kept > 0 && colon.kept < colon.size);
        assert_eq!(colon.disk_size(), colon.kept);
        assert_eq!(bytes_needed(&[colon], dir.path()), colon.kept);

        // Free space between kept + 1 GB spare and the full download passes.
        let middle = colon.kept + (2 << 30);
        assert!(middle < colon.size);
        assert!(check_space_against(colon.disk_size(), Some(middle), dir.path()).is_ok());

        // Free space below kept + 1 GB spare is refused before downloading.
        let tight = colon.kept;
        let err = check_space_against(colon.disk_size(), Some(tight), dir.path()).unwrap_err();
        assert!(err.contains("not enough space"), "{err}");
    }

    #[test]
    fn urls() {
        assert_eq!(
            https("s3://camelyon-dataset/CAMELYON16/a b.tif").unwrap(),
            "https://camelyon-dataset.s3.amazonaws.com/CAMELYON16/a%20b.tif"
        );
        assert!(https("/tmp/x").is_err());
    }
}
