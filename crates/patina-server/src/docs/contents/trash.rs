//! Putting things back from a project's trash.

use patina_core::project::{Restored, TrashedPrediction};
use serde::de::DeserializeOwned;

use super::*;

impl Project {
    pub(super) async fn put_back(&self, entry: &str) -> Result<Restored> {
        let at = self.key(entry);
        whole!(self.docs, |t| {
            let e: Option<TrashDoc> = t.get(&at).await?;
            let mut e = e.ok_or_else(|| no("trash entry", entry))?;
            let payload = self.docs.read_text(e.payload.clone()).await?;
            let payload: Value = serde_json::from_str(&payload).map_err(|x| e.unreadable(x))?;
            let mut out = Restored {
                kind: e.kind.clone(),
                name: e.name.clone(),
                ..Restored::default()
            };
            if e.kind == "annotations" {
                let payload = self.annotations_back(&mut t, &e, payload, &mut out).await?;
                let text = t.text("trash", &payload.to_string()).await?;
                t.drop_text(std::mem::replace(&mut e.payload, text));
                e.deleted_by.clone_from(&self.by);
                e.deleted_at = now();
                t.put(&e)?;
                return Ok(out);
            }
            match &*e.kind {
                "slide" => self.slide_back(&mut t, &mut e, payload, &mut out).await?,
                "dataset" => self.dataset_back(&mut t, &e, &payload, &mut out).await?,
                "tag" => self.tag_back(&mut t, &e, &payload, &mut out).await?,
                TrashedPrediction::KIND => {
                    self.prediction_back(&mut t, &mut e, payload, &mut out)
                        .await?;
                }
                other => {
                    return Err(PatinaError::Unsupported(format!(
                        "putting back a {other:?}"
                    )));
                }
            }
            t.delete::<TrashDoc>(&at);
            t.drop_text(e.payload);
            // Those the slide did not take back.
            let files = [e.thumbnail, e.detections].into_iter().flatten();
            for file in files.chain(e.predictions.into_values().map(|p| p.file)) {
                t.drop_file(file);
            }
            Ok(out)
        })
    }

    /// Change those of an entry's slides that are still here; says how many
    /// are not.
    async fn those_here(
        &self,
        t: &mut Tx<'_>,
        e: &TrashDoc,
        payload: &Value,
        out: &mut Restored,
        mut change: impl FnMut(&mut SlideDoc),
    ) -> Result<()> {
        let slides: Vec<String> = part(e, payload, "slides")?;
        t.load::<SlideDoc>(slides.iter().map(|s| self.key(s)))
            .await?;
        let mut missing = 0;
        for id in &slides {
            match t.get::<SlideDoc>(&self.key(id)).await? {
                Some(mut s) => {
                    change(&mut s);
                    t.put(&s)?;
                }
                None => missing += 1,
            }
        }
        out.no_slides(missing, slides.len());
        Ok(())
    }

    async fn dataset_back(
        &self,
        t: &mut Tx<'_>,
        e: &TrashDoc,
        payload: &Value,
        out: &mut Restored,
    ) -> Result<()> {
        let d: Dataset = part(e, payload, "dataset")?;
        t.put(&DatasetDoc {
            project: self.id.clone(),
            id: d.id.clone(),
            seq: seq(),
            name: d.name,
            description: d.description,
            details: d.details,
        })?;
        self.those_here(t, e, payload, out, |s| add_id(&mut s.datasets, &d.id))
            .await?;
        out.id = d.id;
        Ok(())
    }

    async fn tag_back(
        &self,
        t: &mut Tx<'_>,
        e: &TrashDoc,
        payload: &Value,
        out: &mut Restored,
    ) -> Result<()> {
        let tag: Tag = part(e, payload, "tag")?;
        // Made again meanwhile, it is that tag.
        let id = match self.tag_named(t, &tag.name).await? {
            Some(now) => now.id,
            None => {
                self.name_tag(t, &tag.name, &tag.id)?;
                t.put(&TagDoc {
                    project: self.id.clone(),
                    id: tag.id.clone(),
                    name: tag.name,
                    description: tag.description,
                    colour: tag.colour,
                    details: tag.details,
                })?;
                tag.id
            }
        };
        self.those_here(t, e, payload, out, |s| add_id(&mut s.tags, &id))
            .await?;
        out.id = id;
        Ok(())
    }

