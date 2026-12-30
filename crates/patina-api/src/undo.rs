//! Changes to a project that can be undone.
//!
//! A command that changes a project hands [`Viewer::remember`](crate::Viewer::remember)
//! the [`ProjectEdit`]s that take the change back. Making one gives the edit
//! that takes *it* back, so redo needs nothing more.

use patina_core::clinical::Table;
use patina_core::prediction::PredictionLayer;
use patina_core::project::{ProjectId, ProjectStore, SlideId, SlideUpdate};
use patina_core::{DisplaySettings, PatinaError, Result, TrashEntry};

/// The values of one key-value source on some slides: what to set, and what
/// is there now. `None` is no value.
#[derive(Debug, Clone, PartialEq)]
pub struct Values {
    pub slides: Vec<SlideId>,
    pub source: String,
    /// The key, the value to set, and the value it has now.
    pub keys: Vec<(String, Option<String>, Option<String>)>,
}

/// One prediction layer of a slide: what to save, and what is there now.
#[derive(Debug, Clone, PartialEq)]
pub struct LayerEdit {
    pub slide: SlideId,
    /// The slide's name, to say which one was left alone.
    pub name: String,
    pub id: String,
    /// The stored bytes, or `None` to remove the layer.
    pub to: Option<Vec<u8>>,
    /// What it says now ([`PredictionLayer::content_fingerprint`]), or
    /// `None` where there is none.
    pub now: Option<String>,
}

/// Most memory that layers kept for Redo may take.
const LAYER_BYTES: usize = 256 << 20;

/// What a stored layer says ([`PredictionLayer::content_fingerprint`]):
/// other colours are no change.
fn content(bytes: &[u8]) -> Option<String> {
    let s = PredictionLayer::decode_summary(bytes).ok()?;
    Some(s.content)
}

/// What an edit deletes. It goes to the trash, from which undo takes it.
#[derive(Debug, Clone, PartialEq)]
pub enum Thing {
    Dataset(String),
    /// By name.
    Tag(String),
    Slides(Vec<SlideId>),
}

#[derive(Debug, Clone, PartialEq)]
pub enum ProjectEdit {
    /// Tags put on some slides and taken off others: `(slide, tag)`.
    Tags {
        add: Vec<(SlideId, String)>,
        remove: Vec<(SlideId, String)>,
        /// Tags this change made: deleted once no slide has them.
        made: Vec<String>,
    },
    /// Slides put in and taken out of a dataset.
    Members {
        dataset: String,
        add: Vec<SlideId>,
        remove: Vec<SlideId>,
    },
    Project {
        name: Option<String>,
        description: Option<String>,
    },
    Dataset {
        id: String,
        name: Option<String>,
        description: Option<String>,
    },
    Tag {
        name: String,
        to: Option<String>,
        description: Option<String>,
        colour: Option<Option<String>>,
    },
    Slide {
        id: SlideId,
        update: SlideUpdate,
    },
    Values(Vec<Values>),
    /// Saved display settings: the slide, those to save, those it has now.
    Displays(Vec<(SlideId, Option<DisplaySettings>, Option<DisplaySettings>)>),
    /// Tables of patients or samples to store, or with `None` to remove.
    Clinical(Vec<(String, Option<Table>)>),
    /// Prediction layers, on any of the project's slides. One that someone
    /// changed since is left as it is.
    Predictions(Vec<LayerEdit>),
    Delete(Thing),
    /// Take entries out of the trash, each with the id its slide or dataset
    /// had.
    Restore(Vec<(String, String)>),
}

/// What making an edit came to.
#[derive(Debug, Clone, PartialEq)]
pub struct Made {
    /// The edit that takes this one back.
    pub back: ProjectEdit,
    /// Slides and datasets that have another id now: `(before, after)`.
    pub renamed: Vec<(String, String)>,
    /// What could not come back out of the trash.
    pub left_out: Vec<String>,
}

fn swap(id: &mut String, before: &str, after: &str) {
    if id == before {
        after.clone_into(id);
    }
}

