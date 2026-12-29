//! What is in the projects: slides with their datasets, tags, pairs,
//! annotations, detections, notes and display settings, and the
//! registrations between slides.
//!
//! A slide is one small document, so that listing a project reads one for
//! each slide. Beside it are its pairs (a document for each source, so that
//! an import writes only its own) and its longer texts. Detections and the
//! thumbnail are files the slide names.
//!
//! Two rules keep this whole:
//!
//! - Whoever adds or changes something of a slide writes the slide's own
//!   document too, also when that stays the same. Removing the slide then
//!   clashes with it, and nothing is left behind.
//! - A slide names its datasets and tags by ids that are never used again,
//!   but by the same one when it is put back from the trash. Deleting one of
//!   those deletes only its document, and an id of nothing means nothing.

mod trash;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use patina_core::clinical::Table;
use patina_core::notes::{NoteSet, Tally};
use patina_core::project::{
    AnnotationSet, CheckPoints, Dataset, DatasetId, Details, DisplaySettings, KeyValue, NewSlide,
    ProjectId, ProjectInfo, RegistrationId, RegistrationRecord, Restored, Slide, SlideId,
    SlideQuery, SlideRef, SlideUpdate, Tag, TrashEntry, TrashedSlide,
};
use patina_core::scans::ScanSet;
use patina_core::time::{now_secs, parse_rfc3339};
use patina_core::{PatinaError, ProjectStore, Result, SOURCE_READER};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{Docs, Query, Row, Text, Tx, failed, key, random, seq, steady, whole};
use crate::db::now;
use crate::records::{NewProject, ProjectContents};
use crate::sync::Locked;

/// That slides came or went is noted with the project, and with the
/// dataset, at most this often: many slides are added one after the other,
/// and a database slows down when one document is written again and again.
const NOTE_CHANGE_SECS: i64 = 60;

/// The project's own record. Its place in the accounts is `documents/` and
/// its id.
#[derive(Serialize, Deserialize)]
struct ContentsDoc {
    id: String,
    name: String,
    description: String,
    details: Details,
    /// When the project was deleted. Everything in it stays, for an
    /// administrator.
    trashed_at: Option<String>,
}

impl Row for ContentsDoc {
    const KIND: &'static str = "contents";

    fn key(&self) -> String {
        key(&[&self.id])
    }
}

#[derive(Serialize, Deserialize)]
struct DatasetDoc {
    project: String,
    id: String,
    seq: i64,
    name: String,
    description: String,
    details: Details,
}

impl Row for DatasetDoc {
    const KIND: &'static str = "dataset";

    fn key(&self) -> String {
        key(&[&self.project, &self.id])
    }
}

#[derive(Serialize, Deserialize)]
struct TagDoc {
    project: String,
    id: String,
    name: String,
    description: String,
    colour: Option<String>,
    details: Details,
}

impl Row for TagDoc {
    const KIND: &'static str = "tag";

    fn key(&self) -> String {
        key(&[&self.project, &self.id])
    }
}

/// Which tag has a name; there is one at most, in capitals or not.
#[derive(Serialize, Deserialize)]
struct TagName {
    project: String,
    /// In lower case.
    name: String,
    tag: String,
}

impl Row for TagName {
    const KIND: &'static str = "tag_name";

    fn key(&self) -> String {
        tag_name(&self.project, &self.name)
    }
}

fn tag_name(project: &str, name: &str) -> String {
    key(&[project, &name.to_lowercase()])
}

/// A prediction layer of a slide.
#[derive(Serialize, Deserialize)]
struct Prediction {
    /// It is large, so it is read only when somebody wants the layer.
    file: String,
    summary: patina_core::PredictionSummary,
}

#[derive(Serialize, Deserialize)]
struct SlideDoc {
    project: String,
    id: String,
    /// In the order they were added.
    seq: i64,
    name: String,
    description: String,
    uri: String,
    reader: Option<String>,
    series: Option<u32>,
    pixel_size: Option<[f64; 2]>,
    file_pixel_size: Option<[f64; 2]>,
    pixel_size_overridden: bool,
    channel_names: Vec<String>,
    /// Ids; those of deleted ones may still be here.
    datasets: Vec<String>,
    tags: Vec<String>,
    /// Annotations by class, as JSON: a class may have any name, and a
    /// field may not.
    annotation_counts: String,
    /// [`Tally`] as JSON, and whether there are notes at all.
    notes: String,
    noted: bool,
    /// Files.
    thumbnail: Option<String>,
    detections: Option<String>,
    #[serde(default)]
    predictions: BTreeMap<String, Prediction>,
    details: Details,
}

impl Row for SlideDoc {
    const KIND: &'static str = "slide";

    fn key(&self) -> String {
        key(&[&self.project, &self.id])
    }
}

/// Which slide shows a file: the same file is the same slide.
#[derive(Serialize, Deserialize)]
struct SlideUri {
    project: String,
    uri: String,
    slide: String,
}

impl Row for SlideUri {
    const KIND: &'static str = "slide_uri";

    fn key(&self) -> String {
        key(&[&self.project, &self.uri])
    }
}

/// The pairs a slide has from one source.
#[derive(Serialize, Deserialize)]
struct PairsDoc {
    project: String,
    slide: String,
    /// The slide's key.
    of: String,
    source: String,
    /// `[key, value]` pairs in their order, as JSON.
    pairs: Text,
}

impl Row for PairsDoc {
    const KIND: &'static str = "slide_pairs";

    fn key(&self) -> String {
        key(&[&self.project, &self.slide, &self.source])
    }
}

/// The longer texts of a slide.
#[derive(Clone, Copy)]
enum What {
    Annotations,
    Display,
    Notes,
}

impl What {
    const ALL: [Self; 3] = [Self::Annotations, Self::Display, Self::Notes];

    fn name(self) -> &'static str {
        match self {
            Self::Annotations => "annotations",
            Self::Display => "display",
            Self::Notes => "notes",
        }
    }
}

#[derive(Serialize, Deserialize)]
struct SlideText {
    project: String,
    slide: String,
    what: String,
    /// Counts the saves of annotations.
    revision: u64,
    text: Text,
}

impl Row for SlideText {
    const KIND: &'static str = "slide_text";

    fn key(&self) -> String {
        key(&[&self.project, &self.slide, &self.what])
    }
}

#[derive(Serialize, Deserialize)]
struct RegistrationDoc {
    project: String,
    id: String,
    seq: i64,
    /// Both slides.
    slides: [String; 2],
    /// [`RegistrationRecord`] as JSON, without what is here.
    record: Text,
    revision: u64,
    details: Details,
}

impl Row for RegistrationDoc {
    const KIND: &'static str = "registration";

    fn key(&self) -> String {
        key(&[&self.project, &self.id])
    }
}

#[derive(Serialize, Deserialize)]
struct CheckDoc {
    project: String,
    /// The fixed slide, then the moving one.
    slides: [String; 2],
    /// As JSON.
    points: Text,
    updated_by: String,
    updated_at: String,
}

impl Row for CheckDoc {
    const KIND: &'static str = "check_points";

    /// The same whichever slide is the fixed one.
    fn key(&self) -> String {
        let [a, b] = &self.slides;
        key(&[&self.project, a.min(b), a.max(b)])
    }
}

/// A table of patients or samples.
#[derive(Serialize, Deserialize)]
struct ClinicalDoc {
    project: String,
    id: String,
    seq: i64,
    /// [`Table`] as JSON.
    table: Text,
}

impl Row for ClinicalDoc {
    const KIND: &'static str = "clinical";

    fn key(&self) -> String {
        key(&[&self.project, &self.id])
    }
}

/// The scans of a public study.
#[derive(Serialize, Deserialize)]
struct ScansDoc {
    project: String,
    id: String,
    seq: i64,
    /// [`ScanSet`] as JSON.
    set: Text,
}

impl Row for ScansDoc {
    const KIND: &'static str = "scans";

