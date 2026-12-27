//! What is new since a person's last visit (see `news_db.rs`).

use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, HashMap};

use async_trait::async_trait;
use patina_core::Result;
use serde::{Deserialize, Serialize};

use super::{Docs, Query, Row, Tx, key, number, whole};
use crate::db::{Changed, NewsRow, now};
use crate::records::{Accounts, NewsRecords};

/// The most slides of one project a person's visits are kept for, so that
/// the document stays small.
const VISITS: usize = 5000;

#[derive(Serialize, Deserialize)]
struct ChangeDoc {
    project: String,
    slide: String,
    user: i64,
    what: String,
    at: String,
}

impl Row for ChangeDoc {
    const KIND: &'static str = "slide_change";

    fn key(&self) -> String {
        key(&[&self.project, &self.slide, &number(self.user), &self.what])
    }
}

/// One person's visits to the slides of one project.
#[derive(Serialize, Deserialize)]
struct VisitsDoc {
    user: i64,
    project: String,
    /// By slide: when they last had it open.
    slides: BTreeMap<String, String>,
}

fn visits_key(user: i64, project: &str) -> String {
    key(&[&number(user), project])
}

impl Row for VisitsDoc {
    const KIND: &'static str = "slide_visits";

    fn key(&self) -> String {
        visits_key(self.user, &self.project)
    }
}

/// Forget a deleted project's changes and visits.
pub(super) async fn remove_project(t: &mut Tx<'_>, project: &str) -> Result<()> {
    for c in t.find::<ChangeDoc>(Query::of("project", project)).await? {
        t.delete::<ChangeDoc>(&c.key());
    }
    for v in t.find::<VisitsDoc>(Query::of("project", project)).await? {
        t.delete::<VisitsDoc>(&v.key());
    }
    Ok(())
}

#[async_trait]
impl NewsRecords for Docs {
    async fn slide_changed(
        &self,
        project: &str,
        slide: &str,
        user: i64,
        what: Changed,
    ) -> Result<()> {
        let c = ChangeDoc {
            project: project.to_owned(),
            slide: slide.to_owned(),
            user,
            what: what.as_str().to_owned(),
            at: now(),
        };
        whole!(self, |t| { t.put(&c) })
    }

    async fn slide_opened(&self, user: i64, project: &str, slide: &str) -> Result<Option<String>> {
        let id = visits_key(user, project);
        whole!(self, |t| {
            let v: Option<VisitsDoc> = t.get(&id).await?;
            let mut v = v.unwrap_or_else(|| VisitsDoc {
                user,
                project: project.to_owned(),
                slides: BTreeMap::new(),
            });
            let last = v.slides.insert(slide.to_owned(), now());
            if v.slides.len() > VISITS
                && let Some(oldest) = v
                    .slides
                    .iter()
                    .min_by(|a, b| a.1.cmp(b.1))
                    .map(|(s, _)| s.clone())
            {
                v.slides.remove(&oldest);
            }
            t.put(&v)?;
            Ok(last)
        })
    }

    async fn slide_left(&self, user: i64, project: &str, slide: &str) -> Result<()> {
        let id = visits_key(user, project);
        whole!(self, |t| {
            if let Some(mut v) = t.get::<VisitsDoc>(&id).await?
                && let Some(visit) = v.slides.get_mut(slide)
            {
                *visit = now();
                t.put(&v)?;
            }
            Ok(())
        })
    }

    async fn news(&self, user: i64) -> Result<HashMap<String, Vec<NewsRow>>> {
        let mut out = HashMap::new();
        let mut people: HashMap<i64, (String, String)> = HashMap::new();
        for v in self.find::<VisitsDoc>(Query::of("user", user)).await? {
            let mut rows = Vec::new();
            for c in self
                .find::<ChangeDoc>(Query::of("project", &*v.project))
                .await?
            {
                if c.user == user || v.slides.get(&c.slide).is_some_and(|s| c.at <= *s) {
                    continue;
                }
                let (login, display_name) = match people.entry(c.user) {
                    Entry::Occupied(e) => e.get().clone(),
                    Entry::Vacant(e) => {
                        let u = self.user_by_id(c.user).await?;
                        e.insert((u.login, u.display_name)).clone()
                    }
                };
                rows.push(NewsRow {
                    project: c.project,
                    slide: c.slide,
                    login,
                    display_name,
                    what: c.what,
                    at: c.at,
                });
            }
            if rows.is_empty() {
                continue;
            }
            rows.sort_by(|a, b| {
                b.at.cmp(&a.at)
                    .then_with(|| (&a.slide, &a.login, &a.what).cmp(&(&b.slide, &b.login, &b.what)))
            });
            out.insert(v.project, rows);
        }
        Ok(out)
    }
}
