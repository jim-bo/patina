//! The [`ProjectStore`] trait: where projects, slides and annotations live.
//!
//! The desktop app sees every project through this trait. A local store (a
//! SQLite file per project, Phase 3) and a remote store (the optional Patina
//! server, Phase 5) drive the same project browser and tools, so connecting
//! to a server changes where data lives, not how the app feels.

use std::collections::BTreeMap;
use std::sync::Mutex;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::{MaybeSendSync, PatinaError, Result};

pub type ProjectId = String;
pub type SlideId = String;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectInfo {
    pub id: ProjectId,
    pub name: String,
}

/// A slide in a project. `uri` is a file path for local stores and a server
/// URL for remote ones.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlideRef {
    pub id: SlideId,
    pub name: String,
    pub uri: String,
}

/// A slide's annotations as a GeoJSON `FeatureCollection` in QuPath's
/// layout, plus the revision it was loaded at.
///
/// Saves name the revision they started from, so two editors never silently
/// overwrite each other: a stale save returns [`PatinaError::Conflict`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AnnotationSet {
    pub revision: u64,
    pub features: serde_json::Value,
}

impl AnnotationSet {
    /// An empty collection at revision 0.
    pub fn empty() -> Self {
        Self {
            revision: 0,
            features: serde_json::json!({ "type": "FeatureCollection", "features": [] }),
        }
    }
}

/// A place that keeps projects.
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
pub trait ProjectStore: MaybeSendSync {
    /// Shown in the project browser's source list, such as "This computer"
    /// or a server's name.
    fn display_name(&self) -> &str;

    async fn list_projects(&self) -> Result<Vec<ProjectInfo>>;

    async fn list_slides(&self, project: &ProjectId) -> Result<Vec<SlideRef>>;

    async fn load_annotations(&self, project: &ProjectId, slide: &SlideId)
    -> Result<AnnotationSet>;

    /// Save `features` over the stored annotations if they are still at
    /// `base_revision`, and return the new revision.
    async fn save_annotations(
        &self,
        project: &ProjectId,
        slide: &SlideId,
        features: serde_json::Value,
        base_revision: u64,
    ) -> Result<u64>;
}

#[derive(Default)]
struct MemoryProject {
    info: Option<ProjectInfo>,
    slides: Vec<SlideRef>,
    annotations: BTreeMap<SlideId, AnnotationSet>,
}

/// An in-memory [`ProjectStore`] for tests and for the viewer before local
/// projects land in Phase 3.
#[derive(Default)]
pub struct MemoryStore {
    projects: Mutex<BTreeMap<ProjectId, MemoryProject>>,
}

impl MemoryStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add_project(&self, id: &str, name: &str) {
        let mut projects = self.projects.lock().expect("store lock");
        projects.entry(id.to_owned()).or_default().info = Some(ProjectInfo {
            id: id.to_owned(),
            name: name.to_owned(),
        });
    }

    pub fn add_slide(&self, project: &str, slide: SlideRef) -> Result<()> {
        let mut projects = self.projects.lock().expect("store lock");
        let p = projects
            .get_mut(project)
            .ok_or_else(|| PatinaError::NotFound(format!("project {project}")))?;
        p.slides.push(slide);
        Ok(())
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl ProjectStore for MemoryStore {
    fn display_name(&self) -> &str {
        "This computer"
    }

    async fn list_projects(&self) -> Result<Vec<ProjectInfo>> {
        let projects = self.projects.lock().expect("store lock");
        Ok(projects.values().filter_map(|p| p.info.clone()).collect())
    }

    async fn list_slides(&self, project: &ProjectId) -> Result<Vec<SlideRef>> {
        let projects = self.projects.lock().expect("store lock");
        projects
            .get(project)
            .map(|p| p.slides.clone())
            .ok_or_else(|| PatinaError::NotFound(format!("project {project}")))
    }

    async fn load_annotations(
        &self,
        project: &ProjectId,
        slide: &SlideId,
    ) -> Result<AnnotationSet> {
        let projects = self.projects.lock().expect("store lock");
        let p = projects
            .get(project)
            .ok_or_else(|| PatinaError::NotFound(format!("project {project}")))?;
        Ok(p.annotations
            .get(slide)
            .cloned()
            .unwrap_or_else(AnnotationSet::empty))
    }

    async fn save_annotations(
        &self,
        project: &ProjectId,
        slide: &SlideId,
        features: serde_json::Value,
        base_revision: u64,
    ) -> Result<u64> {
        let mut projects = self.projects.lock().expect("store lock");
        let p = projects
            .get_mut(project)
            .ok_or_else(|| PatinaError::NotFound(format!("project {project}")))?;
        let current = p.annotations.get(slide).map_or(0, |a| a.revision);
        if current != base_revision {
            return Err(PatinaError::Conflict {
                expected: base_revision,
                actual: current,
            });
        }
        let revision = current + 1;
        p.annotations
            .insert(slide.clone(), AnnotationSet { revision, features });
        Ok(revision)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stale_save_is_a_conflict() {
        let store = MemoryStore::new();
        store.add_project("p", "Project");
        let p = "p".to_owned();
        let s = "s1".to_owned();
        pollster::block_on(async {
            let a = store.load_annotations(&p, &s).await.unwrap();
            assert_eq!(a.revision, 0);
            let r1 = store
                .save_annotations(&p, &s, AnnotationSet::empty().features, a.revision)
                .await
                .unwrap();
            assert_eq!(r1, 1);
            let err = store
                .save_annotations(&p, &s, AnnotationSet::empty().features, 0)
                .await
                .unwrap_err();
            assert!(matches!(
                err,
                PatinaError::Conflict {
                    expected: 0,
                    actual: 1
                }
            ));
        });
    }
}