    /// Keep a prediction layer that is taken off slide `s`. Sets of cells
    /// don't come here: they are saved and dropped as they change places with
    /// the slide's own.
    pub(super) async fn trash_prediction(
        &self,
        t: &mut Tx<'_>,
        s: &SlideDoc,
        p: Prediction,
    ) -> Result<()> {
        let kept = TrashedPrediction::of(&s.id, &p.summary);
        let id = kept.entry_id();
        // Removed before and saved again as it was.
        if let Some(old) = t.get::<TrashDoc>(&self.key(&id)).await? {
            t.drop_text(old.payload);
            for p in old.predictions.into_values() {
                t.drop_file(p.file);
            }
        }
        let name = format!("{} on {}", p.summary.name, s.name);
        let payload = serde_json::to_value(&kept).map_err(failed)?;
        let entry = self
            .trash_doc(t, TrashedPrediction::KIND, &name, payload)
            .await?;
        t.put(&TrashDoc {
            id,
            predictions: BTreeMap::from([(kept.layer, p)]),
            ..entry
        })
    }

    async fn prediction_back(
        &self,
        t: &mut Tx<'_>,
        e: &mut TrashDoc,
        payload: Value,
        out: &mut Restored,
    ) -> Result<()> {
        let kept: TrashedPrediction =
            serde_json::from_value(payload).map_err(|x| e.unreadable(x))?;
        let Some(mut s) = t.get::<SlideDoc>(&self.key(&kept.slide)).await? else {
            return Err(failed(format!(
                "the slide of \"{}\" is not here any more: put the slide back first",
                e.name
            )));
        };
        if let Some(now) = s.predictions.get(&kept.layer) {
            return Err(failed(format!(
                "the slide has a prediction layer \"{}\" in its place now: remove that one first",
                now.summary.name
            )));
        }
        let layer = e.predictions.remove(&kept.layer);
        let layer = layer.ok_or_else(|| e.unreadable("it has no layer"))?;
        s.predictions.insert(kept.layer, layer);
        t.put(&s)?;
        out.id = kept.slide;
        Ok(())
    }

    /// Annotations that lost their place on a slide to others change places
    /// with them. Returns what the trash has now.
    async fn annotations_back(
        &self,
        t: &mut Tx<'_>,
        e: &TrashDoc,
        mut payload: Value,
        out: &mut Restored,
    ) -> Result<Value> {
        let id: String = part(e, &payload, "slide")?;
        let back: AnnotationSet = part(e, &payload, "annotations")?;
        let Some(mut s) = t.get::<SlideDoc>(&self.key(&id)).await? else {
            return Err(PatinaError::Backend(format!(
                "\"{}\" is not here any more, so there is nothing to put its annotations on",
                e.name
            )));
        };
        let present = self
            .annotations_on(t, &id)
            .await?
            .unwrap_or_else(AnnotationSet::empty);
        self.annotate(t, &mut s, &back.features, present.revision + 1)
            .await?;
        t.put(&s)?;
        payload["annotations"] = serde_json::to_value(&present).map_err(failed)?;
        out.id = id;
        Ok(payload)
    }

    async fn annotations_on(&self, t: &mut Tx<'_>, slide: &str) -> Result<Option<AnnotationSet>> {
        let at = self.text_key(slide, What::Annotations);
        let Some(x) = t.get::<SlideText>(&at).await? else {
            return Ok(None);
        };
        let json = self.docs.read_text(x.text).await?;
        Ok(Some(AnnotationSet {
            revision: x.revision,
            features: serde_json::from_str(&json).unwrap_or(Value::Null),
            others_hidden: false,
        }))
    }

    /// The caller writes the slide.
    async fn annotate(
        &self,
        t: &mut Tx<'_>,
        s: &mut SlideDoc,
        features: &Value,
        revision: u64,
    ) -> Result<()> {
        s.annotation_counts = json_of(&patina_core::geojson::class_counts(features))?;
        let text = features.to_string();
        self.put_text(t, &s.id, What::Annotations, Some(&text), revision)
            .await
    }