    fn key(&self) -> String {
        key(&[&self.project, &self.id])
    }
}

#[derive(Serialize, Deserialize)]
struct TrashDoc {
    project: String,
    id: String,
    seq: i64,
    kind: String,
    name: String,
    /// As JSON.
    payload: Text,
    deleted_by: String,
    deleted_at: String,
    /// A removed slide's files.
    #[serde(default)]
    thumbnail: Option<String>,
    #[serde(default)]
    detections: Option<String>,
    #[serde(default)]
    predictions: BTreeMap<String, Prediction>,
}

impl TrashDoc {
    fn unreadable(&self, e: impl std::fmt::Display) -> PatinaError {
        failed(format!(
            "the trash's {} {} is unreadable: {e}",
            self.kind, self.id
        ))
    }
}

impl Row for TrashDoc {
    const KIND: &'static str = "trash";

    fn key(&self) -> String {
        key(&[&self.project, &self.id])
    }
}

fn new_id() -> Result<String> {
    Ok(format!("{:016x}", random()?))
}

fn json_of(v: &impl Serialize) -> Result<String> {
    serde_json::to_string(v).map_err(failed)
}

fn details(by: &str) -> Details {
    let t = now();
    Details {
        created_by: by.to_owned(),
        created_at: t.clone(),
        updated_at: t,
    }
}

/// Whether what was changed at `at` is due for a new time.
fn noted_long_ago(d: &Details) -> bool {
    let at = parse_rfc3339(&d.updated_at).unwrap_or(0);
    now_secs().is_none_or(|n| n - at >= NOTE_CHANGE_SECS)
}

fn no(what: &str, id: &str) -> PatinaError {
    PatinaError::NotFound(format!("{what} {id}"))
}

/// A name that says something, trimmed.
fn given(name: Option<&str>) -> Option<&str> {
    name.map(str::trim).filter(|n| !n.is_empty())
}

/// Every project's contents, in `docs`.
pub struct Projects {
    docs: Docs,
    /// Projects seen before, which are not looked up again for each request.
    known: Mutex<HashSet<String>>,
}

impl Projects {
    pub fn new(docs: Docs) -> Self {
        Self {
            docs,
            known: Mutex::default(),
        }
    }
}

impl Docs {
    /// The kinds of document there are about a project's slide, for tests.
    pub async fn kinds_about(&self, slide: &str) -> Result<Vec<&'static str>> {
        let mut out = Vec::new();
        for (kind, field) in [
            (SlideDoc::KIND, "id"),
            (SlideUri::KIND, "slide"),
            (SlideText::KIND, "slide"),
            (PairsDoc::KIND, "slide"),
            (RegistrationDoc::KIND, "slides"),
            (CheckDoc::KIND, "slides"),
        ] {
            if !self.found(kind, Query::of(field, slide)).await?.is_empty() {
                out.push(kind);
            }
        }
        Ok(out)
    }
}

const PLACE: &str = "documents/";

fn id_at(place: &str) -> Result<&str> {
    place
        .strip_prefix(PLACE)
        .ok_or_else(|| PatinaError::NotFound(format!("project contents {place}")))
}

#[async_trait]
impl ProjectContents for Projects {
    async fn create(
        &self,
        id: Option<&str>,
        name: &str,
        description: &str,
        by: &str,
    ) -> Result<NewProject> {
        let id = id.map_or_else(patina_project::new_uuid, str::to_owned);
        if !patina_project::is_project_id(&id) {
            return Err(PatinaError::Backend(format!(
                "{id:?} is not a project id: use a lower-case UUID"
            )));
        }
        let name = given(Some(name))
            .ok_or_else(|| PatinaError::Backend("a project needs a name".into()))?;
        whole!(self.docs, |t| {
            if t.get::<ContentsDoc>(&key(&[&id])).await?.is_some() {
                return Err(PatinaError::Backend(format!("project {id} already exists")));
            }
            t.put(&ContentsDoc {
                id: id.clone(),
                name: name.to_owned(),
                description: description.to_owned(),
                details: details(by),
                trashed_at: None,
            })
        })?;
        let place = format!("{PLACE}{id}");
        Ok(NewProject { id, place })
    }

    async fn open(&self, place: &str, by: &str) -> Result<Arc<dyn ProjectStore>> {
        let id = id_at(place)?;
        if !self.known.locked().contains(id) {
            let p: Option<ContentsDoc> = self.docs.get(&key(&[id])).await?;
            if p.is_none_or(|p| p.trashed_at.is_some()) {
                return Err(no("project", id));
            }
            self.known.locked().insert(id.to_owned());
        }
        Ok(Arc::new(Project {
            docs: self.docs.clone(),
            id: id.to_owned(),
            by: by.to_owned(),
        }))
    }

    async fn trash(&self, place: &str) -> Result<()> {
        let id = id_at(place)?;
        self.known.locked().remove(id);
        whole!(self.docs, |t| {
            let p: Option<ContentsDoc> = t.get(&key(&[id])).await?;
            let mut p = p.ok_or_else(|| no("project", id))?;
            p.trashed_at = Some(now());
            t.put(&p)
        })
    }
}

/// One project's contents, for one person.
struct Project {
    docs: Docs,
    id: String,
    by: String,
}

/// What a slide's document does not say itself.
#[derive(Default)]
struct Around {
    /// The datasets and tags there are, by id.
    datasets: HashMap<String, DatasetDoc>,
    tags: HashMap<String, TagDoc>,
    /// Pairs by the slide's key.
    pairs: HashMap<String, Vec<KeyValue>>,
}

impl Project {
    fn is_mine(&self, project: &str) -> Result<()> {
        if project == self.id {
            return Ok(());
        }
        Err(no("project", project))
    }

    fn key(&self, id: &str) -> String {
        key(&[&self.id, id])
    }

    fn here(&self) -> Query {
        Query::of("project", &*self.id)
    }

    fn text_key(&self, slide: &str, what: What) -> String {
        key(&[&self.id, slide, what.name()])
    }

    // ---- reading ----

    async fn slide_doc(&self, slide: &str) -> Result<SlideDoc> {
        let s = self.docs.get(&self.key(slide)).await?;
        s.ok_or_else(|| no("slide", slide))
    }

    async fn read_pairs(&self, p: PairsDoc) -> Result<Vec<(String, String)>> {
        serde_json::from_str(&self.docs.read_text(p.pairs).await?).map_err(failed)
    }

    /// Pairs by the slide's key: by source, the reader's last.
    async fn pairs_by_slide(
        &self,
        mut all: Vec<PairsDoc>,
    ) -> Result<HashMap<String, Vec<KeyValue>>> {
        all.sort_by(|a, b| {
            let last = |p: &PairsDoc| p.source == SOURCE_READER;
            (last(a), &a.source).cmp(&(last(b), &b.source))
        });
        let mut out: HashMap<String, Vec<KeyValue>> = HashMap::new();
        for p in all {
            let (of, source) = (p.of.clone(), p.source.clone());
            let pairs = self.read_pairs(p).await?;
            out.entry(of)
                .or_default()
                .extend(pairs.into_iter().map(|(key, value)| KeyValue {
                    key,
                    value,
                    source: source.clone(),
                }));
        }
        Ok(out)
    }

    /// What is around one slide.
    async fn around(&self, s: &SlideDoc) -> Result<Around> {
        let ids = |of: &[String]| -> Vec<String> { of.iter().map(|id| self.key(id)).collect() };
        let (datasets, tags, pairs) = tokio::try_join!(
            self.docs.get_all::<DatasetDoc>(ids(&s.datasets)),
            self.docs.get_all::<TagDoc>(ids(&s.tags)),
            self.docs.find::<PairsDoc>(Query::of("of", s.key())),
        )?;
        Ok(Around {
            datasets: datasets.into_values().map(|d| (d.id.clone(), d)).collect(),
            tags: tags.into_values().map(|t| (t.id.clone(), t)).collect(),
            pairs: self.pairs_by_slide(pairs).await?,
        })
    }

