//! Who a project is shared with besides its group, and who asked.

use std::collections::HashMap;

use async_trait::async_trait;
use patina_core::{PermissionLevel, Result};
use serde::{Deserialize, Serialize};

use super::{Docs, Query, Row, Tx, key, number, whole};
use crate::db::{ShareRow, ShareTo, now};
use crate::records::{Accounts, ShareRecords};

#[derive(Serialize, Deserialize)]
struct ShareDoc {
    project: String,
    /// `user` or `group`.
    kind: String,
    who: i64,
    /// `None`: asked for, not given.
    level: Option<String>,
    /// The same, to find requests by.
    asked: bool,
    by: String,
    at: String,
}

fn share_key(project: &str, to: ShareTo) -> String {
    let (kind, who) = to.parts();
    key(&[project, kind, &number(who)])
}

impl Row for ShareDoc {
    const KIND: &'static str = "project_share";

    fn key(&self) -> String {
        share_key(&self.project, self.to())
    }
}

impl ShareDoc {
    fn to(&self) -> ShareTo {
        ShareTo::of(&self.kind, self.who)
    }

    fn new(project: &str, to: ShareTo, level: Option<PermissionLevel>, by: &str) -> Self {
        let (kind, who) = to.parts();
        Self {
            project: project.to_owned(),
            kind: kind.to_owned(),
            who,
            level: level.map(|l| l.as_str().to_owned()),
            asked: level.is_none(),
            by: by.to_owned(),
            at: now(),
        }
    }

    fn level(&self) -> Option<PermissionLevel> {
        self.level.as_deref().and_then(PermissionLevel::parse)
    }
}

/// Remove what a deleted project was shared with.
pub(super) async fn unshare_project(t: &mut Tx<'_>, project: &str) -> Result<()> {
    for s in t.find::<ShareDoc>(Query::of("project", project)).await? {
        t.delete::<ShareDoc>(&s.key());
    }
    Ok(())
}

#[async_trait]
impl ShareRecords for Docs {
    async fn set_share(
        &self,
        project: &str,
        to: ShareTo,
        level: PermissionLevel,
        by: &str,
    ) -> Result<()> {
        let s = ShareDoc::new(project, to, Some(level), by);
        whole!(self, |t| { t.put(&s) })
    }

    async fn ask_access(&self, project: &str, user: i64) -> Result<bool> {
        let login = self.user_by_id(user).await?.login;
        let s = ShareDoc::new(project, ShareTo::User(user), None, &login);
        whole!(self, |t| {
            if t.get::<ShareDoc>(&s.key()).await?.is_some() {
                return Ok(false);
            }
            t.put(&s)?;
            Ok(true)
        })
    }

    async fn remove_share(&self, project: &str, to: ShareTo) -> Result<bool> {
        let id = share_key(project, to);
        whole!(self, |t| {
            let was = t.get::<ShareDoc>(&id).await?.is_some();
            t.delete::<ShareDoc>(&id);
            Ok(was)
        })
    }

    async fn shares(&self, project: &str) -> Result<Vec<ShareRow>> {
        let mut all: Vec<ShareDoc> = self.find(Query::of("project", project)).await?;
        all.sort_by(|a, b| (&a.at, &a.kind, a.who).cmp(&(&b.at, &b.kind, b.who)));
        let mut out = Vec::new();
        for s in all {
            let (name, display_name) = match s.to() {
                ShareTo::User(id) => {
                    let u = self.user_by_id(id).await?;
                    (u.login, u.display_name)
                }
                ShareTo::Group(id) => (self.group(id).await?.name, String::new()),
            };
            out.push(ShareRow {
                to: s.to(),
                name,
                display_name,
                level: s.level(),
                by: s.by,
                at: s.at,
            });
        }
        Ok(out)
    }

    async fn shared_level(&self, project: &str, user: i64) -> Result<Option<PermissionLevel>> {
        let all: Vec<ShareDoc> = self.find(Query::of("project", project)).await?;
        let mut best = None;
        for s in &all {
            // A group's members are looked up only where it would change
            // the answer.
            if s.level() > best
                && match s.to() {
                    ShareTo::User(id) => id == user,
                    ShareTo::Group(id) => self.role(id, user).await?.is_some(),
                }
            {
                best = s.level();
            }
        }
        Ok(best)
    }

    async fn access_requests(&self) -> Result<HashMap<String, usize>> {
        let mut out = HashMap::new();
        for s in self.find::<ShareDoc>(Query::of("asked", true)).await? {
            *out.entry(s.project).or_default() += 1;
        }
        Ok(out)
    }
}
