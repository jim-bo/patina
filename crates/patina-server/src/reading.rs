//! Reading independently: in a project that has this on, nobody who may
//! annotate sees what others outlined or wrote on a slide until they say
//! they have finished it; then they see everyone else who has finished too.
//!
//! Hiding is done here, on the way out ([`Sight`]), so no client can show
//! what it was not sent. It is a light form of blinding for everyday
//! projects: what the people whose work it is did elsewhere (a tag, a
//! workflow's answers, an export) is not hidden. A reader study
//! (`studies.rs`) blinds strictly.
//!
//! What was on a slide before it was turned on stays visible, so that
//! someone can first outline where to look. So does what a dataset, slide QC
//! or Trident outlined, which is nobody's reading.

use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use axum::extract::{Path as UrlPath, State};
use axum::http::HeaderMap;
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use patina_core::notes::NoteSet;
use patina_core::{Access, Action, Slide, SlideQuery};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::agents::Ai;
use crate::annotations::{features, id_of, owner_of, patina_field};
use crate::db::User;
#[allow(unused_imports)]
use crate::error::ErrorBody;
use crate::error::{ApiError, ApiResult};
use crate::server::{AGENT_HEADER, Caller, Handle, Server, St, p_id};
use crate::shares::Person;

/// What of others' work on one slide someone may see.
#[derive(Debug, Clone, Default)]
pub(crate) struct Sight {
    /// Since when it is read independently; `None` hides nothing.
    since: Option<String>,
    me: String,
    /// Who has finished the slide.
    done: HashSet<String>,
}

impl Sight {
    /// Whether what `who` made at `at` is hidden.
    pub(crate) fn hides(&self, who: Option<&str>, at: Option<&str>) -> bool {
        let (Some(since), Some(who), Some(at)) = (&self.since, who, at) else {
            return false;
        };
        who != self.me && at >= since.as_str() && !(self.finished() && self.done.contains(who))
    }

    fn finished(&self) -> bool {
        self.done.contains(&self.me)
    }

    /// The project is read independently, by this person too.
    pub(crate) fn applies(&self) -> bool {
        self.since.is_some()
    }

    /// Others' work is hidden until this person finishes.
    pub(crate) fn reading(&self) -> bool {
        self.since.is_some() && !self.finished()
    }

    /// Whether this person may see where `who` looks and points: that says
    /// what they outline. Someone who can only view sees the outlines, so
    /// where they look is hidden too.
    pub(crate) fn shows_screen_of(&self, who: &str) -> bool {
        self.since.is_none() || who == self.me || self.finished() && self.done.contains(who)
    }

    pub(crate) fn hides_feature(&self, f: &Value) -> bool {
        let p = &f["properties"];
        let nobodys =
            p["catalogLayer"].is_string() || p["qc"] == true || p.get("trident").is_some();
        !nobodys && self.hides(owner_of(f), patina_field(f, "created"))
    }

    /// A slide's annotations without the hidden ones, and those.
    pub(crate) fn split(&self, mut all: Value) -> (Value, Vec<Value>) {
        let mut hidden = Vec::new();
        if self.since.is_some()
            && let Some(list) = all["features"].as_array_mut()
        {
            let (gone, kept) = std::mem::take(list)
                .into_iter()
                .partition(|f| self.hides_feature(f));
            hidden = gone;
            *list = kept;
        }
        (all, hidden)
    }

    /// What this person sends to be saved, ready to be checked against what
    /// they can see: a new shape is made now, whatever its file says, or an
    /// old date would show it to everyone.
    pub(crate) fn sent(&self, seen: &Value, hidden: &[Value], mut new: Value) -> Value {
        if self.since.is_none() {
            return new;
        }
        let ids = |l: &[Value]| -> HashSet<String> {
            l.iter().filter_map(id_of).map(str::to_owned).collect()
        };
        let (seen, hidden) = (ids(features(seen)), ids(hidden));
        if let Some(list) = new["features"].as_array_mut() {
            list.retain(|f| !id_of(f).is_some_and(|i| hidden.contains(i)));
            for f in list {
                if !id_of(f).is_some_and(|i| seen.contains(i))
                    && let Some(p) = f.pointer_mut("/properties/patina")
                    && let Some(p) = p.as_object_mut()
                {
                    p.remove("created");
                }
            }
        }
        new
    }

    /// The notes this person may see.
    pub(crate) fn notes(&self, mut set: NoteSet) -> NoteSet {
        if self.since.is_none() {
            return set;
        }
        // Notes from before accounts were kept are from before this, too.
        set.notes
            .retain(|n| !self.hides(n.user.as_deref(), n.created.as_deref()));
        let left: HashSet<&str> = set.notes.iter().map(|n| n.session.as_str()).collect();
        set.sessions.retain(|s| {
            left.contains(s.id.as_str()) || !self.hides(Some(&s.user), s.started.as_deref())
        });
        set
    }
}

