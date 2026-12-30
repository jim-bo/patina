//! Local copies of slides that are known by a URL.
//!
//! A project slide from a public dataset is its publisher's URL
//! (`s3://…`), and everything about it (annotations, detections, links,
//! cached tiles) hangs on that. When somebody keeps a copy of the dataset
//! on a disk, the URL stays and only the place its bytes come from
//! changes: whoever keeps the copies [`register`]s a [`LocalCopies`], and
//! [`crate::open_url`] asks it before going to the network.
//!
//! A copy is byte for byte the published file, read by the same reader as
//! the stream, so the slide's size, levels and pixels cannot change. A
//! slide that is open while its copy lands moves over to it, and one whose
//! copy goes away (a drive unplugged) goes back to streaming
//! ([`CopySource`]).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock, Weak};
use std::time::{Duration, Instant};

use patina_types::{PatinaError, Result};

use crate::source::{ByteSource, FileSource};
use crate::stream::HttpSource;

/// Says where the local copy of a URL is.
pub trait LocalCopies: Send + Sync {
    /// The finished copy of `url`: a file, or for a URL ending in `/` (a
    /// DICOM series) a folder. `None` when there is none or it is not all
    /// there yet. Called when a slide opens, never per tile.
    fn find(&self, url: &str) -> Option<PathBuf>;
}

static KEEPERS: RwLock<Vec<Weak<dyn LocalCopies>>> = RwLock::new(Vec::new());

/// Ask `keeper` for local copies from now on, for as long as it lives.
pub fn register(keeper: &Arc<dyn LocalCopies>) {
    if let Ok(mut k) = KEEPERS.write() {
        k.retain(|w| w.strong_count() > 0);
        k.push(Arc::downgrade(keeper));
    }
}

/// The finished local copy of `url`, if somebody keeps one.
pub fn find(url: &str) -> Option<PathBuf> {
    // Collected first, so a keeper is never called with the list locked.
    let keepers: Vec<Arc<dyn LocalCopies>> = KEEPERS
        .read()
        .map(|k| k.iter().filter_map(Weak::upgrade).collect())
        .unwrap_or_default();
    keepers.iter().find_map(|k| k.find(url))
}

/// How often a streaming slide looks whether its copy has landed.
const LOOK_EVERY: Duration = Duration::from_secs(20);

/// The bytes behind a URL: its local copy when there is one, otherwise the
/// network, changing over as copies land and go away.
pub struct CopySource {
    url: String,
    name: String,
    len: u64,
    local: RwLock<Option<Arc<FileSource>>>,
    /// Opened at once when there is no copy, else when a copy fails.
    http: OnceLock<HttpSource>,
    opening: Mutex<()>,
    looked: Mutex<Instant>,
    /// How many files the slide has.
    files: AtomicUsize,
}

impl CopySource {
    /// Open `url`, from its copy if there is one. Nothing is asked of the
    /// network then, so a copied slide opens offline.
    pub fn open(url: &str) -> Result<Self> {
        let copy = find(url).filter(|p| p.is_file());
        Self::open_with(url, copy.as_deref())
    }

    /// [`Self::open`] with the copy already found, or none.
    pub(crate) fn open_with(url: &str, copy: Option<&Path>) -> Result<Self> {
        let http = OnceLock::new();
        let local = copy.and_then(|p| FileSource::open(p).ok()).map(Arc::new);
        let (name, len) = match &local {
            Some(f) => (f.name().to_owned(), f.len()),
            None => {
                let h = HttpSource::open(url)?;
                let is = (h.name().to_owned(), h.len());
                let _ = http.set(h);
                is
            }
        };
        Ok(Self {
            url: url.to_owned(),
            name,
            len,
            local: RwLock::new(local),
            http,
            opening: Mutex::new(()),
            looked: Mutex::new(Instant::now()),
            files: AtomicUsize::new(1),
        })
    }

    /// True while the bytes come from a local copy.
    pub fn is_local(&self) -> bool {
        self.local.read().is_ok_and(|l| l.is_some())
    }

    fn http(&self) -> Result<&HttpSource> {
        if let Some(h) = self.http.get() {
            return Ok(h);
        }
        let _one = self
            .opening
            .lock()
            .map_err(|_| PatinaError::Backend("stream lock poisoned".into()))?;
        if let Some(h) = self.http.get() {
            return Ok(h);
        }
        let h = HttpSource::open(&self.url)?;
        if h.len() != self.len {
            return Err(PatinaError::Backend(format!(
                "{}: the file changed at the source since it was copied ({} bytes, the copy had {})",
                self.url,
                h.len(),
                self.len
            )));
        }
        h.one_of(self.files.load(Ordering::Relaxed));
        Ok(self.http.get_or_init(|| h))
    }

