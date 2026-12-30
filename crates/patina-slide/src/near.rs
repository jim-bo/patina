//! Slides of a storage location, read from nearer by.
//!
//! A location on an object store can name folders of this computer that hold
//! the same files (`copies`), and one where slides may be kept while they are
//! worked on (`keep_in`):
//!
//! ```toml
//! [[storage]]
//! name        = "archive"
//! kind        = "s3"
//! # ...
//! copies      = ["/mnt/mirror/archive"]
//! keep_in     = "/scratch/patina"
//! keep_gb     = 500
//! keep_allows = ["deidentified"]
//! ```
//!
//! [`find`] says where a slide is nearest. [`bring`] copies it into the
//! `keep_in` folder: whole, in several requests at a time, and in place under
//! its name only when it is complete. The slides used longest ago make room.
//!
//! Only formats that are one file are copied. This module does not ask
//! whether data may be copied; whoever calls [`bring`] does, first.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use patina_types::{PatinaError, Result};
use sha2::{Digest, Sha256};

use crate::locations::{self, Kind, Resolved};
use crate::stream::{Fetcher, HttpFetcher, cache_key};

/// Bytes per request, and requests at once.
const PART: u64 = 8 << 20;
const AT_ONCE: usize = 8;

/// A slide used this recently is not removed to make room: something may be
/// reading it.
const IN_USE: Duration = Duration::from_secs(24 * 3600);

/// Slides that are one file, so that a copy of it is all of the slide.
const ONE_FILE: [&str; 8] = ["svs", "tif", "tiff", "btf", "ndpi", "scn", "bif", "qptiff"];

/// In each folder of `keep_in` that this module made: the slide's address,
/// size and SHA-256. Its time is when the slide was last used.
const NOTE: &str = "patina-copy.txt";

fn err(msg: impl Into<String>) -> PatinaError {
    PatinaError::Backend(format!("nearer copy: {}", msg.into()))
}

/// Where a location's slides may be kept on this computer.
#[derive(Debug, Clone, PartialEq)]
pub struct Keep {
    pub folder: PathBuf,
    pub max_bytes: u64,
    /// The data classes that may be kept there, and `sensitive`.
    pub allows: Vec<String>,
}

/// Where a slide is nearest.
#[derive(Debug, Clone, PartialEq)]
pub enum Nearest {
    /// Where its address says: on this computer or a shared folder, or
    /// somewhere it can only be streamed from.
    There,
    /// In a folder that holds the same files.
    Copy(PathBuf),
    /// Kept here by [`bring`].
    Kept(PathBuf),
    /// Far, and [`bring`] can copy it.
    Far { bytes: u64, keep: Keep },
}

/// A slide that was copied.
#[derive(Debug, Clone, PartialEq)]
pub struct Brought {
    pub path: PathBuf,
    pub bytes: u64,
    pub sha256: String,
    /// The addresses of slides removed to make room.
    pub removed: Vec<String>,
}

/// The object a `loc://` address names, if it is one file on a store.
fn object(url: &str) -> Result<Option<HttpFetcher>> {
    let ext = url.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    if !locations::is_location_url(url) || !ONE_FILE.contains(&ext.as_str()) {
        return Ok(None);
    }
    Ok(match locations::resolve(url)? {
        Resolved::File(_) => None,
        Resolved::Object { url, signer } => Some(HttpFetcher::new(&url).signed(signer)),
    })
}

/// Where the slide at `url` is nearest.
pub fn find(url: &str) -> Result<Nearest> {
    let Some(loc) = locations::location_of(url) else {
        return Ok(Nearest::There);
    };
    if !matches!(loc.kind, Kind::S3 { .. }) || (loc.copies.is_empty() && loc.keep.is_none()) {
        return Ok(Nearest::There);
    }
    match object(url)? {
        Some(far) => find_with(url, &far, &loc.copies, loc.keep.as_ref()),
        None => Ok(Nearest::There),
    }
}

fn find_with(
    url: &str,
    far: &dyn Fetcher,
    copies: &[PathBuf],
    keep: Option<&Keep>,
) -> Result<Nearest> {
    let (bytes, etag) = far.head()?;
    let whole = |p: &Path| fs::metadata(p).is_ok_and(|m| m.is_file() && m.len() == bytes);
    // `loc://` addresses can't climb out: `resolve` checked.
    let path = url.splitn(4, '/').nth(3).unwrap_or("");
    for folder in copies {
        let p = folder.join(path);
        if whole(&p) {
            return Ok(Nearest::Copy(p));
        }
    }
    let Some(keep) = keep else {
        return Ok(Nearest::There);
    };
    let folder = keep.folder.join(cache_key(url, bytes, etag.as_deref()));
    let p = folder.join(file_name(url));
    if whole(&p) && folder.join(NOTE).exists() {
        touch(&folder);
        return Ok(Nearest::Kept(p));
    }
    Ok(Nearest::Far {
        bytes,
        keep: keep.clone(),
    })
}

fn file_name(url: &str) -> &str {
    url.rsplit('/').next().unwrap_or(url)
}