    async fn slides_of(&self, q: Query) -> Result<Vec<Slide>> {
        steady!({
            let (slides, datasets, tags, pairs) = tokio::try_join!(
                self.docs.find::<SlideDoc>(q.clone().by("seq")),
                self.docs.find::<DatasetDoc>(self.here()),
                self.docs.find::<TagDoc>(self.here()),
                self.docs.find::<PairsDoc>(self.here()),
            )?;
            let mut around = Around {
                datasets: datasets.into_iter().map(|d| (d.id.clone(), d)).collect(),
                tags: tags.into_iter().map(|t| (t.id.clone(), t)).collect(),
                pairs: self.pairs_by_slide(pairs).await?,
            };
            Ok(slides.into_iter().map(|s| view(s, &mut around)).collect())
        })
    }

    async fn text(&self, slide: &str, what: What) -> Result<Option<(u64, String)>> {
        steady!({
            let t: Option<SlideText> = self.docs.get(&self.text_key(slide, what)).await?;
            let Some(t) = t else {
                // None, if there is such a slide.
                return self.slide_doc(slide).await.map(|_| None);
            };
            Ok(Some((t.revision, self.docs.read_text(t.text).await?)))
        })
    }

    // ---- changing ----

    async fn slide_to_change(&self, t: &mut Tx<'_>, slide: &str) -> Result<SlideDoc> {
        let s = t.get(&self.key(slide)).await?;
        s.ok_or_else(|| no("slide", slide))
    }

    /// Change slides, all of which there must be.
    async fn each_slide(
        &self,
        t: &mut Tx<'_>,
        slides: &[SlideId],
        mut change: impl FnMut(&mut SlideDoc),
    ) -> Result<()> {
        t.load::<SlideDoc>(slides.iter().map(|s| self.key(s)))
            .await?;
        for id in slides {
            let mut s = self.slide_to_change(t, id).await?;
            change(&mut s);
            t.put(&s)?;
        }
        Ok(())
    }

    /// Keep a slide's text, or with `None` have none. The caller writes the
    /// slide.
    async fn put_text(
        &self,
        t: &mut Tx<'_>,
        slide: &str,
        what: What,
        text: Option<&str>,
        revision: u64,
    ) -> Result<()> {
        let id = self.text_key(slide, what);
        if let Some(old) = t.get::<SlideText>(&id).await? {
            t.drop_text(old.text);
            t.delete::<SlideText>(&id);
        }
        if let Some(text) = text {
            let text = t.text(what.name(), text).await?;
            t.put(&SlideText {
                project: self.id.clone(),
                slide: slide.to_owned(),
                what: what.name().to_owned(),
                revision,
                text,
            })?;
        }
        Ok(())
    }

    /// Change the pairs a slide has from `source`; returns how many fewer
    /// there are.
    async fn change_pairs(
        &self,
        t: &mut Tx<'_>,
        slide: &str,
        source: &str,
        change: impl FnOnce(&mut Vec<(String, String)>),
    ) -> Result<usize> {
        let id = key(&[&self.id, slide, source]);
        let mut pairs = Vec::new();
        if let Some(old) = t.get::<PairsDoc>(&id).await? {
            t.drop_text(old.pairs.clone());
            pairs = self.read_pairs(old).await?;
        }
        let had = pairs.len();
        change(&mut pairs);
        if pairs.is_empty() {
            t.delete::<PairsDoc>(&id);
        } else {
            let text = t.text("pairs", &json_of(&pairs)?).await?;
            t.put(&PairsDoc {
                project: self.id.clone(),
                slide: slide.to_owned(),
                of: self.key(slide),
                source: source.to_owned(),
                pairs: text,
            })?;
        }
        Ok(had.saturating_sub(pairs.len()))
    }

    /// Note that slides came or went.
    async fn note_change(&self, t: &mut Tx<'_>) -> Result<()> {
        if let Some(mut p) = t.get::<ContentsDoc>(&key(&[&self.id])).await?
            && noted_long_ago(&p.details)
        {
            p.details.updated_at = now();
            t.put(&p)?;
        }
        Ok(())
    }

    async fn put_in_trash(
        &self,
        t: &mut Tx<'_>,
        kind: &str,
        name: &str,
        payload: Value,
    ) -> Result<()> {
        let entry = self.trash_doc(t, kind, name, payload).await?;
        t.put(&entry)
    }

    async fn trash_doc(
        &self,
        t: &mut Tx<'_>,
        kind: &str,
        name: &str,
        payload: Value,
    ) -> Result<TrashDoc> {
        let payload = t.text("trash", &payload.to_string()).await?;
        Ok(TrashDoc {
            project: self.id.clone(),
            id: new_id()?,
            seq: seq(),
            kind: kind.to_owned(),
            name: name.to_owned(),
            payload,
            deleted_by: self.by.clone(),
            deleted_at: now(),
            thumbnail: None,
            detections: None,
            predictions: BTreeMap::new(),
        })
    }

    // ---- datasets and tags ----

    async fn dataset(&self, d: DatasetDoc) -> Result<Dataset> {
        Ok(Dataset {
            slide_count: self
                .docs
                .count::<SlideDoc>(Query::of("datasets", &*d.id))
                .await?,
            id: d.id,
            name: d.name,
            description: d.description,
            details: d.details,
        })
    }

    async fn tag(&self, t: TagDoc) -> Result<Tag> {
        Ok(Tag {
            slide_count: self
                .docs
                .count::<SlideDoc>(Query::of("tags", &*t.id))
                .await?,
            id: t.id,
            name: t.name,
            description: t.description,
            colour: t.colour,
            details: t.details,
        })
    }

    /// Put slides in a dataset or take them out; returns how many that
    /// changes.
    async fn in_dataset(&self, dataset: &str, slides: &[SlideId], put_in: bool) -> Result<usize> {
        let at = self.key(dataset);
        whole!(self.docs, |t| {
            let d: Option<DatasetDoc> = t.get(&at).await?;
            let mut d = d.ok_or_else(|| no("dataset", dataset))?;
            t.load::<SlideDoc>(slides.iter().map(|s| self.key(s)))
                .await?;
            let mut n = 0;
            for id in slides {
                let mut s = self.slide_to_change(&mut t, id).await?;
                if s.datasets.iter().any(|x| x == dataset) == put_in {
                    continue;
                }
                if put_in {
                    s.datasets.push(dataset.to_owned());
                } else {
                    s.datasets.retain(|x| x != dataset);
                }
                t.put(&s)?;
                n += 1;
            }
            if n > 0 && noted_long_ago(&d.details) {
                d.details.updated_at = now();
                t.put(&d)?;
            }
            Ok(n)
        })
    }

    async fn tag_named(&self, t: &mut Tx<'_>, name: &str) -> Result<Option<TagDoc>> {
        let n: Option<TagName> = t.get(&tag_name(&self.id, name)).await?;
        match n {
            Some(n) => t.get(&self.key(&n.tag)).await,
            None => Ok(None),
        }
    }

    /// A tag by its id or name.
    async fn find_tag(&self, t: &mut Tx<'_>, tag: &str) -> Result<Option<TagDoc>> {
        if let Some(d) = t.get(&self.key(tag)).await? {
            return Ok(Some(d));
        }
        self.tag_named(t, tag.trim()).await
    }

    fn name_tag(&self, t: &mut Tx<'_>, name: &str, tag: &str) -> Result<()> {
        t.put(&TagName {
            project: self.id.clone(),
            name: name.to_lowercase(),
            tag: tag.to_owned(),
        })
    }

    fn new_tag(&self, t: &mut Tx<'_>, name: &str) -> Result<TagDoc> {
        let tag = TagDoc {
            project: self.id.clone(),
            id: new_id()?,
            name: name.to_owned(),
            description: String::new(),
            colour: None,
            details: details(&self.by),
        };
        self.name_tag(t, name, &tag.id)?;
        t.put(&tag)?;
        Ok(tag)
    }