impl ProjectEdit {
    /// `before` came back from the trash as `after`.
    pub fn rename(&mut self, before: &str, after: &str) {
        let each = |ids: &mut Vec<SlideId>| ids.iter_mut().for_each(|i| swap(i, before, after));
        match self {
            Self::Tags { add, remove, .. } => {
                for (i, _) in add.iter_mut().chain(remove) {
                    swap(i, before, after);
                }
            }
            Self::Members {
                dataset,
                add,
                remove,
            } => {
                swap(dataset, before, after);
                each(add);
                each(remove);
            }
            Self::Dataset { id, .. }
            | Self::Slide { id, .. }
            | Self::Delete(Thing::Dataset(id)) => swap(id, before, after),
            Self::Values(v) => v.iter_mut().for_each(|v| each(&mut v.slides)),
            Self::Displays(d) => d.iter_mut().for_each(|(i, ..)| swap(i, before, after)),
            Self::Delete(Thing::Slides(ids)) => each(ids),
            Self::Predictions(l) => l.iter_mut().for_each(|l| swap(&mut l.slide, before, after)),
            Self::Project { .. }
            | Self::Clinical(_)
            | Self::Tag { .. }
            | Self::Delete(Thing::Tag(_))
            | Self::Restore(_) => {}
        }
    }

    /// Slides this takes out of the project.
    pub fn removes(&self) -> &[SlideId] {
        match self {
            Self::Delete(Thing::Slides(ids)) => ids,
            _ => &[],
        }
    }