impl Server {
    /// What `user` may see of others' work on a slide. Someone who can't
    /// annotate reads nothing themselves, so nothing is hidden from them.
    pub(crate) async fn sight(
        &self,
        user: &User,
        access: &Access,
        p: &str,
        s: &str,
    ) -> ApiResult<Sight> {
        if !access.allows(Action::Annotate) {
            return Ok(Sight::default());
        }
        let Some(on) = self.db.independent(p).await? else {
            return Ok(Sight::default());
        };
        let done = self.db.finished_reading(p, Some(s)).await?;
        Ok(Sight {
            since: Some(on.since),
            me: user.login.clone(),
            done: done.into_iter().map(|d| d.login).collect(),
        })
    }

    /// Take from `slides` the counts that say what others did on those
    /// `user` has yet to finish.
    pub(crate) async fn uncounted(
        &self,
        user: &User,
        access: &Access,
        p: &str,
        slides: &mut [Slide],
    ) -> ApiResult<()> {
        if !access.allows(Action::Annotate) || self.db.independent(p).await?.is_none() {
            return Ok(());
        }
        let done: HashSet<String> = self
            .db
            .finished_reading(p, None)
            .await?
            .into_iter()
            .filter(|d| d.login == user.login)
            .map(|d| d.slide)
            .collect();
        for s in slides.iter_mut().filter(|s| !done.contains(&s.id)) {
            s.annotation_counts.clear();
            s.notes = Default::default();
        }
        Ok(())
    }

    /// What may be seen of a slide has changed, and open windows load a
    /// newer revision only: keep the same annotations and notes as a new
    /// one. `sight` is what `user`, who caused it, sees.
    async fn shown_anew(
        &self,
        h: &Handle,
        user: &User,
        s: &String,
        sight: &Sight,
    ) -> ApiResult<()> {
        let (pid, p) = (p_id(h), h.id.as_str());
        let now = h.store.load_annotations(&pid, s).await?;
        if !features(&now.features).is_empty() {
            let text = now.features.to_string();
            let (seen, _) = sight.split(now.features.clone());
            let revision = h
                .store
                .save_annotations(&pid, s, now.features, now.revision)
                .await?;
            let n = features(&seen).len();
            self.db
                .add_revision(p, s, revision, &user.login, None, n, &text)
                .await?;
            self.prune_revisions(p, s).await;
            let what = json!({ "what": "annotations", "revision": revision });
            self.notify_changed(p, s, what).await;
        }
        if let Some(json) = h.store.load_notes(&pid, s).await? {
            let mut set = NoteSet::decode(&json).map_err(ApiError::internal)?;
            set.rev += 1;
            h.store.save_notes(&pid, s, Some(set.encode())).await?;
            let what = json!({ "what": "notes", "rev": set.rev });
            self.notify_changed(p, s, what).await;
        }
        Ok(())
    }
}

/// Someone who finished a slide.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct Finished {
    pub user: Person,
    pub at: String,
}

/// Whether a project is read independently, and who finished what.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct Reading {
    pub on: bool,
    /// Since when; what was there before, everyone sees.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<String>,
    /// The login of who turned it on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    /// May you turn it on and off?
    pub may_change: bool,
    /// Do you read here, so that others' work is hidden from you?
    pub reads: bool,
    /// By slide id: who has finished it, the first one first.
    pub finished: BTreeMap<String, Vec<Finished>>,
}

async fn reading_of(st: &Server, access: &Access, p: &str) -> ApiResult<Reading> {
    let on = st.db.independent(p).await?;
    let mut finished: BTreeMap<String, Vec<Finished>> = BTreeMap::new();
    if on.is_some() {
        for d in st.db.finished_reading(p, None).await? {
            finished.entry(d.slide).or_default().push(Finished {
                user: Person {
                    login: d.login,
                    display_name: d.display_name,
                },
                at: d.at,
            });
        }
    }
    let (since, by) = on.map(|o| (o.since, o.by)).unzip();
    Ok(Reading {
        on: since.is_some(),
        since,
        by,
        may_change: access.allows(Action::Manage),
        reads: access.allows(Action::Annotate),
        finished,
    })
}

/// What a person decides about their own reading, an agent doesn't.
pub(crate) fn in_person(headers: &HeaderMap, ai: Option<Extension<Ai>>) -> ApiResult<()> {
    if ai.is_some() || headers.contains_key(AGENT_HEADER) {
        return Err(ApiError::forbidden(
            "an agent can't do this; a person does it in Patina",
        ));
    }
    Ok(())
}