    // ---- registrations ----

    async fn registration(&self, r: RegistrationDoc) -> Result<RegistrationRecord> {
        let text = self.docs.read_text(r.record).await?;
        let mut out: RegistrationRecord = serde_json::from_str(&text)
            .map_err(|e| failed(format!("registration {} is unreadable: {e}", r.id)))?;
        out.id = r.id;
        out.revision = r.revision;
        out.created_by = r.details.created_by;
        out.created_at = r.details.created_at;
        out.updated_at = r.details.updated_at;
        Ok(out)
    }

    async fn clinical(&self, table: Text) -> Result<Table> {
        let text = self.docs.read_text(table).await?;
        serde_json::from_str(&text)
            .map_err(|e| failed(format!("a table of patient data is unreadable: {e}")))
    }

    async fn scans(&self, set: Text) -> Result<ScanSet> {
        let text = self.docs.read_text(set).await?;
        serde_json::from_str(&text)
            .map_err(|e| failed(format!("a set of scans is unreadable: {e}")))
    }

    async fn check_points(&self, c: CheckDoc) -> Result<CheckPoints> {
        let text = self.docs.read_text(c.points).await?;
        let [fixed, moving] = c.slides;
        Ok(CheckPoints {
            fixed,
            moving,
            points: serde_json::from_str(&text)
                .map_err(|e| failed(format!("the check points are unreadable: {e}")))?,
        })
    }

    /// Both slides, which there must be, are written as they are.
    async fn both_slides(&self, t: &mut Tx<'_>, slides: &[String; 2]) -> Result<()> {
        self.each_slide(t, slides, |_| {}).await
    }

    /// Take a slide away with everything of it, and leave its record, its
    /// annotations and its display settings in the trash.
    async fn remove_slide(&self, slide: &str) -> Result<()> {
        whole!(self.docs, |t| {
            let mut s = self.slide_to_change(&mut t, slide).await?;
            let at = s.key();
            let mut around = self.around(&s).await?;
            t.delete::<SlideDoc>(&at);
            let (detections, thumbnail) = (s.detections.take(), s.thumbnail.take());
            let predictions = std::mem::take(&mut s.predictions);
            let shows = key(&[&self.id, &s.uri]);
            let uri: Option<SlideUri> = t.get(&shows).await?;
            if uri.is_some_and(|u| u.slide == slide) {
                t.delete::<SlideUri>(&shows);
            }
            let mut texts: HashMap<&str, (u64, String)> = HashMap::new();
            for what in What::ALL {
                let id = self.text_key(slide, what);
                if let Some(x) = t.get::<SlideText>(&id).await? {
                    t.delete::<SlideText>(&id);
                    t.drop_text(x.text.clone());
                    let text = self.docs.read_text(x.text).await?;
                    texts.insert(what.name(), (x.revision, text));
                }
            }
            for p in t.find::<PairsDoc>(Query::of("of", &*at)).await? {
                t.delete::<PairsDoc>(&p.key());
                t.drop_text(p.pairs);
            }
            let mut registrations = Vec::new();
            for r in t
                .find::<RegistrationDoc>(Query::of("slides", slide))
                .await?
            {
                t.delete::<RegistrationDoc>(&r.key());
                t.drop_text(r.record.clone());
                registrations.push(self.registration(r).await?);
            }
            let mut check_points = Vec::new();
            for c in t.find::<CheckDoc>(Query::of("slides", slide)).await? {
                t.delete::<CheckDoc>(&c.key());
                t.drop_text(c.points.clone());
                check_points.push(self.check_points(c).await?);
            }
            let name = s.name.clone();
            let annotations = match texts.remove(What::Annotations.name()) {
                Some((revision, json)) => AnnotationSet {
                    revision,
                    features: serde_json::from_str(&json).unwrap_or(Value::Null),
                    others_hidden: false,
                },
                None => AnnotationSet::empty(),
            };
            let display = texts.remove(What::Display.name());
            let file_pixel_size = s.file_pixel_size;
            let slide = Slide {
                has_thumbnail: thumbnail.is_some(),
                ..view(s, &mut around)
            };
            let kept = TrashedSlide {
                datasets: slide
                    .datasets
                    .iter()
                    .filter_map(|d| around.datasets.get(d))
                    .map(|d| described(d, 0))
                    .collect(),
                slide,
                annotations: Some(annotations),
                display: display.and_then(|(_, json)| serde_json::from_str(&json).ok()),
                file_pixel_size,
                notes: texts.remove(What::Notes.name()).map(|(_, json)| json),
                registrations,
                check_points,
                ..TrashedSlide::default()
            };
            let payload = serde_json::to_value(&kept).map_err(failed)?;
            let entry = self.trash_doc(&mut t, "slide", &name, payload).await?;
            t.put(&TrashDoc {
                thumbnail,
                detections,
                predictions,
                ..entry
            })?;
            self.note_change(&mut t).await
        })
    }
}

fn described(d: &DatasetDoc, slide_count: usize) -> Dataset {
    Dataset {
        id: d.id.clone(),
        name: d.name.clone(),
        description: d.description.clone(),
        slide_count,
        details: d.details.clone(),
    }
}

/// The slide as the rest of Patina knows it. Takes its pairs out of `around`.
fn view(s: SlideDoc, around: &mut Around) -> Slide {
    let mut datasets: Vec<&DatasetDoc> = s
        .datasets
        .iter()
        .filter_map(|id| around.datasets.get(id))
        .collect();
    datasets.sort_by_key(|d| d.seq);
    let mut tags: Vec<String> = s
        .tags
        .iter()
        .filter_map(|id| around.tags.get(id))
        .map(|t| t.name.clone())
        .collect();
    tags.sort_by_key(|t| t.to_lowercase());
    Slide {
        datasets: datasets.into_iter().map(|d| d.id.clone()).collect(),
        tags,
        metadata: around.pairs.remove(&s.key()).unwrap_or_default(),
        id: s.id,
        name: s.name,
        description: s.description,
        uri: s.uri,
        reader: s.reader,
        series: s.series,
        pixel_size: s.pixel_size,
        pixel_size_overridden: s.pixel_size_overridden,
        channel_names: s.channel_names,
        annotation_counts: serde_json::from_str(&s.annotation_counts).unwrap_or_default(),
        notes: serde_json::from_str(&s.notes).unwrap_or_default(),
        has_thumbnail: s.thumbnail.is_some(),
        details: s.details,
    }
}

/// Annotations by class (`""` for none) in a GeoJSON `FeatureCollection`.
fn count_classes(features: &Value) -> BTreeMap<&str, usize> {
    let mut out = BTreeMap::new();
    for f in features["features"].as_array().into_iter().flatten() {
        let class = f["properties"]["classification"]["name"].as_str();
        *out.entry(class.unwrap_or("")).or_insert(0) += 1;
    }
    out
}

#[async_trait]
impl ProjectStore for Project {
    fn display_name(&self) -> &str {
        "This server"
    }

    async fn list_projects(&self) -> Result<Vec<ProjectInfo>> {
        let p: Option<ContentsDoc> = self.docs.get(&key(&[&self.id])).await?;
        Ok(p.into_iter()
            .map(|p| ProjectInfo {
                id: p.id,
                name: p.name,
                description: p.description,
                details: p.details,
            })
            .collect())
    }

    async fn update_project(
        &self,
        project: &ProjectId,
        name: Option<String>,
        description: Option<String>,
    ) -> Result<ProjectInfo> {
        self.is_mine(project)?;
        whole!(self.docs, |t| {
            let p: Option<ContentsDoc> = t.get(&key(&[&self.id])).await?;
            let mut p = p.ok_or_else(|| no("project", project))?;
            if let Some(n) = given(name.as_deref()) {
                n.clone_into(&mut p.name);
                p.details.updated_at = now();
            }
            if let Some(d) = &description {
                p.description.clone_from(d);
                p.details.updated_at = now();
            }
            t.put(&p)?;
            Ok(ProjectInfo {
                id: p.id,
                name: p.name,
                description: p.description,
                details: p.details,
            })
        })
    }