    /// Make the edit.
    pub async fn make(&self, store: &dyn ProjectStore, p: &ProjectId) -> Result<Made> {
        let (mut renamed, mut left_out) = (Vec::new(), Vec::new());
        let back = match self {
            Self::Tags { add, remove, made } => {
                for (slides, tag) in by_tag(add) {
                    store.tag_slides(p, &slides, &[tag], &[]).await?;
                }
                for (slides, tag) in by_tag(remove) {
                    store.tag_slides(p, &slides, &[], &[tag]).await?;
                }
                if !made.is_empty() {
                    for t in store.list_tags(p).await? {
                        if t.slide_count == 0 && made.contains(&t.name) {
                            // Not everyone who may tag slides may delete a
                            // tag; then it stays, on no slide.
                            let _ = store.delete_tag(p, &t.name).await;
                        }
                    }
                }
                Self::Tags {
                    add: remove.clone(),
                    remove: add.clone(),
                    made: made.clone(),
                }
            }
            Self::Members {
                dataset,
                add,
                remove,
            } => {
                if !add.is_empty() {
                    store.link_slides(p, dataset, add).await?;
                }
                if !remove.is_empty() {
                    store.unlink_slides(p, dataset, remove).await?;
                }
                Self::Members {
                    dataset: dataset.clone(),
                    add: remove.clone(),
                    remove: add.clone(),
                }
            }
            Self::Project { name, description } => {
                let back = self.now(store, p).await?;
                store
                    .update_project(p, name.clone(), description.clone())
                    .await?;
                back
            }
            Self::Dataset {
                id,
                name,
                description,
            } => {
                let back = self.now(store, p).await?;
                store
                    .update_dataset(p, id, name.clone(), description.clone())
                    .await?;
                back
            }
            Self::Tag {
                name,
                to,
                description,
                colour,
            } => {
                let back = self.now(store, p).await?;
                store
                    .update_tag(p, name, to.clone(), description.clone(), colour.clone())
                    .await?;
                back
            }
            Self::Slide { id, update } => {
                let back = self.now(store, p).await?;
                store.update_slide(p, id, update.clone()).await?;
                back
            }
            Self::Values(values) => {
                for v in values {
                    let set: Vec<(String, String)> = v
                        .keys
                        .iter()
                        .filter_map(|(k, to, _)| Some((k.clone(), to.clone()?)))
                        .collect();
                    let gone: Vec<String> = v
                        .keys
                        .iter()
                        .filter(|(_, to, _)| to.is_none())
                        .map(|(k, ..)| k.clone())
                        .collect();
                    if !set.is_empty() {
                        store.set_metadata(p, &v.slides, &v.source, &set).await?;
                    }
                    if !gone.is_empty() {
                        store
                            .remove_metadata(p, &v.slides, Some(&v.source), &gone)
                            .await?;
                    }
                }
                let mut back = values.clone();
                for (_, to, now) in back.iter_mut().flat_map(|v| &mut v.keys) {
                    std::mem::swap(to, now);
                }
                Self::Values(back)
            }
            Self::Displays(d) => {
                for (id, to, _) in d {
                    store
                        .save_display(p, std::slice::from_ref(id), to.as_ref())
                        .await?;
                }
                Self::Displays(
                    d.iter()
                        .map(|(i, to, now)| (i.clone(), now.clone(), to.clone()))
                        .collect(),
                )
            }
            Self::Clinical(tables) => {
                let now = store.list_clinical(p).await?;
                let mut back = Vec::new();
                for (id, to) in tables {
                    let had = now.iter().find(|t| &t.id == id).cloned();
                    match to {
                        Some(t) => {
                            store.save_clinical(p, t).await?;
                        }
                        None if had.is_some() => store.delete_clinical(p, id).await?,
                        None => {}
                    }
                    back.push((id.clone(), had));
                }
                Self::Clinical(back)
            }
            Self::Predictions(layers) => {
                let (mut back, mut held) = (Vec::new(), 0);
                for l in layers {
                    let had = store.load_prediction(p, &l.slide, &l.id).await;
                    let had = match had {
                        Ok(h) => h,
                        // The slide itself may be gone.
                        Err(PatinaError::NotFound(_)) => {
                            left_out.push(format!("{} is not there any more", l.name));
                            continue;
                        }
                        Err(e) => return Err(e),
                    };
                    if had.as_deref().map(content) != l.now.clone().map(Some) {
                        left_out.push(format!("A layer on {} was changed since and stays", l.name));
                        continue;
                    }
                    let to = l.to.clone();
                    store.save_prediction(p, &l.slide, &l.id, to).await?;
                    held += had.as_ref().map_or(0, Vec::len);
                    if held > LAYER_BYTES {
                        back.clear();
                        continue;
                    }
                    back.push(LayerEdit {
                        slide: l.slide.clone(),
                        name: l.name.clone(),
                        id: l.id.clone(),
                        to: had,
                        now: l.to.as_deref().and_then(content),
                    });
                }
                if held > LAYER_BYTES {
                    left_out.push("The layers are too large to be put back with Redo".into());
                }
                Self::Predictions(back)
            }
            Self::Delete(thing) => {
                match thing {
                    Thing::Dataset(id) => store.delete_dataset(p, id).await?,
                    Thing::Tag(name) => store.delete_tag(p, name).await?,
                    Thing::Slides(ids) => {
                        store.remove_slides(p, ids).await?;
                    }
                }
                thing.in_trash(store, p).await?
            }
            Self::Restore(entries) => {
                let mut slides = Vec::new();
                let mut thing = None;
                for (entry, had) in entries {
                    let r = store.restore(p, entry).await?;
                    if &r.id != had && r.kind != "tag" {
                        renamed.push((had.clone(), r.id.clone()));
                    }
                    left_out.extend(r.left_out);
                    match &*r.kind {
                        "slide" => slides.push(r.id),
                        "tag" => thing = Some(Thing::Tag(r.name)),
                        _ => thing = Some(Thing::Dataset(r.id)),
                    }
                }
                Self::Delete(thing.unwrap_or(Thing::Slides(slides)))
            }
        };
        Ok(Made {
            back,
            renamed,
            left_out,
        })
    }