    /// Now and then, look whether the copy has landed.
    fn look(&self) {
        {
            // Another thread is looking: carry on with what there is.
            let Ok(mut at) = self.looked.try_lock() else {
                return;
            };
            if at.elapsed() < LOOK_EVERY {
                return;
            }
            *at = Instant::now();
        }
        self.look_now();
    }

    fn look_now(&self) {
        if let Some(f) = find(&self.url)
            .and_then(|p| FileSource::open(&p).ok())
            .filter(|f| f.len() == self.len)
            && let Ok(mut l) = self.local.write()
        {
            *l = Some(Arc::new(f));
        }
    }
}

impl ByteSource for CopySource {
    fn len(&self) -> u64 {
        self.len
    }

    fn read_at(&self, offset: u64, len: usize) -> Result<Vec<u8>> {
        crate::source::check_range(self.len, offset, len)?;
        let mut local = self.local.read().ok().and_then(|l| l.clone());
        if local.is_none() {
            self.look();
            local = self.local.read().ok().and_then(|l| l.clone());
        }
        if let Some(f) = local {
            match f.read_at(offset, len) {
                Ok(b) => return Ok(b),
                Err(_) => {
                    // The drive went away: stream until it is back.
                    if let Ok(mut l) = self.local.write() {
                        *l = None;
                    }
                }
            }
        }
        self.http()?.read_at(offset, len)
    }

    fn fetch_ahead(&self, ranges: &[(u64, u64)]) {
        if self.local.read().is_ok_and(|l| l.is_none())
            && let Ok(h) = self.http()
        {
            h.fetch_ahead(ranges);
        }
    }

    fn one_of(&self, files: usize) {
        self.files.store(files, Ordering::Relaxed);
        if let Some(h) = self.http.get() {
            h.one_of(files);
        }
    }

    fn name(&self) -> &str {
        &self.name
    }

    fn location(&self) -> &str {
        &self.url
    }

    fn side_path(&self, name: &str) -> Option<PathBuf> {
        self.http.get().and_then(|h| h.side_path(name))
    }

    fn sibling(&self, name: &str) -> Result<Arc<dyn ByteSource>> {
        let url = crate::source::sibling_url(self.location(), name)?;
        Ok(Arc::new(CopySource::open(&url)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct One(String, Mutex<Option<PathBuf>>);

    impl LocalCopies for One {
        fn find(&self, url: &str) -> Option<PathBuf> {
            (url == self.0).then(|| self.1.lock().unwrap().clone())?
        }
    }

    #[test]
    fn a_copy_is_read_without_the_network_and_forgotten_with_its_keeper() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.svs");
        std::fs::write(&file, b"0123456789").unwrap();
        // A host that does not exist: only the copy can answer.
        let url = "https://nowhere.invalid/copies-test/a.svs";
        let keeper: Arc<dyn LocalCopies> =
            Arc::new(One(url.into(), Mutex::new(Some(file.clone()))));
        register(&keeper);
        let s = CopySource::open(url).unwrap();
        assert!(s.is_local());
        assert_eq!((s.len(), s.name(), s.location()), (10, "a.svs", url));
        assert_eq!(s.read_at(3, 4).unwrap(), b"3456");
        assert!(s.read_at(8, 4).is_err(), "past the end");
        drop(keeper);
        assert!(find(url).is_none());
    }

    /// An open slide moves to its copy when that lands, and streams again
    /// when the copy goes away.
    #[test]
    fn an_open_slide_changes_over() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/b.svs", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for c in listener.incoming() {
                let mut c = c.unwrap();
                let mut buf = [0u8; 4096];
                let _ = c.read(&mut buf);
                let _ = c.write_all(
                    b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-9/10\r\nContent-Length: 10\r\nConnection: close\r\n\r\nstreamed!!",
                );
            }
        });
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("b.svs");
        std::fs::write(&file, b"from disk!").unwrap();
        let one = Arc::new(One(url.clone(), Mutex::new(None)));
        let keeper: Arc<dyn LocalCopies> = one.clone();
        register(&keeper);
        let s = CopySource::open(&url).unwrap();
        assert!(!s.is_local());
        assert_eq!(s.read_at(0, 10).unwrap(), b"streamed!!");
        *one.1.lock().unwrap() = Some(file.clone());
        s.look_now();
        assert!(s.is_local());
        assert_eq!(s.read_at(0, 10).unwrap(), b"from disk!");
        // The file is cut short under it, as when a drive goes.
        std::fs::write(&file, b"").unwrap();
        assert_eq!(s.read_at(0, 10).unwrap(), b"streamed!!");
        assert!(!s.is_local());
    }
}