    // ---- slides ----

    async fn list_slides(&self, project: &ProjectId) -> Result<Vec<SlideRef>> {
        self.is_mine(project)?;
        let all: Vec<SlideDoc> = self.docs.find(self.here().by("seq")).await?;
        Ok(all
            .into_iter()
            .map(|s| SlideRef {
                id: s.id,
                name: s.name,
                uri: s.uri,
            })
            .collect())
    }

    async fn count_slides(&self, project: &ProjectId) -> Result<usize> {
        self.is_mine(project)?;
        self.docs.count::<SlideDoc>(self.here()).await
    }

    async fn get_slide(&self, project: &ProjectId, slide: &SlideId) -> Result<Slide> {
        self.is_mine(project)?;
        steady!({
            let s = self.slide_doc(slide).await?;
            let mut around = self.around(&s).await?;
            Ok(view(s, &mut around))
        })
    }

    async fn query_slides(&self, project: &ProjectId, query: &SlideQuery) -> Result<Vec<Slide>> {
        self.is_mine(project)?;
        if query.filter.about_notes() {
            // Few slides have notes, and My work asks this of every project.
            let noted = self.here().and("noted", true);
            if self.docs.count::<SlideDoc>(noted.clone()).await? == 0 {
                return Ok(Vec::new());
            }
            return Ok(query.apply(self.slides_of(noted).await?));
        }
        Ok(query.apply(self.slides_of(self.here()).await?))
    }

    async fn add_slide(&self, project: &ProjectId, slide: NewSlide) -> Result<SlideId> {
        self.is_mine(project)?;
        if slide.uri.is_empty() {
            return Err(PatinaError::Backend("a slide needs a path or URL".into()));
        }
        let name = given(Some(&slide.name)).map_or_else(
            || {
                let path = std::path::Path::new(&slide.uri);
                path.file_name()
                    .map_or_else(|| slide.uri.clone(), |n| n.to_string_lossy().into_owned())
            },
            str::to_owned,
        );
        let shows = key(&[&self.id, &slide.uri]);
        whole!(self.docs, |t| {
            // A file the project has already is the same slide.
            if let Some(had) = t.get::<SlideUri>(&shows).await? {
                return Ok(had.slide);
            }
            let id = new_id()?;
            t.put(&SlideUri {
                project: self.id.clone(),
                uri: slide.uri.clone(),
                slide: id.clone(),
            })?;
            t.put(&SlideDoc {
                project: self.id.clone(),
                id: id.clone(),
                seq: seq(),
                name: name.clone(),
                description: slide.description.clone(),
                uri: slide.uri.clone(),
                reader: slide.reader.clone(),
                series: slide.series,
                pixel_size: slide.pixel_size,
                file_pixel_size: slide.pixel_size,
                pixel_size_overridden: false,
                channel_names: slide.channel_names.clone(),
                datasets: Vec::new(),
                tags: Vec::new(),
                annotation_counts: "{}".into(),
                notes: "{}".into(),
                noted: false,
                thumbnail: None,
                detections: None,
                predictions: BTreeMap::new(),
                details: details(&self.by),
            })?;
            self.note_change(&mut t).await?;
            Ok(id)
        })
    }

    async fn update_slide(
        &self,
        project: &ProjectId,
        slide: &SlideId,
        update: SlideUpdate,
    ) -> Result<Slide> {
        self.is_mine(project)?;
        whole!(self.docs, |t| {
            let mut s = self.slide_to_change(&mut t, slide).await?;
            if let Some(n) = given(update.name.as_deref()) {
                n.clone_into(&mut s.name);
            }
            if let Some(d) = &update.description {
                s.description.clone_from(d);
            }
            if update.reader.is_some() {
                s.reader.clone_from(&update.reader);
            }
            if let Some(p) = update.file_pixel_size {
                s.file_pixel_size = Some(p);
                if !s.pixel_size_overridden {
                    s.pixel_size = Some(p);
                }
            }
            if let Some(p) = update.pixel_size {
                s.pixel_size = p.or(s.file_pixel_size);
                s.pixel_size_overridden = p.is_some();
            }
            if let Some(names) = &update.channel_names {
                s.channel_names.clone_from(names);
            }
            s.details.updated_at = now();
            t.put(&s)
        })?;
        self.get_slide(project, slide).await
    }

    async fn remove_slides(&self, project: &ProjectId, slides: &[SlideId]) -> Result<usize> {
        self.is_mine(project)?;
        let at: Vec<String> = slides.iter().map(|s| self.key(s)).collect();
        let there = self.docs.get_all::<SlideDoc>(at.iter().cloned()).await?;
        if let Some(i) = at.iter().position(|id| !there.contains_key(id)) {
            return Err(no("slide", &slides[i]));
        }
        for s in slides {
            self.remove_slide(s).await?;
        }
        Ok(slides.len())
    }

    async fn relink(&self, project: &ProjectId, from: &str, to: &str) -> Result<usize> {
        self.is_mine(project)?;
        if from.is_empty() {
            return Ok(0);
        }
        whole!(self.docs, |t| {
            let mut moved = Vec::new();
            for mut s in t.find::<SlideDoc>(self.here().by("seq")).await? {
                if let Some(rest) = s.uri.strip_prefix(from) {
                    let new = format!("{to}{rest}");
                    let old = std::mem::replace(&mut s.uri, new);
                    s.details.updated_at = now();
                    moved.push((s, key(&[&self.id, &old])));
                }
            }
            // First let go of every old file: one slide's may be another's
            // new one.
            t.load::<SlideUri>(moved.iter().map(|(_, old)| old.clone()))
                .await?;
            for (s, old) in &moved {
                let had: Option<SlideUri> = t.get(old).await?;
                if had.is_some_and(|u| u.slide == s.id) {
                    t.delete::<SlideUri>(old);
                }
            }
            for (s, _) in &moved {
                let u = SlideUri {
                    project: self.id.clone(),
                    uri: s.uri.clone(),
                    slide: s.id.clone(),
                };
                if t.get::<SlideUri>(&u.key()).await?.is_none() {
                    t.put(&u)?;
                }
                t.put(s)?;
            }
            Ok(moved.len())
        })
    }

    async fn thumbnail(&self, project: &ProjectId, slide: &SlideId) -> Result<Option<Vec<u8>>> {
        self.is_mine(project)?;
        steady!({
            let s: Option<SlideDoc> = self.docs.get(&self.key(slide)).await?;
            match s.and_then(|s| s.thumbnail) {
                Some(file) => self.docs.read_file(&file).await.map(Some),
                None => Ok(None),
            }
        })
    }

    async fn set_thumbnail(&self, project: &ProjectId, slide: &SlideId, png: &[u8]) -> Result<()> {
        self.is_mine(project)?;
        self.slide_doc(slide).await?;
        whole!(self.docs, |t| {
            // Written before the slide is read, to be quick from there on.
            let file = t.file("thumbnails", png).await?;
            let mut s = self.slide_to_change(&mut t, slide).await?;
            let old = s.thumbnail.replace(file);
            old.into_iter().for_each(|f| t.drop_file(f));
            t.put(&s)
        })
    }

    // ---- annotations, detections, notes and display settings ----

    async fn load_annotations(
        &self,
        project: &ProjectId,
        slide: &SlideId,
    ) -> Result<AnnotationSet> {
        self.is_mine(project)?;
        let Some((revision, text)) = self.text(slide, What::Annotations).await? else {
            return Ok(AnnotationSet::empty());
        };
        let features = serde_json::from_str(&text)
            .map_err(|e| PatinaError::Backend(format!("stored annotations: {e}")))?;
        Ok(AnnotationSet {
            revision,
            features,
            others_hidden: false,
        })
    }