    /// For an edit of names and the like: the edit that sets the same
    /// fields to what they are now.
    pub async fn now(&self, store: &dyn ProjectStore, p: &ProjectId) -> Result<Self> {
        let gone =
            |what: &str| PatinaError::NotFound(format!("the {what}, which is not there any more"));
        Ok(match self {
            Self::Project { name, description } => {
                let i = store
                    .project_info(p)
                    .await?
                    .ok_or_else(|| gone("project"))?;
                Self::Project {
                    name: name.as_ref().map(|_| i.name),
                    description: description.as_ref().map(|_| i.description),
                }
            }
            Self::Dataset {
                id,
                name,
                description,
            } => {
                let d = store.list_datasets(p).await?;
                let d = d.into_iter().find(|d| &d.id == id);
                let d = d.ok_or_else(|| gone("dataset"))?;
                Self::Dataset {
                    id: id.clone(),
                    name: name.as_ref().map(|_| d.name),
                    description: description.as_ref().map(|_| d.description),
                }
            }
            Self::Tag {
                name,
                to,
                description,
                colour,
            } => {
                let t = store.list_tags(p).await?;
                let Some(t) = t.into_iter().find(|t| &t.name == name) else {
                    // Editing a tag that is not there makes it.
                    return Ok(Self::Delete(Thing::Tag(
                        to.clone().unwrap_or_else(|| name.clone()),
                    )));
                };
                Self::Tag {
                    name: to.clone().unwrap_or_else(|| name.clone()),
                    to: to.as_ref().map(|_| t.name),
                    description: description.as_ref().map(|_| t.description),
                    colour: colour.as_ref().map(|_| t.colour),
                }
            }
            Self::Slide { id, update } => {
                let s = store.get_slide(p, id).await?;
                let own = s.pixel_size_overridden;
                Self::Slide {
                    id: id.clone(),
                    update: SlideUpdate {
                        name: update.name.as_ref().map(|_| s.name),
                        description: update.description.as_ref().map(|_| s.description),
                        pixel_size: update.pixel_size.map(|_| s.pixel_size.filter(|_| own)),
                        channel_names: update.channel_names.as_ref().map(|_| s.channel_names),
                        ..Default::default()
                    },
                }
            }
            other => other.clone(),
        })
    }
}

impl Thing {
    /// The edit that takes this out of the trash, where it was just put.
    pub async fn in_trash(&self, store: &dyn ProjectStore, p: &ProjectId) -> Result<ProjectEdit> {
        let trash = store.list_trash(p).await?;
        // The newest of those that fit: the list may be in any order.
        let find = |fits: &dyn Fn(&TrashEntry) -> bool, id: &str| {
            trash
                .iter()
                .filter(|t| fits(t))
                .max_by(|a, b| {
                    let n = |t: &TrashEntry| t.id.parse::<u64>().ok();
                    (&a.deleted_at, n(a)).cmp(&(&b.deleted_at, n(b)))
                })
                .map(|t| (t.id.clone(), id.to_owned()))
        };
        let entries: Option<Vec<_>> = match self {
            Self::Dataset(id) => find(
                &|t| t.kind == "dataset" && t.payload["dataset"]["id"] == **id,
                id,
            )
            .map(|e| vec![e]),
            Self::Tag(name) => find(&|t| t.kind == "tag" && &t.name == name, name).map(|e| vec![e]),
            Self::Slides(ids) => ids
                .iter()
                .map(|id| {
                    find(
                        &|t| t.kind == "slide" && t.payload["slide"]["id"] == **id,
                        id,
                    )
                })
                .collect(),
        };
        entries
            .map(ProjectEdit::Restore)
            .ok_or_else(|| PatinaError::NotFound("what was deleted, in the trash".into()))
    }
}

/// `(slide, tag)` pairs as one list of slides for each tag.
fn by_tag(pairs: &[(SlideId, String)]) -> Vec<(Vec<SlideId>, String)> {
    let mut out: Vec<(Vec<SlideId>, String)> = Vec::new();
    for (s, t) in pairs {
        match out.iter_mut().find(|(_, x)| x == t) {
            Some((slides, _)) => slides.push(s.clone()),
            None => out.push((vec![s.clone()], t.clone())),
        }
    }
    out
}