#[utoipa::path(
    get,
    path = "/api/v1/projects/{p}/reading",
    tag = "projects",
    summary = "Whether a project is read independently, and who finished which slide",
    params(("p" = String, Path, description = "Project id")),
    responses((status = 200, body = Reading), (status = 401, description = "Not signed in", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn state(
    State(st): St,
    c: Caller,
    UrlPath(p): UrlPath<String>,
) -> ApiResult<Json<Reading>> {
    let (_, access, _) = st.visible(&c.user, &p).await?;
    Ok(Json(reading_of(&st, &access, &p).await?))
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct SetReading {
    on: bool,
}

#[utoipa::path(
    put,
    path = "/api/v1/projects/{p}/reading",
    tag = "projects",
    summary = "Read a project independently, or stop (its owner, group owners)",
    description = "While it is on, whoever may annotate sees others' new annotations and notes on a slide only after finishing it. Turning it off shows everyone everything and forgets who finished. Refused for agents.",
    params(("p" = String, Path, description = "Project id")),
    request_body = SetReading,
    responses((status = 200, body = Reading), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn set(
    State(st): St,
    c: Caller,
    UrlPath(p): UrlPath<String>,
    headers: HeaderMap,
    ai: Option<Extension<Ai>>,
    Json(b): Json<SetReading>,
) -> ApiResult<Json<Reading>> {
    in_person(&headers, ai)?;
    let (h, _g, access) = st.writable(&c.user, &p, Action::Manage).await?;
    if st.db.independent(&p).await?.is_some() != b.on {
        let by = b.on.then_some(c.user.login.as_str());
        st.db.set_independent(&p, by).await?;
        if !b.on {
            for s in h
                .store
                .query_slides(&p_id(&h), &SlideQuery::default())
                .await?
            {
                if !s.annotation_counts.is_empty() || s.notes != Default::default() {
                    st.shown_anew(&h, &c.user, &s.id, &Sight::default()).await?;
                }
            }
        }
        let detail = json!({ "on": b.on });
        st.here.rules_changed();
        st.audit(&c.user, "independent_reading", Some(&p), None, detail)
            .await;
    }
    Ok(Json(reading_of(&st, &access, &p).await?))
}

#[utoipa::path(
    post,
    path = "/api/v1/projects/{p}/slides/{s}/finish",
    tag = "projects",
    summary = "You have finished reading this slide: see what others who finished it did",
    description = "Can't be taken back, because what others did has then been seen. Refused for agents, and in a project that isn't read independently.",
    params(("p" = String, Path, description = "Project id"), ("s" = String, Path, description = "Slide id")),
    responses((status = 200, body = Reading), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn finish(
    State(st): St,
    c: Caller,
    UrlPath((p, s)): UrlPath<(String, String)>,
    headers: HeaderMap,
    ai: Option<Extension<Ai>>,
) -> ApiResult<Json<Reading>> {
    in_person(&headers, ai)?;
    let (h, _g, access) = st.writable(&c.user, &p, Action::Annotate).await?;
    let pid = p_id(&h);
    h.store.get_slide(&pid, &s).await?;
    if st.db.independent(&p).await?.is_none() {
        return Err(ApiError::bad("this project isn't read independently"));
    }
    if st.db.finish_reading(&p, &s, c.user.id).await? {
        st.here.rules_changed();
        st.audit(&c.user, "reading_finished", Some(&p), Some(&s), json!({}))
            .await;
        let sight = st.sight(&c.user, &access, &p, &s).await?;
        st.shown_anew(&h, &c.user, &s, &sight).await?;
    }
    Ok(Json(reading_of(&st, &access, &p).await?))
}

pub fn routes() -> Router<Arc<Server>> {
    Router::new()
        .route("/api/v1/projects/{p}/reading", get(state).put(set))
        .route("/api/v1/projects/{p}/slides/{s}/finish", post(finish))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sight(me: &str, done: &[&str]) -> Sight {
        Sight {
            since: Some("2026-01-02T00:00:00Z".into()),
            me: me.into(),
            done: done.iter().map(|d| (*d).to_owned()).collect(),
        }
    }

    #[test]
    fn hidden_until_both_have_finished() {
        let new = Some("2026-01-02T00:00:00Z");
        let old = Some("2026-01-01T23:59:59Z");
        assert!(sight("ann", &[]).hides(Some("ben"), new));
        assert!(sight("ann", &["ben"]).hides(Some("ben"), new));
        assert!(sight("ann", &["ann"]).hides(Some("ben"), new));
        assert!(!sight("ann", &["ann", "ben"]).hides(Some("ben"), new));
        assert!(!sight("ann", &[]).hides(Some("ann"), new));
        assert!(!sight("ann", &[]).hides(Some("ben"), old));
        assert!(!sight("ann", &[]).hides(None, new));
        assert!(!Sight::default().hides(Some("ben"), new));
    }

    #[test]
    fn what_nobody_read_is_shown() {
        let shape = |more: Value| {
            let mut p = json!({"patina": {"owner": "ben", "created": "2026-02-01T00:00:00Z"}});
            p.as_object_mut()
                .unwrap()
                .extend(more.as_object().unwrap().clone());
            json!({"id": "x", "properties": p})
        };
        let s = sight("ann", &[]);
        assert!(s.hides_feature(&shape(json!({}))));
        assert!(!s.hides_feature(&shape(json!({"qc": true}))));
        assert!(!s.hides_feature(&shape(json!({"catalogLayer": "c/l"}))));
    }
}