    async fn save_annotations(
        &self,
        project: &ProjectId,
        slide: &SlideId,
        features: Value,
        base_revision: u64,
    ) -> Result<u64> {
        self.is_mine(project)?;
        let counts = json_of(&count_classes(&features))?;
        let text = features.to_string();
        whole!(self.docs, |t| {
            let mut s = self.slide_to_change(&mut t, slide).await?;
            let id = self.text_key(slide, What::Annotations);
            let had: Option<SlideText> = t.get(&id).await?;
            let actual = had.map_or(0, |h| h.revision);
            if actual != base_revision {
                return Err(PatinaError::Conflict {
                    expected: base_revision,
                    actual,
                });
            }
            let revision = actual + 1;
            self.put_text(&mut t, slide, What::Annotations, Some(&text), revision)
                .await?;
            s.annotation_counts.clone_from(&counts);
            s.details.updated_at = now();
            t.put(&s)?;
            Ok(revision)
        })
    }

    async fn load_detections(
        &self,
        project: &ProjectId,
        slide: &SlideId,
    ) -> Result<Option<Vec<u8>>> {
        self.is_mine(project)?;
        steady!({
            match self.slide_doc(slide).await?.detections {
                Some(file) => self.docs.read_file(&file).await.map(Some),
                None => Ok(None),
            }
        })
    }

    async fn save_detections(
        &self,
        project: &ProjectId,
        slide: &SlideId,
        data: Option<Vec<u8>>,
    ) -> Result<()> {
        self.is_mine(project)?;
        self.slide_doc(slide).await?;
        whole!(self.docs, |t| {
            // Written before the slide is read, to be quick from there on.
            let file = match &data {
                Some(d) => Some(t.file("detections", d).await?),
                None => None,
            };
            let mut s = self.slide_to_change(&mut t, slide).await?;
            let old = std::mem::replace(&mut s.detections, file);
            old.into_iter().for_each(|f| t.drop_file(f));
            t.put(&s)
        })
    }

    async fn list_predictions(
        &self,
        project: &ProjectId,
        slide: &SlideId,
    ) -> Result<Vec<patina_core::PredictionSummary>> {
        self.is_mine(project)?;
        let layers = self.slide_doc(slide).await?.predictions;
        Ok(layers.into_values().map(|p| p.summary).collect())
    }

    async fn load_prediction(
        &self,
        project: &ProjectId,
        slide: &SlideId,
        layer_id: &str,
    ) -> Result<Option<Vec<u8>>> {
        self.is_mine(project)?;
        steady!({
            match self.slide_doc(slide).await?.predictions.get(layer_id) {
                Some(p) => self.docs.read_file(&p.file).await.map(Some),
                None => Ok(None),
            }
        })
    }

    async fn save_prediction(
        &self,
        project: &ProjectId,
        slide: &SlideId,
        layer_id: &str,
        data: Option<Vec<u8>>,
    ) -> Result<()> {
        patina_core::prediction::validate_layer_id(layer_id).map_err(PatinaError::Backend)?;
        self.is_mine(project)?;
        self.slide_doc(slide).await?;
        let summary = data
            .as_deref()
            .map(patina_core::PredictionLayer::decode_summary);
        let summary = summary.transpose().map_err(PatinaError::Backend)?;
        whole!(self.docs, |t| {
            let layer = match (&data, &summary) {
                (Some(d), Some(s)) => Some(Prediction {
                    file: t.file(&format!("prediction-{layer_id}"), d).await?,
                    summary: s.clone(),
                }),
                _ => None,
            };
            let mut s = self.slide_to_change(&mut t, slide).await?;
            let old = match layer {
                Some(p) => s.predictions.insert(layer_id.to_owned(), p),
                None => s.predictions.remove(layer_id),
            };
            match old {
                Some(p) if data.is_none() && p.summary.kind != "cells" => {
                    self.trash_prediction(&mut t, &s, p).await?;
                }
                old => old.into_iter().for_each(|p| t.drop_file(p.file)),
            }
            t.put(&s)
        })
    }

    async fn load_notes(&self, project: &ProjectId, slide: &SlideId) -> Result<Option<String>> {
        self.is_mine(project)?;
        let t = self.text(slide, What::Notes).await?;
        Ok(t.map(|(_, json)| json))
    }

    async fn save_notes(
        &self,
        project: &ProjectId,
        slide: &SlideId,
        json: Option<String>,
    ) -> Result<()> {
        self.is_mine(project)?;
        let set: Option<NoteSet> = json.as_deref().and_then(|j| serde_json::from_str(j).ok());
        let tally = json_of(&set.map_or_else(Tally::default, |n| n.tally()))?;
        whole!(self.docs, |t| {
            let mut s = self.slide_to_change(&mut t, slide).await?;
            self.put_text(&mut t, slide, What::Notes, json.as_deref(), 0)
                .await?;
            s.notes.clone_from(&tally);
            s.noted = json.is_some();
            t.put(&s)
        })
    }

    async fn load_display(
        &self,
        project: &ProjectId,
        slide: &SlideId,
    ) -> Result<Option<DisplaySettings>> {
        self.is_mine(project)?;
        let t = self.text(slide, What::Display).await?;
        Ok(t.and_then(|(_, json)| serde_json::from_str(&json).ok()))
    }

    async fn save_display(
        &self,
        project: &ProjectId,
        slides: &[SlideId],
        settings: Option<&DisplaySettings>,
    ) -> Result<()> {
        self.is_mine(project)?;
        let json = settings.map(json_of).transpose()?;
        whole!(self.docs, |t| {
            self.each_slide(&mut t, slides, |_| {}).await?;
            t.load::<SlideText>(slides.iter().map(|s| self.text_key(s, What::Display)))
                .await?;
            for s in slides {
                self.put_text(&mut t, s, What::Display, json.as_deref(), 0)
                    .await?;
            }
            Ok(())
        })
    }

    // ---- datasets ----

    async fn list_datasets(&self, project: &ProjectId) -> Result<Vec<Dataset>> {
        self.is_mine(project)?;
        let all: Vec<DatasetDoc> = self.docs.find(self.here()).await?;
        let mut out = Vec::with_capacity(all.len());
        for d in all {
            let by = (d.name.to_lowercase(), d.seq);
            out.push((by, self.dataset(d).await?));
        }
        out.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(out.into_iter().map(|(_, d)| d).collect())
    }

    async fn create_dataset(
        &self,
        project: &ProjectId,
        name: &str,
        description: &str,
    ) -> Result<Dataset> {
        self.is_mine(project)?;
        let name = given(Some(name))
            .ok_or_else(|| PatinaError::Backend("a dataset needs a name".into()))?;
        let d = DatasetDoc {
            project: self.id.clone(),
            id: new_id()?,
            seq: seq(),
            name: name.to_owned(),
            description: description.to_owned(),
            details: details(&self.by),
        };
        whole!(self.docs, |t| { t.put(&d) })?;
        self.dataset(d).await
    }

    async fn update_dataset(
        &self,
        project: &ProjectId,
        dataset: &DatasetId,
        name: Option<String>,
        description: Option<String>,
    ) -> Result<Dataset> {
        self.is_mine(project)?;
        let at = self.key(dataset);
        let d = whole!(self.docs, |t| {
            let d: Option<DatasetDoc> = t.get(&at).await?;
            let mut d = d.ok_or_else(|| no("dataset", dataset))?;
            if let Some(n) = given(name.as_deref()) {
                n.clone_into(&mut d.name);
                d.details.updated_at = now();
            }
            if let Some(x) = &description {
                d.description.clone_from(x);
                d.details.updated_at = now();
            }
            t.put(&d)?;
            Ok(d)
        })?;
        self.dataset(d).await
    }

