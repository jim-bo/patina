//! Image files, their PHI status, and which project holds which DICOM study.

use std::collections::{HashMap, HashSet};

use async_trait::async_trait;
use patina_core::Result;
use serde::{Deserialize, Serialize};

use super::{Docs, Query, Row, Tx, key, seq, whole};
use crate::db::{Claim, ImageRow, PhiFlag, caution, image_id, now};
use crate::records::{DicomRecords, ImageRecords};

const UNKNOWN: &str = "unknown";

#[derive(Serialize, Deserialize)]
struct ImageDoc {
    id: String,
    uri: String,
    info: Option<String>,
    phi: String,
    phi_set_by: Option<String>,
    phi_set_at: Option<String>,
    created_at: String,
}

impl Row for ImageDoc {
    const KIND: &'static str = "image";

    fn key(&self) -> String {
        self.id.clone()
    }
}

impl ImageDoc {
    fn new(uri: &str) -> Self {
        Self {
            id: image_id(uri),
            uri: uri.to_owned(),
            info: None,
            phi: UNKNOWN.to_owned(),
            phi_set_by: None,
            phi_set_at: None,
            created_at: now(),
        }
    }

    fn take(&mut self, (phi, by, at): PhiFlag) {
        self.phi = phi;
        self.phi_set_by = by;
        self.phi_set_at = at;
    }

    fn flag(&self) -> PhiFlag {
        (
            self.phi.clone(),
            self.phi_set_by.clone(),
            self.phi_set_at.clone(),
        )
    }
}

/// The image a project's slide shows.
#[derive(Serialize, Deserialize)]
struct LinkDoc {
    project: String,
    slide: String,
    image: String,
}

impl Row for LinkDoc {
    const KIND: &'static str = "image_link";

    fn key(&self) -> String {
        key(&[&self.project, &self.slide])
    }
}

/// The PHI status of a slide while it is not linked to an image.
#[derive(Serialize, Deserialize)]
struct FlagDoc {
    project: String,
    slide: String,
    phi: String,
    phi_set_by: Option<String>,
    phi_set_at: Option<String>,
}

impl Row for FlagDoc {
    const KIND: &'static str = "slide_flag";

    fn key(&self) -> String {
        key(&[&self.project, &self.slide])
    }
}

impl FlagDoc {
    fn flag(self) -> PhiFlag {
        (self.phi, self.phi_set_by, self.phi_set_at)
    }
}

/// The project that holds a study. It is the study's document, so there is
/// one at most.
#[derive(Serialize, Deserialize)]
struct StudyHolder {
    study: String,
    project: String,
    added_by: String,
    added_at: String,
    seq: i64,
}

impl Row for StudyHolder {
    const KIND: &'static str = "dicom_study";

    fn key(&self) -> String {
        key(&[&self.study])
    }
}

#[derive(Serialize, Deserialize)]
struct PublicStudy {
    study: String,
    source: String,
    added_at: String,
}

impl Row for PublicStudy {
    const KIND: &'static str = "dicom_public";

    fn key(&self) -> String {
        key(&[&self.study])
    }
}

/// Take every link of a project's slides away.
pub(super) async fn unlink_project(t: &mut Tx<'_>, project: &str) -> Result<()> {
    for l in t.find::<LinkDoc>(Query::of("project", project)).await? {
        t.delete::<LinkDoc>(&l.key());
    }
    Ok(())
}

async fn link(t: &mut Tx<'_>, project: &str, slides: &[(String, String)]) -> Result<()> {
    let ids = |of: &[(String, String)]| -> Vec<String> {
        of.iter().map(|(s, _)| key(&[project, s])).collect()
    };
    t.load::<LinkDoc>(ids(slides)).await?;
    t.load::<ImageDoc>(slides.iter().map(|(_, uri)| image_id(uri)))
        .await?;
    // Only slides that are new, or show another file, change anything.
    let mut new = Vec::new();
    for (slide, uri) in slides {
        let had: Option<LinkDoc> = t.get(&key(&[project, slide])).await?;
        if had.is_none_or(|l| l.image != image_id(uri)) {
            new.push((slide.clone(), uri.clone()));
        }
    }
    t.load::<FlagDoc>(ids(&new)).await?;
    for (slide, uri) in &new {
        let at = key(&[project, slide]);
        let had: Option<LinkDoc> = t.get(&at).await?;
        let id = image_id(uri);
        let was: Option<ImageDoc> = t.get(&id).await?;
        let mut image = was.unwrap_or_else(|| ImageDoc::new(uri));
        // A slide pointed at a moved file (relink) keeps its PHI status.
        if let Some(old) = had
            && image.phi == UNKNOWN
            && old.image != id
            && let Some(old) = t.get::<ImageDoc>(&old.image).await?
        {
            t.hold::<ImageDoc>(&old.id);
            image.take(old.flag());
        }
        // A status recorded for the slide before it was linked joins the
        // image's: the more careful of the two stays. The flag is written
        // even when it stays the same, so that a status set for the slide at
        // this moment cannot be passed over.
        let flag: Option<FlagDoc> = t.get(&at).await?;
        let flag = flag.unwrap_or_else(|| FlagDoc {
            project: project.to_owned(),
            slide: slide.clone(),
            phi: UNKNOWN.to_owned(),
            phi_set_by: None,
            phi_set_at: None,
        });
        t.put(&flag)?;
        let said = flag.phi_set_at.is_some();
        if said && (image.phi == UNKNOWN || caution(&flag.phi) > caution(&image.phi)) {
            image.take(flag.flag());
        }
        t.put(&image)?;
        t.put(&LinkDoc {
            project: project.to_owned(),
            slide: slide.clone(),
            image: id,
        })?;
    }
    Ok(())
}