/// Copy the slide at `url` into the folder of its location, telling
/// `progress` the bytes so far; it returns false to stop.
pub fn bring(url: &str, keep: &Keep, progress: &dyn Fn(u64) -> bool) -> Result<Brought> {
    let far = object(url)?.ok_or_else(|| err(format!("{url} is not one file on a store")))?;
    bring_with(url, &far, keep, progress)
}

fn bring_with(
    url: &str,
    far: &dyn Fetcher,
    keep: &Keep,
    progress: &dyn Fn(u64) -> bool,
) -> Result<Brought> {
    let io = |what: &str, e: std::io::Error| err(format!("{what}: {e}"));
    let (bytes, etag) = far.head()?;
    private_dir(&keep.folder, true).map_err(|e| io("make the folder", e))?;
    clear_parts(&keep.folder);
    let removed = make_room(keep, bytes)?;

    // Beside its place, so that putting it there is one step.
    let part = Part::new(&keep.folder).map_err(|e| io("make the folder", e))?;
    let file = part.0.join(file_name(url));
    let mut out = fs::File::create(&file).map_err(|e| io("write", e))?;
    let mut hash = Sha256::new();
    let mut at = 0;
    while at < bytes {
        let starts: Vec<u64> = (0..AT_ONCE as u64)
            .map(|i| at + i * PART)
            .filter(|s| *s < bytes)
            .collect();
        let parts: Vec<Result<Vec<u8>>> = std::thread::scope(|s| {
            let running: Vec<_> = starts
                .iter()
                .map(|&start| s.spawn(move || far.range(start, (start + PART).min(bytes))))
                .collect();
            let ended = running.into_iter().map(|t| t.join());
            ended
                .map(|r| r.unwrap_or_else(|_| Err(err("a request crashed"))))
                .collect()
        });
        for p in parts {
            let p = p?;
            hash.update(&p);
            out.write_all(&p).map_err(|e| io("write", e))?;
            at += p.len() as u64;
        }
        if !progress(at) {
            return Err(err("stopped"));
        }
    }
    out.sync_all().map_err(|e| io("write", e))?;
    drop(out);
    let sha256: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    let note = format!("{url}\n{bytes}\n{sha256}\n");
    fs::write(part.0.join(NOTE), note).map_err(|e| io("write", e))?;

    let folder = keep.folder.join(cache_key(url, bytes, etag.as_deref()));
    if let Err(e) = fs::rename(&part.0, &folder) {
        // Another job may have brought the same slide meanwhile.
        if !folder.join(NOTE).exists() {
            return Err(io("put it in place", e));
        }
    }
    Ok(Brought {
        path: folder.join(file_name(url)),
        bytes,
        sha256,
        removed,
    })
}

/// The start of the name of a folder with a copy that is being made.
const PART_NAME: &str = ".patina-part-";

/// A folder for a copy that is being made. What is left in it goes away.
struct Part(PathBuf);

impl Part {
    fn new(parent: &Path) -> std::io::Result<Self> {
        let since = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
        let (me, at) = (std::process::id(), since.unwrap_or_default().as_nanos());
        let p = parent.join(format!("{PART_NAME}{me}-{at}"));
        // Another computer that shares the folder may have the same name.
        private_dir(&p, false)?;
        Ok(Self(p))
    }
}

