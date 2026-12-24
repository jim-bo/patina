//! The access log: a chain of entries, whose end is one document.

use async_trait::async_trait;
use patina_core::Result;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{Docs, Query, Row, key, number, whole};
use crate::access_log::{AccessEntry, Filter};
use crate::records::AccessRecords;

#[derive(Serialize, Deserialize)]
struct AccessDoc {
    id: i64,
    at: String,
    actor: String,
    /// In lower case, to find it by.
    actor_key: String,
    session: String,
    address: Option<String>,
    client: Option<String>,
    agent: bool,
    action: String,
    project: Option<String>,
    target: Option<String>,
    image: Option<String>,
    /// The target and the image, to find it by either.
    about: Vec<String>,
    /// JSON.
    detail: String,
    hash: String,
}

impl Row for AccessDoc {
    const KIND: &'static str = "access";

    fn key(&self) -> String {
        number(self.id)
    }
}

impl From<AccessEntry> for AccessDoc {
    fn from(e: AccessEntry) -> Self {
        let mut about: Vec<String> = [&e.target, &e.image]
            .into_iter()
            .flatten()
            .cloned()
            .collect();
        about.dedup();
        Self {
            id: e.id,
            at: e.at,
            actor_key: e.actor.to_lowercase(),
            actor: e.actor,
            session: e.session,
            address: e.address,
            client: e.client,
            agent: e.agent,
            action: e.action,
            project: e.project,
            target: e.target,
            image: e.image,
            about,
            detail: e.detail.to_string(),
            hash: e.hash,
        }
    }
}

impl From<AccessDoc> for AccessEntry {
    fn from(d: AccessDoc) -> Self {
        Self {
            id: d.id,
            at: d.at,
            actor: d.actor,
            session: d.session,
            address: d.address,
            client: d.client,
            agent: d.agent,
            action: d.action,
            project: d.project,
            target: d.target,
            image: d.image,
            // An edit that breaks the JSON must break the chain, not reading.
            detail: serde_json::from_str(&d.detail).unwrap_or(Value::String(d.detail)),
            hash: d.hash,
        }
    }
}

/// The last entry. Whoever adds one changes this, so of two who follow the
/// same entry only one gets through.
#[derive(Default, Serialize, Deserialize)]
struct End {
    id: i64,
    hash: String,
}

impl End {
    const ID: &str = "access";
}

impl Row for End {
    const KIND: &'static str = "access_end";

    fn key(&self) -> String {
        Self::ID.to_owned()
    }
}

/// How far a log has been copied to `[access_log] export_dir`.
#[derive(Serialize, Deserialize)]
struct Shipped {
    log: String,
    id: i64,
}

impl Row for Shipped {
    const KIND: &'static str = "shipped";

    fn key(&self) -> String {
        key(&[&self.log])
    }
}

fn query(f: &Filter) -> Query {
    let mut q = Query::all();
    if let Some(p) = &f.project {
        q = q.and("project", &**p);
    }
    if let Some(a) = &f.actor {
        q = q.and("actor_key", a.to_lowercase());
    }
    if let Some(a) = &f.action {
        q = q.and("action", &**a);
    }
    if let Some(t) = &f.target {
        q = q.and("about", &**t);
    }
    if let Some(s) = &f.since {
        q = q.from("at", &**s);
    }
    if let Some(u) = &f.until {
        q = q.below("at", &**u);
    }
    if let Some(b) = f.before {
        q = q.below("id", b);
    }
    q
}

#[async_trait]
impl AccessRecords for Docs {
    async fn append(&self, entry: AccessEntry) -> Result<AccessEntry> {
        let _turn = self.logs[1].lock().await;
        whole!(self, |t| {
            let end: End = t.get(End::ID).await?.unwrap_or_default();
            let mut e = entry.clone();
            e.id = end.id + 1;
            e.at = crate::db::now();
            e.hash = e.hash_after(&end.hash);
            t.put(&End {
                id: e.id,
                hash: e.hash.clone(),
            })?;
            t.put(&AccessDoc::from(e.clone()))?;
            Ok(e)
        })
    }

    async fn newest(&self, f: &Filter, limit: usize) -> Result<Vec<AccessEntry>> {
        let all: Vec<AccessDoc> = self.find(query(f).latest("id").limit(limit)).await?;
        Ok(all.into_iter().map(Into::into).collect())
    }

    async fn after(&self, f: &Filter, id: i64, limit: usize) -> Result<Vec<AccessEntry>> {
        let q = query(f).above("id", id).by("id").limit(limit);
        let all: Vec<AccessDoc> = self.find(q).await?;
        Ok(all.into_iter().map(Into::into).collect())
    }

    async fn shipped(&self, log: &str) -> Result<i64> {
        let s: Option<Shipped> = self.get(&key(&[log])).await?;
        Ok(s.map_or(0, |s| s.id))
    }

    async fn set_shipped(&self, log: &str, id: i64) -> Result<()> {
        let new = Shipped {
            log: log.to_owned(),
            id,
        };
        whole!(self, |t| { t.put(&new) })
    }
}