impl Docs {
    pub(super) async fn phi_doc(&self, project: &str, slide: &str) -> Result<String> {
        let at = key(&[project, slide]);
        if let Some(l) = self.get::<LinkDoc>(&at).await?
            && let Some(i) = self.get::<ImageDoc>(&l.image).await?
        {
            return Ok(i.phi);
        }
        let flag: Option<FlagDoc> = self.get(&at).await?;
        Ok(flag.map_or_else(|| UNKNOWN.to_owned(), |f| f.phi))
    }

    pub(super) async fn phi_docs(&self, project: &str) -> Result<HashMap<String, PhiFlag>> {
        let flags: Vec<FlagDoc> = self.find(Query::of("project", project)).await?;
        let links: Vec<LinkDoc> = self.find(Query::of("project", project)).await?;
        let images = self
            .get_all::<ImageDoc>(links.iter().map(|l| l.image.clone()))
            .await?;
        let mut out: HashMap<String, PhiFlag> = flags
            .into_iter()
            .map(|f| (f.slide.clone(), f.flag()))
            .collect();
        for l in links {
            if let Some(i) = images.get(&l.image) {
                out.insert(l.slide, i.flag());
            }
        }
        Ok(out)
    }

    pub(super) async fn set_phi_docs(
        &self,
        project: &str,
        slides: &[String],
        state: &str,
        by: &str,
    ) -> Result<Vec<String>> {
        let ids: Vec<String> = slides.iter().map(|s| key(&[project, s])).collect();
        let set: PhiFlag = (state.to_owned(), Some(by.to_owned()), Some(now()));
        whole!(self, |t| {
            // The slide's own status is read before its link: whoever links
            // it writes that status too. Read the other way round, a link
            // made between the two would not be seen, nor clash.
            t.load::<FlagDoc>(ids.iter().cloned()).await?;
            t.load::<LinkDoc>(ids.iter().cloned()).await?;
            let mut old = Vec::with_capacity(slides.len());
            for (slide, at) in slides.iter().zip(&ids) {
                if let Some(l) = t.get::<LinkDoc>(at).await?
                    && let Some(mut i) = t.get::<ImageDoc>(&l.image).await?
                {
                    // Not another file's status, if the slide's file is
                    // changed at this moment.
                    t.hold::<LinkDoc>(at);
                    old.push(i.phi.clone());
                    i.take(set.clone());
                    t.put(&i)?;
                    continue;
                }
                let was: Option<FlagDoc> = t.get(at).await?;
                old.push(was.map_or_else(|| UNKNOWN.to_owned(), |f| f.phi));
                let (phi, phi_set_by, phi_set_at) = set.clone();
                t.put(&FlagDoc {
                    project: project.to_owned(),
                    slide: slide.clone(),
                    phi,
                    phi_set_by,
                    phi_set_at,
                })?;
            }
            Ok(old)
        })
    }
}

#[async_trait]
impl ImageRecords for Docs {
    async fn images_are_new(&self) -> bool {
        // There are no projects here from before images were kept.
        false
    }

    async fn sync_image_links(&self, project: &str, slides: &[(String, String)]) -> Result<()> {
        whole!(self, |t| {
            let linked: Vec<LinkDoc> = t.find(Query::of("project", project)).await?;
            link(&mut t, project, slides).await?;
            let keep: HashSet<&str> = slides.iter().map(|(s, _)| s.as_str()).collect();
            for l in linked.iter().filter(|l| !keep.contains(&*l.slide)) {
                t.delete::<LinkDoc>(&l.key());
            }
            Ok(())
        })
    }