    /// A slide, or what the trash has of one that was added again wherever
    /// that has nothing newer.
    async fn slide_back(
        &self,
        t: &mut Tx<'_>,
        e: &mut TrashDoc,
        payload: Value,
        out: &mut Restored,
    ) -> Result<()> {
        let kept: TrashedSlide = serde_json::from_value(payload).map_err(|x| e.unreadable(x))?;
        let old = &kept.slide;
        let shows = key(&[&self.id, &old.uri]);
        let again = match t.get::<SlideUri>(&shows).await? {
            Some(u) => t.get::<SlideDoc>(&self.key(&u.slide)).await?,
            None => None,
        };
        let mut s = match again {
            Some(s) => s,
            None => {
                // Nobody else gets its id, so this can only be missing.
                t.load::<SlideDoc>([self.key(&old.id)]).await?;
                t.put(&SlideUri {
                    project: self.id.clone(),
                    uri: old.uri.clone(),
                    slide: old.id.clone(),
                })?;
                self.as_it_was(&kept)?
            }
        };
        let id = s.id.clone();
        out.id.clone_from(&id);

        for name in &old.tags {
            let tag = match self.tag_named(t, name).await? {
                Some(d) => d.id,
                None => self.new_tag(t, name)?.id,
            };
            add_id(&mut s.tags, &tag);
        }
        for d in &kept.datasets {
            match t.get::<DatasetDoc>(&self.key(&d.id)).await? {
                Some(_) => add_id(&mut s.datasets, &d.id),
                None => out.no_dataset(&d.name),
            }
        }
        // Entries of older versions have ids only.
        if kept.datasets.is_empty() {
            for d in &old.datasets {
                if t.get::<DatasetDoc>(&self.key(d)).await?.is_some() {
                    add_id(&mut s.datasets, d);
                }
            }
        }
        let mut pairs: BTreeMap<&str, Vec<(String, String)>> = BTreeMap::new();
        for kv in &old.metadata {
            let of = pairs.entry(&kv.source).or_default();
            of.push((kv.key.clone(), kv.value.clone()));
        }
        for (source, back) in pairs {
            self.change_pairs(t, &id, source, |had| {
                for (k, v) in back {
                    if !had.iter().any(|(x, _)| *x == k) {
                        had.push((k, v));
                    }
                }
            })
            .await?;
        }
        if s.thumbnail.is_none() {
            s.thumbnail = e.thumbnail.take();
        }
        if s.detections.is_none() {
            s.detections = e.detections.take();
        }
        if s.predictions.is_empty() {
            s.predictions = std::mem::take(&mut e.predictions);
        }
        let has = |x: &Option<SlideText>| x.is_some();
        if let Some(display) = &kept.display {
            let there = t.get(&self.text_key(&id, What::Display)).await?;
            if !has(&there) {
                let json = json_of(display)?;
                self.put_text(t, &id, What::Display, Some(&json), 0).await?;
            }
        }
        if let Some(notes) = &kept.notes {
            let there = t.get(&self.text_key(&id, What::Notes)).await?;
            if !has(&there) {
                let set: Option<NoteSet> = serde_json::from_str(notes).ok();
                s.notes = json_of(&set.map_or_else(Tally::default, |n| n.tally()))?;
                s.noted = true;
                self.put_text(t, &id, What::Notes, Some(notes), 0).await?;
            }
        }
        if let Some(back) = kept.annotations.as_ref().filter(|a| a.revision > 0) {
            self.annotations_or_swap(t, &mut s, back, out).await?;
        }
        t.put(&s)?;
        self.link_again(t, &id, &kept, out).await?;
        self.note_change(t).await
    }

    /// A removed slide's own record.
    fn as_it_was(&self, kept: &TrashedSlide) -> Result<SlideDoc> {
        let s = kept.slide.clone();
        Ok(SlideDoc {
            project: self.id.clone(),
            id: s.id,
            seq: seq(),
            name: s.name,
            description: s.description,
            uri: s.uri,
            reader: s.reader,
            series: s.series,
            pixel_size: s.pixel_size,
            file_pixel_size: kept
                .file_pixel_size
                .or(s.pixel_size.filter(|_| !s.pixel_size_overridden)),
            pixel_size_overridden: s.pixel_size_overridden,
            channel_names: s.channel_names,
            datasets: Vec::new(),
            tags: Vec::new(),
            annotation_counts: "{}".into(),
            notes: json_of(&Tally::default())?,
            noted: false,
            thumbnail: None,
            detections: None,
            predictions: BTreeMap::new(),
            details: s.details,
        })
    }

