//! Projects read independently (see `reading_db.rs`).

use std::collections::HashMap;

use async_trait::async_trait;
use patina_core::Result;
use serde::{Deserialize, Serialize};

use super::{Docs, Query, Row, Tx, key, number, whole};
use crate::db::{DoneRow, Independent, now};
use crate::records::{Accounts, ReadingRecords};

#[derive(Serialize, Deserialize)]
struct IndependentDoc {
    project: String,
    since: String,
    by: String,
}

impl Row for IndependentDoc {
    const KIND: &'static str = "independent_reading";

    fn key(&self) -> String {
        key(&[&self.project])
    }
}

#[derive(Serialize, Deserialize)]
struct DoneDoc {
    project: String,
    slide: String,
    user: i64,
    at: String,
}

fn done_key(project: &str, slide: &str, user: i64) -> String {
    key(&[project, slide, &number(user)])
}

impl Row for DoneDoc {
    const KIND: &'static str = "reading_done";

    fn key(&self) -> String {
        done_key(&self.project, &self.slide, self.user)
    }
}

/// Forget that a project is read independently, and who finished what.
pub(super) async fn remove_project(t: &mut Tx<'_>, project: &str) -> Result<()> {
    t.delete::<IndependentDoc>(&key(&[project]));
    for d in t.find::<DoneDoc>(Query::of("project", project)).await? {
        t.delete::<DoneDoc>(&d.key());
    }
    Ok(())
}

#[async_trait]
impl ReadingRecords for Docs {
    async fn independent(&self, project: &str) -> Result<Option<Independent>> {
        let d: Option<IndependentDoc> = self.get(&key(&[project])).await?;
        Ok(d.map(|d| Independent {
            since: d.since,
            by: d.by,
        }))
    }

    async fn set_independent(&self, project: &str, by: Option<&str>) -> Result<()> {
        whole!(self, |t| {
            let Some(by) = by else {
                return remove_project(&mut t, project).await;
            };
            if t.get::<IndependentDoc>(&key(&[project])).await?.is_none() {
                t.put(&IndependentDoc {
                    project: project.to_owned(),
                    since: now(),
                    by: by.to_owned(),
                })?;
            }
            Ok(())
        })
    }

    async fn finish_reading(&self, project: &str, slide: &str, user: i64) -> Result<bool> {
        let id = done_key(project, slide, user);
        whole!(self, |t| {
            if t.get::<DoneDoc>(&id).await?.is_some() {
                return Ok(false);
            }
            t.put(&DoneDoc {
                project: project.to_owned(),
                slide: slide.to_owned(),
                user,
                at: now(),
            })?;
            Ok(true)
        })
    }

    async fn finished_reading(&self, project: &str, slide: Option<&str>) -> Result<Vec<DoneRow>> {
        let mut people: HashMap<i64, (String, String)> = HashMap::new();
        let mut out = Vec::new();
        for d in self.find::<DoneDoc>(Query::of("project", project)).await? {
            if slide.is_some_and(|s| s != d.slide) {
                continue;
            }
            if let std::collections::hash_map::Entry::Vacant(e) = people.entry(d.user) {
                let u = self.user_by_id(d.user).await?;
                e.insert((u.login, u.display_name));
            }
            let (login, display_name) = people[&d.user].clone();
            out.push(DoneRow {
                slide: d.slide,
                login,
                display_name,
                at: d.at,
            });
        }
        out.sort_by(|a, b| (&a.at, &a.slide, &a.login).cmp(&(&b.at, &b.slide, &b.login)));
        Ok(out)
    }
}
