//! Which database a server keeps its records in (`[database]` in the
//! settings file).
//!
//! Without the section that is SQLite, in the data folder. The other choice
//! is documents ([`crate::docs`]) in Firestore or MongoDB, with the large
//! pieces in a Cloud Storage bucket or a folder.

use std::path::Path;
use std::sync::Arc;

use patina_core::{PatinaError, Result};
use serde::Deserialize;

use crate::access_log::{AccessLog, AccessLogConfig};
use crate::db::Db;
use crate::docs::{Bucket, Docs, Folder, Projects};
use crate::job_db::SqliteJobs;
use crate::project_db::SqliteProjects;
use crate::records::{JobRecords, ProjectContents};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Backend {
    /// Files in the data folder.
    #[default]
    Sqlite,
    /// Firestore, in its MongoDB-compatible form.
    Firestore,
    Mongodb,
}

/// `[database]`.
#[derive(Clone, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct DatabaseConfig {
    pub backend: Backend,
    /// The database's address, `mongodb://...`.
    pub address: Option<String>,
    /// The environment variable that holds the address, for one with a
    /// password in it.
    pub address_env: Option<String>,
    /// The database's name (default `patina`). Firestore's is the id it was
    /// made with.
    pub name: Option<String>,
    /// Where large pieces go: `gs://BUCKET/FOLDER`, or a folder.
    pub files: Option<String>,
}

/// Without the address, which may hold a password.
impl std::fmt::Debug for DatabaseConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DatabaseConfig")
            .field("backend", &self.backend)
            .field("address", &self.address.as_ref().map(|_| "..."))
            .field("address_env", &self.address_env)
            .field("name", &self.name)
            .field("files", &self.files)
            .finish()
    }
}

/// The four parts a server keeps: the records, the projects' contents, the
/// job list and the access log.
pub struct Stores(Kind);

enum Kind {
    Sqlite(std::path::PathBuf),
    Docs(Docs),
}

fn wrong(what: impl std::fmt::Display) -> PatinaError {
    PatinaError::Backend(format!("[database] {what}"))
}

impl DatabaseConfig {
    /// Open what the settings say, for a server with the data folder `dir`.
    pub fn open(&self, dir: &Path) -> Result<Stores> {
        if self.backend == Backend::Sqlite {
            let set = [&self.address, &self.address_env, &self.name, &self.files];
            if set.iter().any(|s| s.is_some()) {
                return Err(wrong(
                    "address, address_env, name and files are only for backend = \"firestore\" or \"mongodb\"",
                ));
            }
            return Ok(Stores::sqlite(dir));
        }
        let address = match (&self.address, &self.address_env) {
            (Some(a), None) => a.clone(),
            (None, Some(env)) => {
                std::env::var(env).map_err(|_| wrong(format!("address_env: {env} is not set")))?
            }
            _ => return Err(wrong("needs either address or address_env")),
        };
        let name = self.name.as_deref().unwrap_or("patina");
        // Said outright, because the data folder of a server in the cloud is
        // gone when it stops.
        let files = self.files.as_deref().ok_or_else(|| {
            wrong("needs files, where large pieces go: gs://BUCKET/FOLDER, or a folder")
        })?;
        if files.starts_with("gs://") {
            documents(&address, name, Bucket::open(files)?)
        } else if files.contains("://") {
            Err(wrong(format!(
                "files: {files:?} is not gs://... or a folder"
            )))
        } else {
            documents(&address, name, Folder::new(&dir.join(files)))
        }
    }
}

#[cfg(feature = "firestore")]
fn documents(
    address: &str,
    name: &str,
    files: impl crate::docs::Files + 'static,
) -> Result<Stores> {
    let db = crate::sync::wait(crate::docs::mongo::Mongo::open(address, name))?;
    Ok(Stores::documents(Docs::new(db, files)))
}

#[cfg(not(feature = "firestore"))]
fn documents(_: &str, _: &str, _: impl crate::docs::Files + 'static) -> Result<Stores> {
    Err(wrong(
        "this Patina was built without Firestore and MongoDB (cargo feature firestore)",
    ))
}

impl Stores {
    /// SQLite files in `dir`.
    pub fn sqlite(dir: &Path) -> Self {
        Self(Kind::Sqlite(dir.to_owned()))
    }

    pub fn documents(docs: Docs) -> Self {
        Self(Kind::Docs(docs))
    }

    pub fn db(&self) -> Result<Db> {
        match &self.0 {
            Kind::Sqlite(dir) => Db::open(dir),
            Kind::Docs(d) => Ok(Db::new(d.clone())),
        }
    }

    pub fn contents(&self) -> Result<Arc<dyn ProjectContents>> {
        Ok(match &self.0 {
            Kind::Sqlite(dir) => Arc::new(SqliteProjects::new(dir)?),
            Kind::Docs(d) => Arc::new(Projects::new(d.clone())),
        })
    }

    pub fn jobs(&self) -> Result<Arc<dyn JobRecords>> {
        Ok(match &self.0 {
            Kind::Sqlite(dir) => Arc::new(SqliteJobs::open(&dir.join("jobs.db"))?),
            Kind::Docs(d) => Arc::new(d.clone()),
        })
    }

    pub fn access_log(&self, config: &AccessLogConfig) -> Result<AccessLog> {
        match &self.0 {
            Kind::Sqlite(dir) => AccessLog::open(dir, config),
            Kind::Docs(d) => Ok(AccessLog::new(d.clone(), config)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(toml: &str) -> String {
        let dir = tempfile::tempdir().unwrap();
        let c: DatabaseConfig = toml::from_str(toml).unwrap();
        c.open(dir.path())
            .err()
            .map_or_else(String::new, |e| e.to_string())
    }

    #[test]
    fn settings_that_do_not_fit_are_refused() {
        assert_eq!(said(""), "");
        assert_eq!(said("backend = 'sqlite'"), "");
        assert!(said("files = 'gs://b'").contains("only for"));
        assert!(said("backend = 'firestore'").contains("either address"));
        let to = "backend = 'mongodb'\naddress = 'mongodb://127.0.0.1:1/'";
        assert!(said(to).contains("needs files"), "{}", said(to));
        let s3 = format!("{to}\nfiles = 's3://b'");
        assert!(said(&s3).contains("s3://b"), "{}", said(&s3));
        let env = "backend = 'mongodb'\naddress_env = 'PATINA_NOT_SET'";
        assert!(said(env).contains("PATINA_NOT_SET is not set"));
    }

    #[test]
    fn an_address_is_never_printed() {
        let c = DatabaseConfig {
            address: Some("mongodb://u:secret@h/".into()),
            ..DatabaseConfig::default()
        };
        assert!(!format!("{c:?}").contains("secret"));
    }
}
