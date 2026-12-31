//! Where a slide's bytes come from.
//!
//! The TIFF reader under [`crate::OmeTiffSlide`] reads through a
//! [`ByteSource`]: positioned reads of a known-length blob. A local file is
//! one ([`FileSource`]); a slide on S3, Google Cloud Storage or plain HTTPS is
//! another ([`crate::stream::HttpSource`]), which turns reads into HTTP range
//! requests and keeps a block cache on disk. The readers above do not know
//! the difference.

use std::fs::File;
#[cfg(not(unix))]
use std::io::{Read, Seek, SeekFrom};
#[cfg(unix)]
use std::os::unix::fs::FileExt;
use std::path::Path;
use std::sync::Arc;
#[cfg(not(unix))]
use std::sync::Mutex;

use patina_types::{PatinaError, Result};

/// Positioned reads of a blob of known length. Implementations must be
/// safe to call from many threads at once.
pub trait ByteSource: Send + Sync {
    /// Length in bytes.
    fn len(&self) -> u64;

    /// True for an empty blob.
    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Read exactly `len` bytes at `offset`. A read past the end is an
    /// error, never a short read.
    fn read_at(&self, offset: u64, len: usize) -> Result<Vec<u8>>;

    /// Fetch these `(offset, len)` ranges now, neighbours in one request,
    /// because reads of them follow. Only a hint: a range that cannot be
    /// fetched is left for its read to report. Nothing to do for a source
    /// that answers small reads quickly.
    fn fetch_ahead(&self, _ranges: &[(u64, u64)]) {}

    /// This is one of `files` files of a slide, which share the memory a
    /// slide's blocks may take.
    fn one_of(&self, _files: usize) {}

    /// The name to show for the slide: the file name, or the last part of
    /// a URL's path.
    fn name(&self) -> &str;

    /// Where the bytes come from: a path or a URL. For messages.
    fn location(&self) -> &str;

    /// A file kept beside this source's cached blocks, for what a reader
    /// works out once per file (a DICOM frame table). `None` when the
    /// source has no cache folder.
    fn side_path(&self, _name: &str) -> Option<std::path::PathBuf> {
        None
    }

    /// The file called `name` in the same folder: a slide's other files,
    /// where a format spreads it over several. `name` is a bare file name.
    fn sibling(&self, name: &str) -> Result<Arc<dyn ByteSource>> {
        Err(PatinaError::Unsupported(format!(
            "{}: {name}, beside it, can't be read from here",
            self.location()
        )))
    }
}

/// A local file.
pub struct FileSource {
    #[cfg(unix)]
    file: File,
    #[cfg(not(unix))]
    file: Mutex<File>,
    len: u64,
    name: String,
    location: String,
}

impl FileSource {
    pub fn open(path: &Path) -> Result<Self> {
        let file = File::open(path)?;
        let len = file.metadata()?.len();
        Ok(Self {
            #[cfg(unix)]
            file,
            #[cfg(not(unix))]
            file: Mutex::new(file),
            len,
            name: path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            location: path.display().to_string(),
        })
    }
}

impl ByteSource for FileSource {
    fn len(&self) -> u64 {
        self.len
    }

    fn read_at(&self, offset: u64, len: usize) -> Result<Vec<u8>> {
        check_range(self.len, offset, len)?;
        let mut buf = vec![0u8; len];
        #[cfg(unix)]
        self.file.read_exact_at(&mut buf, offset)?;
        #[cfg(not(unix))]
        {
            let mut f = self
                .file
                .lock()
                .map_err(|_| PatinaError::Backend("file lock poisoned".into()))?;
            f.seek(SeekFrom::Start(offset))?;
            f.read_exact(&mut buf)?;
        }
        Ok(buf)
    }

    fn name(&self) -> &str {
        &self.name
    }

    fn location(&self) -> &str {
        &self.location
    }

    fn sibling(&self, name: &str) -> Result<Arc<dyn ByteSource>> {
        let path = Path::new(&self.location).with_file_name(name);
        Ok(Arc::new(FileSource::open(&path)?))
    }
}

/// Bytes held in memory; for tests and small files.
pub struct MemorySource {
    data: Vec<u8>,
    name: String,
}

impl MemorySource {
    pub fn new(name: impl Into<String>, data: Vec<u8>) -> Self {
        Self {
            data,
            name: name.into(),
        }
    }
}

impl ByteSource for MemorySource {
    fn len(&self) -> u64 {
        self.data.len() as u64
    }

    fn read_at(&self, offset: u64, len: usize) -> Result<Vec<u8>> {
        check_range(self.len(), offset, len)?;
        let o = offset as usize;
        Ok(self.data[o..o + len].to_vec())
    }

    fn name(&self) -> &str {
        &self.name
    }

    fn location(&self) -> &str {
        &self.name
    }
}

/// The address of the file called `name` in the same folder as `url`.
pub(crate) fn sibling_url(url: &str, name: &str) -> Result<String> {
    let plain = !name.contains(['/', '\\', '?', '#', '%']) && !url.contains(['?', '#']);
    match url.rsplit_once('/') {
        Some((folder, _)) if plain => Ok(format!("{folder}/{name}")),
        _ => Err(PatinaError::Unsupported(format!(
            "{url}: {name}, beside it, has no address of its own"
        ))),
    }
}

pub(crate) fn check_range(total: u64, offset: u64, len: usize) -> Result<()> {
    if offset.saturating_add(len as u64) > total {
        return Err(PatinaError::Backend(format!(
            "read of {len} bytes at {offset} is past the end ({total} bytes)"
        )));
    }
    Ok(())
}