    async fn link_images(&self, project: &str, slides: &[(String, String)]) -> Result<()> {
        whole!(self, |t| { link(&mut t, project, slides).await })
    }

    async fn image_by_uri(&self, uri: &str) -> Result<Option<ImageRow>> {
        self.image(&image_id(uri)).await
    }

    async fn image(&self, id: &str) -> Result<Option<ImageRow>> {
        let i: Option<ImageDoc> = self.get(id).await?;
        Ok(i.map(|i| ImageRow {
            id: i.id,
            uri: i.uri,
            info: i.info,
            phi: i.phi,
        }))
    }

    async fn set_image_info(&self, uri: &str, info: &str) -> Result<()> {
        whole!(self, |t| {
            let was: Option<ImageDoc> = t.get(&image_id(uri)).await?;
            let mut i = was.unwrap_or_else(|| ImageDoc::new(uri));
            i.info = Some(info.to_owned());
            t.put(&i)
        })
    }

    async fn image_links(&self, project: &str) -> Result<HashMap<String, String>> {
        let all: Vec<LinkDoc> = self.find(Query::of("project", project)).await?;
        Ok(all.into_iter().map(|l| (l.slide, l.image)).collect())
    }

    async fn image_of(&self, project: &str, slide: &str) -> Result<Option<String>> {
        let l: Option<LinkDoc> = self.get(&key(&[project, slide])).await?;
        Ok(l.map(|l| l.image))
    }

    async fn image_users(&self, image: &str) -> Result<Vec<(String, String)>> {
        let all: Vec<LinkDoc> = self.find(Query::of("image", image)).await?;
        let mut out: Vec<(String, String)> =
            all.into_iter().map(|l| (l.project, l.slide)).collect();
        out.sort_unstable();
        Ok(out)
    }
}

#[async_trait]
impl DicomRecords for Docs {
    async fn claim_dicom_study(&self, project: &str, study: &str, login: &str) -> Result<Claim> {
        whole!(self, |t| {
            if let Some(h) = t.get::<StudyHolder>(&key(&[study])).await? {
                return Ok(if h.project == project {
                    Claim::Held
                } else {
                    Claim::Taken
                });
            }
            t.put(&StudyHolder {
                study: study.to_owned(),
                project: project.to_owned(),
                added_by: login.to_owned(),
                added_at: now(),
                seq: seq(),
            })?;
            Ok(Claim::New)
        })
    }

    async fn holds_dicom_study(&self, project: &str, study: &str) -> Result<bool> {
        let h: Option<StudyHolder> = self.get(&key(&[study])).await?;
        Ok(h.is_some_and(|h| h.project == project))
    }

    async fn dicom_study_holder_other(&self, project: &str, study: &str) -> Result<bool> {
        let h: Option<StudyHolder> = self.get(&key(&[study])).await?;
        Ok(h.is_some_and(|h| h.project != project))
    }

    async fn dicom_studies(&self, project: &str) -> Result<Vec<String>> {
        let all: Vec<StudyHolder> = self.find(Query::of("project", project).by("seq")).await?;
        Ok(all.into_iter().map(|h| h.study).collect())
    }

    async fn release_project_dicom(&self, project: &str) -> Result<Vec<String>> {
        whole!(self, |t| {
            let held: Vec<StudyHolder> = t.find(Query::of("project", project).by("seq")).await?;
            for h in &held {
                t.delete::<StudyHolder>(&h.key());
            }
            Ok(held.into_iter().map(|h| h.study).collect())
        })
    }

    async fn mark_dicom_public(&self, study: &str, source: &str) -> Result<()> {
        whole!(self, |t| {
            if t.get::<PublicStudy>(&key(&[study])).await?.is_none() {
                t.put(&PublicStudy {
                    study: study.to_owned(),
                    source: source.to_owned(),
                    added_at: now(),
                })?;
            }
            Ok(())
        })
    }

    async fn dicom_study_is_public(&self, study: &str) -> Result<bool> {
        Ok(self.get::<PublicStudy>(&key(&[study])).await?.is_some())
    }

    async fn forget_dicom_public(&self, study: &str) -> Result<()> {
        whole!(self, |t| {
            t.delete::<PublicStudy>(&key(&[study]));
            Ok(())
        })
    }

    async fn release_dicom_study(&self, project: &str, study: &str) -> Result<bool> {
        let id = key(&[study]);
        whole!(self, |t| {
            let h: Option<StudyHolder> = t.get(&id).await?;
            let ours = h.as_ref().is_some_and(|h| h.project == project);
            if ours {
                t.delete::<StudyHolder>(&id);
            }
            Ok(h.is_some() && !ours)
        })
    }
}