    async fn delete_dataset(&self, project: &ProjectId, dataset: &DatasetId) -> Result<()> {
        self.is_mine(project)?;
        let at = self.key(dataset);
        whole!(self.docs, |t| {
            let d: Option<DatasetDoc> = t.get(&at).await?;
            let d = d.ok_or_else(|| no("dataset", dataset))?;
            let q = Query::of("datasets", dataset.as_str()).by("seq");
            let slides: Vec<SlideDoc> = self.docs.find(q).await?;
            let slides: Vec<String> = slides.into_iter().map(|s| s.id).collect();
            t.delete::<DatasetDoc>(&at);
            let name = d.name.clone();
            let payload = json!({
                "dataset": described(&d, slides.len()),
                "slides": slides,
            });
            self.put_in_trash(&mut t, "dataset", &name, payload).await
        })
    }

    async fn link_slides(
        &self,
        project: &ProjectId,
        dataset: &DatasetId,
        slides: &[SlideId],
    ) -> Result<usize> {
        self.is_mine(project)?;
        self.in_dataset(dataset, slides, true).await
    }

    async fn unlink_slides(
        &self,
        project: &ProjectId,
        dataset: &DatasetId,
        slides: &[SlideId],
    ) -> Result<usize> {
        self.is_mine(project)?;
        self.in_dataset(dataset, slides, false).await
    }

    // ---- tags ----

    async fn list_tags(&self, project: &ProjectId) -> Result<Vec<Tag>> {
        self.is_mine(project)?;
        let mut all: Vec<TagDoc> = self.docs.find(self.here()).await?;
        all.sort_by_key(|t| t.name.to_lowercase());
        let mut out = Vec::with_capacity(all.len());
        for t in all {
            out.push(self.tag(t).await?);
        }
        Ok(out)
    }

    async fn update_tag(
        &self,
        project: &ProjectId,
        tag: &str,
        name: Option<String>,
        description: Option<String>,
        colour: Option<Option<String>>,
    ) -> Result<Tag> {
        self.is_mine(project)?;
        let changed = whole!(self.docs, |t| {
            let mut d = match self.find_tag(&mut t, tag).await? {
                Some(d) => d,
                None => self.new_tag(&mut t, tag.trim())?,
            };
            if let Some(n) = given(name.as_deref()) {
                let taken = self.tag_named(&mut t, n).await?;
                if taken.is_some_and(|x| x.id != d.id) {
                    return Err(PatinaError::Backend(format!("there is a tag {n} already")));
                }
                t.delete::<TagName>(&tag_name(&self.id, &d.name));
                self.name_tag(&mut t, n, &d.id)?;
                n.clone_into(&mut d.name);
            }
            if let Some(x) = &description {
                d.description.clone_from(x);
            }
            if let Some(c) = &colour {
                d.colour.clone_from(c);
            }
            d.details.updated_at = now();
            t.put(&d)?;
            Ok(d)
        })?;
        self.tag(changed).await
    }

    async fn delete_tag(&self, project: &ProjectId, tag: &str) -> Result<()> {
        self.is_mine(project)?;
        whole!(self.docs, |t| {
            let d = self.find_tag(&mut t, tag).await?;
            let d = d.ok_or_else(|| no("tag", tag))?;
            let q = Query::of("tags", &*d.id).by("seq");
            let slides: Vec<SlideDoc> = self.docs.find(q).await?;
            let slides: Vec<String> = slides.into_iter().map(|s| s.id).collect();
            t.delete::<TagDoc>(&d.key());
            t.delete::<TagName>(&tag_name(&self.id, &d.name));
            let name = d.name.clone();
            let payload = json!({
                "tag": Tag {
                    id: d.id,
                    name: d.name,
                    description: d.description,
                    colour: d.colour,
                    slide_count: slides.len(),
                    details: d.details,
                },
                "slides": slides,
            });
            self.put_in_trash(&mut t, "tag", &name, payload).await
        })
    }

    async fn tag_slides(
        &self,
        project: &ProjectId,
        slides: &[SlideId],
        add: &[String],
        remove: &[String],
    ) -> Result<()> {
        self.is_mine(project)?;
        whole!(self.docs, |t| {
            let mut on = Vec::new();
            for name in add.iter().filter_map(|n| given(Some(n))) {
                on.push(match self.tag_named(&mut t, name).await? {
                    Some(d) => d.id,
                    None => self.new_tag(&mut t, name)?.id,
                });
            }
            let mut off = Vec::new();
            for name in remove {
                let d = self.tag_named(&mut t, name.trim()).await?;
                off.extend(d.map(|d| d.id));
            }
            self.each_slide(&mut t, slides, |s| {
                for id in &on {
                    if !s.tags.contains(id) {
                        s.tags.push(id.clone());
                    }
                }
                s.tags.retain(|id| !off.contains(id));
                s.details.updated_at = now();
            })
            .await
        })
    }

    // ---- pairs ----

    async fn set_metadata(
        &self,
        project: &ProjectId,
        slides: &[SlideId],
        source: &str,
        pairs: &[(String, String)],
    ) -> Result<()> {
        self.is_mine(project)?;
        whole!(self.docs, |t| {
            self.each_slide(&mut t, slides, |s| s.details.updated_at = now())
                .await?;
            t.load::<PairsDoc>(slides.iter().map(|s| key(&[&self.id, s, source])))
                .await?;
            for s in slides {
                self.change_pairs(&mut t, s, source, |had| set_pairs(had, pairs))
                    .await?;
            }
            Ok(())
        })
    }

    async fn remove_metadata(
        &self,
        project: &ProjectId,
        slides: &[SlideId],
        source: Option<&str>,
        keys: &[String],
    ) -> Result<usize> {
        self.is_mine(project)?;
        whole!(self.docs, |t| {
            self.each_slide(&mut t, slides, |s| s.details.updated_at = now())
                .await?;
            let q = match slides {
                [one] => Query::of("of", self.key(one)),
                _ => self.here(),
            };
            let q = match source {
                Some(s) => q.and("source", s),
                None => q,
            };
            let mut n = 0;
            for p in t.find::<PairsDoc>(q).await? {
                if slides.contains(&p.slide) {
                    n += self
                        .change_pairs(&mut t, &p.slide, &p.source, |had| {
                            had.retain(|(k, _)| !keys.contains(k));
                        })
                        .await?;
                }
            }
            Ok(n)
        })
    }

    async fn replace_metadata_source(
        &self,
        project: &ProjectId,
        source: &str,
        rows: &[(SlideId, Vec<(String, String)>)],
    ) -> Result<()> {
        self.is_mine(project)?;
        let slides: Vec<SlideId> = rows.iter().map(|(s, _)| s.clone()).collect();
        whole!(self.docs, |t| {
            self.each_slide(&mut t, &slides, |s| s.details.updated_at = now())
                .await?;
            // Of two imports at once, one starts again: a mix of both would
            // be neither.
            let p: Option<ContentsDoc> = t.get(&key(&[&self.id])).await?;
            t.put(&p.ok_or_else(|| no("project", project))?)?;
            for p in t
                .find::<PairsDoc>(self.here().and("source", source))
                .await?
            {
                t.delete::<PairsDoc>(&p.key());
                t.drop_text(p.pairs);
            }
            t.load::<PairsDoc>(slides.iter().map(|s| key(&[&self.id, s, source])))
                .await?;
            let mut new: BTreeMap<&str, Vec<(String, String)>> = BTreeMap::new();
            for (s, pairs) in rows {
                set_pairs(new.entry(s).or_default(), pairs);
            }
            for (s, pairs) in new {
                self.change_pairs(&mut t, s, source, |had| *had = pairs)
                    .await?;
            }
            Ok(())
        })
    }