impl Drop for Part {
    fn drop(&mut self) {
        // Gone already when it was put in its place.
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Remove copies that were never finished, because the computer stopped.
fn clear_parts(folder: &Path) {
    for e in fs::read_dir(folder).into_iter().flatten().flatten() {
        let old = || {
            let changed = e.metadata().and_then(|m| m.modified()).ok()?;
            SystemTime::now().duration_since(changed).ok()
        };
        if e.file_name().to_string_lossy().starts_with(PART_NAME)
            && old().is_some_and(|d| d > IN_USE)
        {
            let _ = fs::remove_dir_all(e.path());
        }
    }
}

/// Make a folder, and those it is in, that nobody else on the computer reads:
/// slides may be patient data. One that is there already stays as it is.
pub fn private_dir(p: &Path, parents: bool) -> std::io::Result<()> {
    let mut b = fs::DirBuilder::new();
    b.recursive(parents);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    b.create(p)
}

fn touch(folder: &Path) {
    let now = fs::File::options().append(true).open(folder.join(NOTE));
    // At worst it is removed a little early.
    let _ = now.and_then(|f| f.set_modified(SystemTime::now()));
}

struct Kept {
    folder: PathBuf,
    url: String,
    bytes: u64,
    used: SystemTime,
}

/// What this module put into a folder.
fn kept_in(folder: &Path) -> Vec<Kept> {
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    entries
        .filter_map(|e| {
            let folder = e.path();
            let name = e.file_name();
            if name.to_string_lossy().starts_with('.') {
                return None;
            }
            let text = fs::read_to_string(folder.join(NOTE)).ok()?;
            let used = fs::metadata(folder.join(NOTE)).ok()?.modified().ok()?;
            let mut lines = text.lines();
            Some(Kept {
                url: lines.next()?.to_owned(),
                bytes: lines.next()?.parse().ok()?,
                used,
                folder,
            })
        })
        .collect()
}

/// Remove the slides used longest ago until `bytes` more fit.
fn make_room(keep: &Keep, bytes: u64) -> Result<Vec<String>> {
    let mut kept = kept_in(&keep.folder);
    let mut used: u64 = kept.iter().map(|k| k.bytes).sum();
    kept.sort_by_key(|k| k.used);
    let now = SystemTime::now();
    let old = |k: &Kept| now.duration_since(k.used).is_ok_and(|d| d > IN_USE);
    let free: u64 = kept.iter().filter(|k| old(k)).map(|k| k.bytes).sum();
    // Nothing is removed when it would not help.
    if used - free + bytes > keep.max_bytes {
        return Err(err(format!(
            "no room for {} MB in {}",
            bytes >> 20,
            keep.folder.display()
        )));
    }
    let mut removed = Vec::new();
    for k in kept.into_iter().filter(|k| old(k)) {
        if used + bytes <= keep.max_bytes {
            break;
        }
        fs::remove_dir_all(&k.folder)
            .map_err(|e| err(format!("remove {}: {e}", k.folder.display())))?;
        used -= k.bytes;
        removed.push(k.url);
    }
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Far(Vec<u8>);

    impl Fetcher for Far {
        fn head(&self) -> Result<(u64, Option<String>)> {
            Ok((self.0.len() as u64, Some("v1".into())))
        }
        fn range(&self, start: u64, end: u64) -> Result<Vec<u8>> {
            Ok(self.0[start as usize..end as usize].to_vec())
        }
    }

    fn slide(n: usize, salt: u8) -> Far {
        Far((0..n).map(|i| (i / 7) as u8 ^ salt).collect())
    }

    fn keep(folder: &Path, max_bytes: u64) -> Keep {
        Keep {
            folder: folder.to_path_buf(),
            max_bytes,
            allows: vec![],
        }
    }

    const URL: &str = "loc://archive/case 1/a.svs";

    #[test]
    fn a_slide_is_copied_whole_and_found_again() {
        let d = tempfile::tempdir().unwrap();
        let k = keep(d.path(), 100 << 20);
        // More than one round of requests, and a last part that is not full.
        let far = slide((PART as usize) * 9 + 5, 0);
        let first = find_with(URL, &far, &[], Some(&k)).unwrap();
        assert!(matches!(first, Nearest::Far { bytes, .. } if bytes == PART * 9 + 5));
        let b = bring_with(URL, &far, &k, &|_| true).unwrap();
        assert!(fs::read(&b.path).unwrap() == far.0);
        let sha: String = Sha256::digest(&far.0)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        assert_eq!(b.sha256, sha);
        assert_eq!(b.path.file_name().unwrap(), "a.svs");
        let again = find_with(URL, &far, &[], Some(&k)).unwrap();
        assert_eq!(again, Nearest::Kept(b.path));
        // The slide changed at the source: the copy is of another one.
        let other = find_with(URL, &slide(10, 1), &[], Some(&k)).unwrap();
        assert!(matches!(other, Nearest::Far { bytes: 10, .. }));
    }

    #[test]
    fn a_folder_with_the_same_files_comes_first() {
        let d = tempfile::tempdir().unwrap();
        let far = slide(1000, 0);
        let copies = [d.path().to_path_buf()];
        let p = d.path().join("case 1/a.svs");
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, &far.0[..999]).unwrap();
        let cut = find_with(URL, &far, &copies, None).unwrap();
        assert_eq!(cut, Nearest::There, "half a copy");
        fs::write(&p, &far.0).unwrap();
        let found = find_with(URL, &far, &copies, None).unwrap();
        assert_eq!(found, Nearest::Copy(p));
    }

    #[test]
    fn stopping_leaves_nothing_and_old_slides_make_room() {
        let d = tempfile::tempdir().unwrap();
        let k = keep(d.path(), 2500);
        let far = slide(1000, 0);
        assert!(bring_with(URL, &far, &k, &|_| false).is_err());
        assert_eq!(fs::read_dir(d.path()).unwrap().count(), 0);

        // Someone else's file is never counted or removed.
        fs::write(d.path().join("notes.txt"), [0; 5000]).unwrap();
        let bring = |name: &str| bring_with(&format!("loc://archive/{name}"), &far, &k, &|_| true);
        let a = bring("a.svs").unwrap();
        bring("b.svs").unwrap();
        // Both may be in use.
        assert!(bring("c.svs").unwrap_err().to_string().contains("no room"));
        let note = a.path.with_file_name(NOTE);
        let long_ago = SystemTime::now() - IN_USE * 2;
        let f = fs::File::options().append(true).open(note).unwrap();
        f.set_modified(long_ago).unwrap();
        let c = bring("c.svs").unwrap();
        assert_eq!(c.removed, ["loc://archive/a.svs"]);
        assert!(!a.path.exists());
        assert!(d.path().join("notes.txt").exists());
    }
}
