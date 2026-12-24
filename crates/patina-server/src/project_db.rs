//! Projects' contents in SQLite: a file a project, in `projects/` in the
//! data folder.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use patina_core::{ProjectStore, Result};
use patina_project::LocalStore;

use crate::auth;
use crate::records::{NewProject, ProjectContents};
use crate::sync::Locked;

pub struct SqliteProjects {
    /// The data folder.
    dir: PathBuf,
    /// The files open now, by their path in the data folder.
    open: Mutex<HashMap<String, LocalStore>>,
}

impl SqliteProjects {
    pub fn new(dir: &Path) -> Result<Self> {
        std::fs::create_dir_all(dir.join("projects"))?;
        Ok(Self {
            dir: dir.to_owned(),
            open: Mutex::default(),
        })
    }
}

#[async_trait::async_trait]
impl ProjectContents for SqliteProjects {
    async fn create(
        &self,
        id: Option<&str>,
        name: &str,
        description: &str,
        by: &str,
    ) -> Result<NewProject> {
        let place = format!(
            "projects/{}.{}",
            auth::new_token()?.replace(['-', '_'], "x"),
            patina_project::EXTENSION
        );
        let path = self.dir.join(&place);
        let store = match id {
            Some(id) => LocalStore::create_with_id(path, name, by, id)?,
            None => LocalStore::create(path, name, by)?,
        };
        let id = store.id().to_owned();
        if !description.is_empty() {
            store
                .update_project(&id, None, Some(description.to_owned()))
                .await?;
        }
        Ok(NewProject { id, place })
    }

    async fn open(&self, place: &str, by: &str) -> Result<Arc<dyn ProjectStore>> {
        let mut open = self.open.locked();
        if let Some(s) = open.get(place) {
            return Ok(Arc::new(s.acting_as(by)));
        }
        let store = LocalStore::open(self.dir.join(place), by)?;
        let mine = store.acting_as(by);
        open.insert(place.to_owned(), store);
        Ok(Arc::new(mine))
    }

    async fn trash(&self, place: &str) -> Result<()> {
        self.open.locked().remove(place);
        let trash = self.dir.join("trash");
        std::fs::create_dir_all(&trash)?;
        let from = self.dir.join(place);
        if let Some(name) = from.file_name() {
            std::fs::rename(&from, trash.join(name))?;
        }
        Ok(())
    }
}
