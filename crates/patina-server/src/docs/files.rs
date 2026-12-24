//! Where the pieces too large for a document go.

use std::path::{Path, PathBuf};

use async_trait::async_trait;
use patina_core::Result;

/// Files by name. A name is one Patina made: letters, digits, `-`, `_` and
/// `/`. A file is written once under a name of its own and never changed, so
/// a reader sees all of it or none.
#[async_trait]
pub trait Files: Send + Sync {
    async fn put(&self, name: &str, bytes: Vec<u8>) -> Result<()>;

    async fn get(&self, name: &str) -> Result<Option<Vec<u8>>>;

    /// Deleting one that is not there is no error.
    async fn delete(&self, name: &str) -> Result<()>;
}

/// Files in a folder on this machine.
pub struct Folder {
    dir: PathBuf,
}

impl Folder {
    pub fn new(dir: &Path) -> Self {
        Self {
            dir: dir.to_owned(),
        }
    }
}

fn missing<T>(e: std::io::Error, none: T) -> Result<T> {
    if e.kind() == std::io::ErrorKind::NotFound {
        return Ok(none);
    }
    Err(e.into())
}

#[async_trait]
impl Files for Folder {
    async fn put(&self, name: &str, bytes: Vec<u8>) -> Result<()> {
        let path = self.dir.join(name);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        // Whole or not at all, also when the server stops while writing.
        let part = path.with_extension("part");
        std::fs::write(&part, bytes)?;
        std::fs::rename(&part, &path)?;
        Ok(())
    }

    async fn get(&self, name: &str) -> Result<Option<Vec<u8>>> {
        match std::fs::read(self.dir.join(name)) {
            Ok(b) => Ok(Some(b)),
            Err(e) => missing(e, None),
        }
    }

    async fn delete(&self, name: &str) -> Result<()> {
        std::fs::remove_file(self.dir.join(name)).or_else(|e| missing(e, ()))
    }
}