    async fn list_trash(&self, project: &ProjectId) -> Result<Vec<TrashEntry>> {
        self.is_mine(project)?;
        let all: Vec<TrashDoc> = self.docs.find(self.here().by("seq")).await?;
        let mut out = Vec::with_capacity(all.len());
        for e in all {
            let payload = self.docs.read_text(e.payload).await?;
            out.push(TrashEntry {
                id: e.id,
                kind: e.kind,
                name: e.name,
                payload: serde_json::from_str(&payload).unwrap_or(Value::Null),
                deleted_by: e.deleted_by,
                deleted_at: e.deleted_at,
            });
        }
        Ok(out)
    }

    async fn restore(&self, project: &ProjectId, entry: &str) -> Result<Restored> {
        self.is_mine(project)?;
        self.put_back(entry).await
    }

    // ---- registrations between slides ----

    async fn list_registrations(&self, project: &ProjectId) -> Result<Vec<RegistrationRecord>> {
        self.is_mine(project)?;
        steady!({
            let all: Vec<RegistrationDoc> = self.docs.find(self.here().by("seq")).await?;
            let mut out = Vec::with_capacity(all.len());
            for r in all {
                out.push(self.registration(r).await?);
            }
            Ok(out)
        })
    }

    async fn save_registration(
        &self,
        project: &ProjectId,
        record: &RegistrationRecord,
    ) -> Result<RegistrationRecord> {
        self.is_mine(project)?;
        let slides = [record.fixed.clone(), record.moving.clone()];
        let mut stored = record.clone();
        stored.id = String::new();
        let json = json_of(&stored)?;
        let saved = whole!(self.docs, |t| {
            self.both_slides(&mut t, &slides).await?;
            let mut r = if record.id.is_empty() {
                RegistrationDoc {
                    project: self.id.clone(),
                    id: new_id()?,
                    seq: seq(),
                    slides: slides.clone(),
                    record: Text::default(),
                    revision: 0,
                    details: details(&self.by),
                }
            } else {
                let r: Option<RegistrationDoc> = t.get(&self.key(&record.id)).await?;
                r.ok_or_else(|| no("registration", &record.id))?
            };
            r.slides.clone_from(&slides);
            r.revision += 1;
            r.details.updated_at = now();
            let text = t.text("registrations", &json).await?;
            t.drop_text(std::mem::replace(&mut r.record, text));
            t.put(&r)?;
            Ok(r)
        })?;
        self.registration(saved).await
    }

    async fn delete_registration(&self, project: &ProjectId, id: &RegistrationId) -> Result<()> {
        self.is_mine(project)?;
        let at = self.key(id);
        whole!(self.docs, |t| {
            let r: Option<RegistrationDoc> = t.get(&at).await?;
            let r = r.ok_or_else(|| no("registration", id))?;
            t.delete::<RegistrationDoc>(&at);
            t.drop_text(r.record);
            Ok(())
        })
    }

    // ---- patient and sample data ----

    async fn list_clinical(&self, project: &ProjectId) -> Result<Vec<Table>> {
        self.is_mine(project)?;
        steady!({
            let all: Vec<ClinicalDoc> = self.docs.find(self.here().by("seq")).await?;
            let mut out = Vec::with_capacity(all.len());
            for c in all {
                out.push(self.clinical(c.table).await?);
            }
            Ok(out)
        })
    }

    async fn save_clinical(&self, project: &ProjectId, table: &Table) -> Result<Table> {
        self.is_mine(project)?;
        table.check().map_err(PatinaError::Backend)?;
        let at = self.key(&table.id);
        whole!(self.docs, |t| {
            let had: Option<ClinicalDoc> = t.get(&at).await?;
            let old = match &had {
                Some(d) => Some(self.clinical(d.table.clone()).await?),
                None => None,
            };
            let stored = table.stored(old.as_ref(), &self.by, &now());
            let mut doc = had.unwrap_or_else(|| ClinicalDoc {
                project: self.id.clone(),
                id: table.id.clone(),
                seq: seq(),
                table: Text::default(),
            });
            let text = t.text("clinical", &json_of(&stored)?).await?;
            t.drop_text(std::mem::replace(&mut doc.table, text));
            t.put(&doc)?;
            Ok(stored)
        })
    }

    async fn delete_clinical(&self, project: &ProjectId, id: &str) -> Result<()> {
        self.is_mine(project)?;
        let at = self.key(id);
        whole!(self.docs, |t| {
            let d: Option<ClinicalDoc> = t.get(&at).await?;
            let d = d.ok_or_else(|| no("patient data", id))?;
            t.delete::<ClinicalDoc>(&at);
            t.drop_text(d.table);
            Ok(())
        })
    }

    async fn list_scans(&self, project: &ProjectId) -> Result<Vec<ScanSet>> {
        self.is_mine(project)?;
        steady!({
            let all: Vec<ScansDoc> = self.docs.find(self.here().by("seq")).await?;
            let mut out = Vec::with_capacity(all.len());
            for c in all {
                out.push(self.scans(c.set).await?);
            }
            Ok(out)
        })
    }

    async fn save_scans(&self, project: &ProjectId, set: &ScanSet) -> Result<ScanSet> {
        self.is_mine(project)?;
        set.check().map_err(PatinaError::Backend)?;
        let at = self.key(&set.catalog);
        whole!(self.docs, |t| {
            let had: Option<ScansDoc> = t.get(&at).await?;
            let old = match &had {
                Some(d) => Some(self.scans(d.set.clone()).await?),
                None => None,
            };
            let stored = set.stored(old.as_ref(), &self.by, &now());
            let mut doc = had.unwrap_or_else(|| ScansDoc {
                project: self.id.clone(),
                id: set.catalog.clone(),
                seq: seq(),
                set: Text::default(),
            });
            let text = t.text("scans", &json_of(&stored)?).await?;
            t.drop_text(std::mem::replace(&mut doc.set, text));
            t.put(&doc)?;
            Ok(stored)
        })
    }

    async fn delete_scans(&self, project: &ProjectId, catalog: &str) -> Result<()> {
        self.is_mine(project)?;
        let at = self.key(catalog);
        whole!(self.docs, |t| {
            let d: Option<ScansDoc> = t.get(&at).await?;
            let d = d.ok_or_else(|| no("scans of", catalog))?;
            t.delete::<ScansDoc>(&at);
            t.drop_text(d.set);
            Ok(())
        })
    }

    async fn list_check_points(&self, project: &ProjectId) -> Result<Vec<CheckPoints>> {
        self.is_mine(project)?;
        steady!({
            let all: Vec<CheckDoc> = self.docs.find(self.here()).await?;
            let mut out = Vec::with_capacity(all.len());
            for c in all {
                out.push(self.check_points(c).await?);
            }
            Ok(out)
        })
    }

    async fn save_check_points(&self, project: &ProjectId, check: &CheckPoints) -> Result<()> {
        self.is_mine(project)?;
        let json = json_of(&check.points)?;
        whole!(self.docs, |t| {
            let mut c = CheckDoc {
                project: self.id.clone(),
                slides: [check.fixed.clone(), check.moving.clone()],
                points: Text::default(),
                updated_by: self.by.clone(),
                updated_at: now(),
            };
            self.both_slides(&mut t, &c.slides).await?;
            let at = c.key();
            if let Some(old) = t.get::<CheckDoc>(&at).await? {
                t.drop_text(old.points);
                t.delete::<CheckDoc>(&at);
            }
            if !check.points.is_empty() {
                c.points = t.text("check-points", &json).await?;
                t.put(&c)?;
            }
            Ok(())
        })
    }
}

/// Set `pairs`: a key that is there keeps its place.
fn set_pairs(had: &mut Vec<(String, String)>, pairs: &[(String, String)]) {
    for (k, v) in pairs {
        let k = k.trim();
        if k.is_empty() {
            continue;
        }
        match had.iter_mut().find(|(x, _)| x == k) {
            Some((_, old)) => v.clone_into(old),
            None => had.push((k.to_owned(), v.clone())),
        }
    }
}