    /// The slide's annotations from before, unless it has others by now:
    /// then they stay in the trash, to change places with those.
    async fn annotations_or_swap(
        &self,
        t: &mut Tx<'_>,
        s: &mut SlideDoc,
        back: &AnnotationSet,
        out: &mut Restored,
    ) -> Result<()> {
        let empty = |f: &Value| f["features"].as_array().is_none_or(Vec::is_empty);
        match self.annotations_on(t, &s.id).await? {
            None => self.annotate(t, s, &back.features, back.revision).await,
            Some(new) if new.features == back.features || empty(&back.features) => Ok(()),
            Some(new) if empty(&new.features) => {
                self.annotate(t, s, &back.features, new.revision + 1).await
            }
            Some(_) => {
                out.kept_annotations();
                let payload = json!({ "slide": s.id, "annotations": back });
                self.put_in_trash(t, "annotations", &s.name, payload).await
            }
        }
    }

    /// Register a slide to the others again as it was.
    async fn link_again(
        &self,
        t: &mut Tx<'_>,
        id: &str,
        kept: &TrashedSlide,
        out: &mut Restored,
    ) -> Result<()> {
        let me = &kept.slide.id;
        let here = |x: &String| if x == me { id.to_owned() } else { x.clone() };
        for r in &kept.registrations {
            let slides = [here(&r.fixed), here(&r.moving)];
            let other = if r.fixed == *me { &r.moving } else { &r.fixed };
            if t.get::<SlideDoc>(&self.key(other)).await?.is_none() {
                if !self.hand_over(t, other, "registrations", r).await? {
                    out.no_registration();
                }
                continue;
            }
            self.both_slides(t, &slides).await?;
            let mut stored = r.clone();
            stored.id = String::new();
            [stored.fixed, stored.moving] = slides.clone();
            let record = t.text("registrations", &json_of(&stored)?).await?;
            t.put(&RegistrationDoc {
                project: self.id.clone(),
                id: r.id.clone(),
                seq: seq(),
                slides,
                record,
                revision: r.revision,
                details: Details {
                    created_by: r.created_by.clone(),
                    created_at: r.created_at.clone(),
                    updated_at: r.updated_at.clone(),
                },
            })?;
        }
        for c in &kept.check_points {
            let slides = [here(&c.fixed), here(&c.moving)];
            let other = if c.fixed == *me { &c.moving } else { &c.fixed };
            if t.get::<SlideDoc>(&self.key(other)).await?.is_none() {
                self.hand_over(t, other, "check_points", c).await?;
                continue;
            }
            self.both_slides(t, &slides).await?;
            let mut doc = CheckDoc {
                project: self.id.clone(),
                slides,
                points: Text::default(),
                updated_by: self.by.clone(),
                updated_at: now(),
            };
            if t.get::<CheckDoc>(&doc.key()).await?.is_none() {
                doc.points = t.text("check-points", &json_of(&c.points)?).await?;
                t.put(&doc)?;
            }
        }
        Ok(())
    }

    /// `other`, which a registration links a slide to, may be in the trash
    /// itself: leave the link there, for when it is put back. False if it is
    /// not there either.
    async fn hand_over(
        &self,
        t: &mut Tx<'_>,
        other: &str,
        list: &str,
        link: &impl Serialize,
    ) -> Result<bool> {
        for e in t.find::<TrashDoc>(self.here().by("seq")).await? {
            if e.kind != "slide" {
                continue;
            }
            // What this put there before counts too.
            let Some(mut e) = t.get::<TrashDoc>(&e.key()).await? else {
                continue;
            };
            let text = self.docs.read_text(e.payload.clone()).await?;
            let mut payload: Value = serde_json::from_str(&text).map_err(|x| e.unreadable(x))?;
            if payload["slide"]["id"] != other {
                continue;
            }
            let link = serde_json::to_value(link).map_err(failed)?;
            match payload[list].as_array_mut() {
                Some(all) => all.push(link),
                None => payload[list] = json!([link]),
            }
            let text = t.text("trash", &payload.to_string()).await?;
            t.drop_text(std::mem::replace(&mut e.payload, text));
            t.put(&e)?;
            return Ok(true);
        }
        Ok(false)
    }
}

fn part<T: DeserializeOwned>(e: &TrashDoc, payload: &Value, name: &str) -> Result<T> {
    serde_json::from_value(payload[name].clone()).map_err(|x| e.unreadable(x))
}

fn add_id(ids: &mut Vec<String>, id: &str) {
    if !ids.iter().any(|x| x == id) {
        ids.push(id.to_owned());
    }
}
