//! People, groups, sign-ins, projects, annotation history, the log of
//! changes, guests and AI connections.

use std::collections::HashMap;

use async_trait::async_trait;
use patina_core::time::{now_secs, rfc3339};
use patina_core::{GroupRole, PatinaError, PermissionLevel, Result, RevisionInfo};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{Docs, Query, Row, Text, Tx, failed, key, number, seq, steady, whole};
use crate::db::{
    AiConnection, AiToken, AuditEntry, Group, Member, Membership, NewAiConnection, PhiFlag,
    ProjectRow, RECENT_KEPT, User, now, parse_role, plain_login, role_str,
};
use crate::records::{Accounts, AiRecords, GuestRecords};

/// A sign-in's or a project's last use is written at most this often. Every
/// request would otherwise write, which costs money and makes requests wait
/// for each other.
const NOTE_USE_SECS: i64 = 60;

#[derive(Serialize, Deserialize)]
struct UserDoc {
    id: i64,
    login: String,
    login_key: String,
    display_name: String,
    password_hash: Option<String>,
    /// The single sign-on identity, as the id of its [`Name`].
    oidc: Option<String>,
    admin: bool,
    admin_managed_by: Option<String>,
    disabled: bool,
    created_at: String,
    /// Set for a guest.
    guest_since: Option<String>,
    personal_group: Option<i64>,
    /// Versions of the terms of use accepted, and when.
    terms: Vec<(String, String)>,
    /// What is kept for them encrypted, by name.
    #[serde(default)]
    secrets: Vec<(String, String)>,
}

impl Row for UserDoc {
    const KIND: &'static str = "user";

    fn key(&self) -> String {
        number(self.id)
    }
}

impl UserDoc {
    fn user(&self) -> User {
        User {
            id: self.id,
            login: self.login.clone(),
            display_name: self.display_name.clone(),
            admin: self.admin,
            disabled: self.disabled,
        }
    }
}

/// A name in use: its id says whose, so nobody else can have it.
#[derive(Serialize, Deserialize)]
struct Name {
    name: String,
    of: i64,
}

impl Row for Name {
    const KIND: &'static str = "name";

    fn key(&self) -> String {
        self.name.clone()
    }
}

impl Name {
    fn login(login: &str, of: i64) -> Self {
        Self {
            name: key(&["login", &login.to_lowercase()]),
            of,
        }
    }

    fn group(name: &str, of: i64) -> Self {
        Self {
            name: key(&["group", &name.to_lowercase()]),
            of,
        }
    }

    fn oidc(issuer: &str, subject: &str, of: i64) -> Self {
        Self {
            name: key(&["oidc", issuer, subject]),
            of,
        }
    }
}

#[derive(Serialize, Deserialize)]
struct TokenDoc {
    hash: String,
    user: i64,
    name: String,
    seq: i64,
    created_at: String,
    /// Seconds since 1970, of its last use as far as it was noted.
    last_used: Option<i64>,
    created: i64,
    expires_at: Option<String>,
    idle_secs: Option<i64>,
    /// It would never end by itself.
    endless: bool,
    /// The AI connection it belongs to.
    ai: Option<i64>,
}

impl Row for TokenDoc {
    const KIND: &'static str = "token";

    fn key(&self) -> String {
        self.hash.clone()
    }
}

#[derive(Serialize, Deserialize)]
struct GroupDoc {
    id: i64,
    name: String,
    name_key: String,
    description: String,
    level: String,
    created_at: String,
    /// The person whose own group it is.
    personal: Option<i64>,
}

impl Row for GroupDoc {
    const KIND: &'static str = "grp";

    fn key(&self) -> String {
        number(self.id)
    }
}

impl GroupDoc {
    fn group(&self) -> Group {
        Group {
            id: self.id,
            name: self.name.clone(),
            description: self.description.clone(),
            level: PermissionLevel::parse(&self.level).unwrap_or(PermissionLevel::Private),
        }
    }
}

#[derive(Serialize, Deserialize)]
struct MemberDoc {
    group: i64,
    user: i64,
    role: String,
    managed_by: Option<String>,
}

fn member_key(group: i64, user: i64) -> String {
    key(&[&number(group), &number(user)])
}

impl Row for MemberDoc {
    const KIND: &'static str = "member";

    fn key(&self) -> String {
        member_key(self.group, self.user)
    }
}

#[derive(Serialize, Deserialize)]
struct ProjectDoc {
    uuid: String,
    group: i64,
    owner: i64,
    file: String,
    seq: i64,
    created_at: String,
    /// When it was last used, as far as that was noted.
    active: Option<i64>,
}

impl Row for ProjectDoc {
    const KIND: &'static str = "project";

    fn key(&self) -> String {
        key(&[&self.uuid])
    }
}

impl ProjectDoc {
    fn last_activity(&self) -> String {
        self.active.map_or_else(|| self.created_at.clone(), rfc3339)
    }
}

/// The slides one person opened lately, newest first.
#[derive(Serialize, Deserialize)]
struct RecentDoc {
    user: i64,
    /// `(project, slide, at)`.
    opens: Vec<(String, String, String)>,
    /// The projects among them, to find this by.
    projects: Vec<String>,
}

impl Row for RecentDoc {
    const KIND: &'static str = "recent";

    fn key(&self) -> String {
        number(self.user)
    }
}

impl RecentDoc {
    fn list_projects(&mut self) {
        self.projects = self.opens.iter().map(|o| o.0.clone()).collect();
        self.projects.sort_unstable();
        self.projects.dedup();
    }
}

#[derive(Serialize, Deserialize)]
struct RevisionDoc {
    /// The slide, as `key(project, slide)`.
    of: String,
    revision: i64,
    saved_by: String,
    saved_at: String,
    features: usize,
    via: Option<String>,
    #[serde(default)]
    geojson: Text,
}

fn revision_key(of: &str, revision: i64) -> String {
    key(&[of, &number(revision)])
}

impl Row for RevisionDoc {
    const KIND: &'static str = "annotation_revision";

    fn key(&self) -> String {
        revision_key(&self.of, self.revision)
    }
}

#[derive(Serialize, Deserialize)]
struct UsageDoc {
    login: String,
    project: String,
    slide: String,
    bytes: i64,
}

impl Row for UsageDoc {
    const KIND: &'static str = "annotation_usage";

    fn key(&self) -> String {
        key(&[&self.login, &self.project, &self.slide])
    }
}

#[derive(Serialize, Deserialize)]
struct AuditDoc {
    id: i64,
    at: String,
    actor: String,
    action: String,
    project: Option<String>,
    target: Option<String>,
    /// JSON, as text: a database limits how deep a document goes and which
    /// names its fields have.
    detail: String,
}

impl Row for AuditDoc {
    const KIND: &'static str = "audit";

    fn key(&self) -> String {
        number(self.id)
    }
}

impl From<AuditDoc> for AuditEntry {
    fn from(d: AuditDoc) -> Self {
        Self {
            id: d.id,
            at: d.at,
            actor: d.actor,
            action: d.action,
            project: d.project,
            target: d.target,
            detail: serde_json::from_str(&d.detail).unwrap_or_default(),
        }
    }
}

#[derive(Serialize, Deserialize)]
struct AiDoc {
    id: i64,
    #[serde(flatten)]
    said: NewAiConnectionDoc,
    added_by: String,
    added_at: String,
    ended_by: Option<String>,
    ended_at: Option<String>,
}

/// [`NewAiConnection`], which refuses fields it does not know and so cannot
/// be read back out of a larger document.
#[derive(Serialize, Deserialize)]
struct NewAiConnectionDoc {
    name: String,
    service: String,
    agreement: String,
    approved_by: String,
    note: String,
    expires_at: Option<String>,
}

impl Row for AiDoc {
    const KIND: &'static str = "ai_connection";

    fn key(&self) -> String {
        number(self.id)
    }
}

impl AiDoc {
    fn active(&self) -> bool {
        self.ended_at.is_none() && self.said.expires_at.as_ref().is_none_or(|e| *e > now())
    }
}

fn no_user(id: impl std::fmt::Display) -> PatinaError {
    PatinaError::NotFound(format!("user {id}"))
}

fn no_group(id: impl std::fmt::Display) -> PatinaError {
    PatinaError::NotFound(format!("group {id}"))
}

fn secs() -> i64 {
    now_secs().unwrap_or(0)
}

fn token(user: i64, hash: &str, name: &str) -> TokenDoc {
    TokenDoc {
        hash: hash.to_owned(),
        user,
        name: name.to_owned(),
        seq: seq(),
        created_at: now(),
        last_used: None,
        created: secs(),
        expires_at: None,
        idle_secs: None,
        endless: false,
        ai: None,
    }
}

impl Docs {
    async fn user_doc(&self, id: i64) -> Result<UserDoc> {
        self.get(&number(id)).await?.ok_or_else(|| no_user(id))
    }

    async fn user_by(&self, q: Query) -> Result<Option<UserDoc>> {
        Ok(self.find(q.limit(1)).await?.pop())
    }

    /// Change a user who is there; one who is not stays away.
    async fn change_user(
        &self,
        id: i64,
        change: impl Fn(&mut UserDoc) + Send + Sync,
    ) -> Result<()> {
        whole!(self, |t| {
            if let Some(mut u) = t.get::<UserDoc>(&number(id)).await? {
                change(&mut u);
                t.put(&u)?;
            }
            Ok(())
        })
    }

    async fn put_member(&self, m: MemberDoc) -> Result<()> {
        whole!(self, |t| {
            // A role is given only to someone, in something.
            t.get::<UserDoc>(&number(m.user))
                .await?
                .ok_or_else(|| no_user(m.user))?;
            t.get::<GroupDoc>(&number(m.group))
                .await?
                .ok_or_else(|| no_group(m.group))?;
            t.put(&m)
        })
    }

    async fn new_token(&self, token: TokenDoc) -> Result<()> {
        whole!(self, |t| {
            let user = number(token.user);
            t.get::<UserDoc>(&user)
                .await?
                .ok_or_else(|| no_user(token.user))?;
            // Whoever ends this person's sign-ins now must see this one too.
            t.hold::<UserDoc>(&user);
            if t.get::<TokenDoc>(&token.hash).await?.is_some() {
                return Err(failed("this token is in use"));
            }
            t.put(&token)
        })
    }

    async fn project_rows(&self, docs: Vec<ProjectDoc>) -> Result<Vec<ProjectRow>> {
        let users = self.get_all::<UserDoc>(docs.iter().map(|p| number(p.owner)));
        let groups = self.get_all::<GroupDoc>(docs.iter().map(|p| number(p.group)));
        let (users, groups) = (users.await?, groups.await?);
        docs.into_iter()
            .map(|p| {
                let owner = users
                    .get(&number(p.owner))
                    .ok_or_else(|| no_user(p.owner))?;
                let group = groups
                    .get(&number(p.group))
                    .ok_or_else(|| no_group(p.group))?;
                Ok(ProjectRow {
                    uuid: p.uuid,
                    group: group.group(),
                    owner: owner.login.clone(),
                    file: p.file,
                })
            })
            .collect()
    }

    async fn usage(&self, login: &str) -> Result<Vec<UsageDoc>> {
        self.find(Query::of("login", login)).await
    }

    async fn ai_docs(&self, docs: Vec<AiDoc>) -> Result<Vec<AiConnection>> {
        let mut out = Vec::with_capacity(docs.len());
        for c in docs {
            let mut tokens: Vec<TokenDoc> = self.find(Query::of("ai", c.id)).await?;
            tokens.sort_by_key(|t| t.seq);
            let users = self
                .get_all::<UserDoc>(tokens.iter().map(|t| number(t.user)))
                .await?;
            out.push(AiConnection {
                id: c.id,
                active: c.active(),
                name: c.said.name,
                service: c.said.service,
                agreement: c.said.agreement,
                approved_by: c.said.approved_by,
                note: c.said.note,
                added_by: c.added_by,
                added_at: c.added_at,
                expires_at: c.said.expires_at,
                ended_by: c.ended_by,
                ended_at: c.ended_at,
                tokens: tokens
                    .into_iter()
                    .filter_map(|t| {
                        Some(AiToken {
                            login: users.get(&number(t.user))?.login.clone(),
                            created_at: t.created_at,
                            last_used_at: t.last_used.map(rfc3339),
                            expires_at: t.expires_at,
                        })
                    })
                    .collect(),
            });
        }
        Ok(out)
    }
}

/// Give `name` to `of`, taking it back from `old`, if nobody has it.
async fn rename(t: &mut Tx<'_>, name: Name, old: Option<String>, taken: String) -> Result<()> {
    if let Some(n) = t.get::<Name>(&name.name).await?
        && n.of != name.of
    {
        return Err(PatinaError::Backend(taken));
    }
    if let Some(old) = old.filter(|o| *o != name.name) {
        t.delete::<Name>(&old);
    }
    t.put(&name)
}

#[async_trait]
impl Accounts for Docs {
    // ---- users ----

    async fn user_count(&self) -> Result<i64> {
        Ok(self.count::<UserDoc>(Query::all()).await? as i64)
    }

    async fn create_user(
        &self,
        login: &str,
        display_name: &str,
        password_hash: Option<&str>,
        admin: bool,
    ) -> Result<User> {
        let login = plain_login(login)?;
        whole!(self, |t| {
            let id = t.next("user").await?;
            let taken = format!("a user {login} already exists");
            rename(&mut t, Name::login(login, id), None, taken).await?;
            let u = UserDoc {
                id,
                login: login.to_owned(),
                login_key: login.to_lowercase(),
                display_name: display_name.to_owned(),
                password_hash: password_hash.map(str::to_owned),
                oidc: None,
                admin,
                admin_managed_by: None,
                disabled: false,
                created_at: now(),
                guest_since: None,
                personal_group: None,
                terms: Vec::new(),
                secrets: Vec::new(),
            };
            t.put(&u)?;
            Ok(u.user())
        })
    }

    async fn user_by_id(&self, id: i64) -> Result<User> {
        Ok(self.user_doc(id).await?.user())
    }

    async fn user_by_login(&self, login: &str) -> Result<User> {
        let u = self
            .user_by(Query::of("login_key", login.to_lowercase()))
            .await?;
        Ok(u.ok_or_else(|| no_user(login))?.user())
    }

    async fn list_users(&self) -> Result<Vec<User>> {
        let mut all: Vec<UserDoc> = self.find(Query::all()).await?;
        all.sort_by(|a, b| a.login_key.cmp(&b.login_key));
        Ok(all.iter().map(UserDoc::user).collect())
    }

    async fn password_hash(&self, login: &str) -> Result<Option<(User, Option<String>)>> {
        let u = self
            .user_by(Query::of("login_key", login.to_lowercase()))
            .await?;
        Ok(u.map(|u| (u.user(), u.password_hash)))
    }

    async fn set_password_hash(&self, user: i64, hash: &str, keep: Option<&str>) -> Result<()> {
        whole!(self, |t| {
            let Some(mut u) = t.get::<UserDoc>(&number(user)).await? else {
                return Ok(());
            };
            u.password_hash = Some(hash.to_owned());
            t.put(&u)?;
            for old in t.find::<TokenDoc>(Query::of("user", user)).await? {
                if Some(&*old.hash) != keep {
                    t.delete::<TokenDoc>(&old.hash);
                }
            }
            Ok(())
        })
    }

    async fn end_endless_tokens(&self) -> Result<usize> {
        whole!(self, |t| {
            let all: Vec<TokenDoc> = t.find(Query::of("endless", true)).await?;
            for old in &all {
                t.delete::<TokenDoc>(&old.hash);
            }
            Ok(all.len())
        })
    }

    async fn set_disabled(&self, user: i64, disabled: bool) -> Result<()> {
        whole!(self, |t| {
            let Some(mut u) = t.get::<UserDoc>(&number(user)).await? else {
                return Ok(());
            };
            u.disabled = disabled;
            t.put(&u)?;
            if disabled {
                for old in t.find::<TokenDoc>(Query::of("user", user)).await? {
                    t.delete::<TokenDoc>(&old.hash);
                }
            }
            Ok(())
        })
    }

    // ---- single sign-on ----

    async fn user_by_oidc(&self, issuer: &str, subject: &str) -> Result<Option<User>> {
        let name = Name::oidc(issuer, subject, 0).name;
        let u = self.user_by(Query::of("oidc", name)).await?;
        Ok(u.map(|u| u.user()))
    }

    async fn login_exists(&self, login: &str) -> Result<bool> {
        let name = Name::login(login, 0).name;
        Ok(self.get::<Name>(&name).await?.is_some())
    }

    async fn link_oidc(&self, user: i64, issuer: &str, subject: &str) -> Result<()> {
        whole!(self, |t| {
            let Some(mut u) = t.get::<UserDoc>(&number(user)).await? else {
                return Ok(());
            };
            let name = Name::oidc(issuer, subject, user);
            let old = u.oidc.replace(name.name.clone());
            let taken = "another user already has this sign-in".to_owned();
            rename(&mut t, name, old, taken).await?;
            t.put(&u)
        })
    }

    async fn set_display_name(&self, user: i64, name: &str) -> Result<()> {
        self.change_user(user, |u| name.clone_into(&mut u.display_name))
            .await
    }

    async fn admin_managed_by(&self, user: i64) -> Result<Option<String>> {
        Ok(self.user_doc(user).await?.admin_managed_by)
    }

    async fn set_admin(&self, user: i64, admin: bool, managed_by: Option<&str>) -> Result<()> {
        self.change_user(user, |u| {
            u.admin = admin;
            u.admin_managed_by = managed_by.map(str::to_owned);
        })
        .await
    }

    async fn membership(
        &self,
        group: i64,
        user: i64,
    ) -> Result<Option<(GroupRole, Option<String>)>> {
        let m: Option<MemberDoc> = self.get(&member_key(group, user)).await?;
        Ok(m.map(|m| (parse_role(&m.role), m.managed_by)))
    }

    async fn set_managed_member(
        &self,
        group: i64,
        user: i64,
        role: GroupRole,
        provider: &str,
    ) -> Result<()> {
        self.put_member(MemberDoc {
            group,
            user,
            role: role_str(role).to_owned(),
            managed_by: Some(provider.to_owned()),
        })
        .await
    }

    async fn managed_groups(&self, user: i64, provider: &str) -> Result<Vec<i64>> {
        let all: Vec<MemberDoc> = self.find(Query::of("user", user)).await?;
        let mut ids: Vec<i64> = all
            .into_iter()
            .filter(|m| m.managed_by.as_deref() == Some(provider))
            .map(|m| m.group)
            .collect();
        ids.sort_unstable();
        Ok(ids)
    }

    // ---- tokens ----

    async fn add_token(&self, user: i64, hash: &str, name: &str) -> Result<()> {
        self.add_session(user, hash, name, None, None).await
    }

    async fn add_session(
        &self,
        user: i64,
        hash: &str,
        name: &str,
        expires_at: Option<&str>,
        idle_secs: Option<u64>,
    ) -> Result<()> {
        self.new_token(TokenDoc {
            expires_at: expires_at.map(str::to_owned),
            idle_secs: idle_secs.map(|s| i64::try_from(s).unwrap_or(i64::MAX)),
            endless: expires_at.is_none() && idle_secs.is_none(),
            ..token(user, hash, name)
        })
        .await
    }

    async fn token_known(&self, hash: &str) -> Result<bool> {
        Ok(self.get::<TokenDoc>(hash).await?.is_some())
    }

    async fn user_for_token(&self, hash: &str) -> Result<Option<User>> {
        let mut t = self.begin();
        let Some(mut token) = t.get::<TokenDoc>(hash).await? else {
            return Ok(None);
        };
        let unused = secs() - token.last_used.unwrap_or(token.created);
        if token.expires_at.as_ref().is_some_and(|e| *e <= now())
            || token.idle_secs.is_some_and(|idle| unused >= idle)
        {
            return Ok(None);
        }
        let Some(user) = self.get::<UserDoc>(&number(token.user)).await? else {
            return Ok(None);
        };
        if user.disabled {
            return Ok(None);
        }
        let often = token.idle_secs.map_or(NOTE_USE_SECS, |idle| {
            // Never so late that a sign-in in use would end.
            (idle / 10).min(NOTE_USE_SECS)
        });
        if token.last_used.is_none() || unused >= often {
            token.last_used = Some(secs());
            t.put(&token)?;
            // Not written when the token was used or ended at the same
            // moment, and then there is nothing to add.
            t.commit().await?;
        }
        Ok(Some(user.user()))
    }

    async fn revoke_token(&self, hash: &str) -> Result<()> {
        whole!(self, |t| {
            t.delete::<TokenDoc>(hash);
            Ok(())
        })
    }

    // ---- groups ----

    async fn create_group(
        &self,
        name: &str,
        description: &str,
        level: PermissionLevel,
    ) -> Result<Group> {
        let name = name.trim();
        whole!(self, |t| {
            let id = t.next("group").await?;
            let taken = format!("a group {name} already exists");
            rename(&mut t, Name::group(name, id), None, taken).await?;
            let g = GroupDoc {
                id,
                name: name.to_owned(),
                name_key: name.to_lowercase(),
                description: description.to_owned(),
                level: level.as_str().to_owned(),
                created_at: now(),
                personal: None,
            };
            t.put(&g)?;
            Ok(g.group())
        })
    }

    async fn group(&self, id: i64) -> Result<Group> {
        let g: Option<GroupDoc> = self.get(&number(id)).await?;
        Ok(g.ok_or_else(|| no_group(id))?.group())
    }

    async fn group_by_name(&self, name: &str) -> Result<Group> {
        let q = Query::of("name_key", name.to_lowercase()).limit(1);
        let g: Option<GroupDoc> = self.find(q).await?.pop();
        Ok(g.ok_or_else(|| no_group(name))?.group())
    }

    async fn list_groups(&self) -> Result<Vec<Group>> {
        let mut all: Vec<GroupDoc> = self.find(Query::all()).await?;
        all.sort_by(|a, b| a.name_key.cmp(&b.name_key));
        Ok(all.iter().map(GroupDoc::group).collect())
    }

    async fn update_group(
        &self,
        id: i64,
        name: Option<&str>,
        description: Option<&str>,
        level: Option<PermissionLevel>,
    ) -> Result<Group> {
        whole!(self, |t| {
            let g: Option<GroupDoc> = t.get(&number(id)).await?;
            let mut g = g.ok_or_else(|| no_group(id))?;
            if let Some(n) = name {
                let old = Name::group(&g.name, id).name;
                let taken = format!("a group {n} already exists");
                rename(&mut t, Name::group(n, id), Some(old), taken).await?;
                n.clone_into(&mut g.name);
                g.name_key = n.to_lowercase();
            }
            if let Some(d) = description {
                d.clone_into(&mut g.description);
            }
            if let Some(l) = level {
                l.as_str().clone_into(&mut g.level);
            }
            t.put(&g)?;
            Ok(g.group())
        })
    }

    async fn set_member(&self, group: i64, user: i64, role: GroupRole) -> Result<()> {
        self.put_member(MemberDoc {
            group,
            user,
            role: role_str(role).to_owned(),
            managed_by: None,
        })
        .await
    }

    async fn remove_member(&self, group: i64, user: i64) -> Result<bool> {
        let id = member_key(group, user);
        whole!(self, |t| {
            let was = t.get::<MemberDoc>(&id).await?.is_some();
            t.delete::<MemberDoc>(&id);
            Ok(was)
        })
    }

    async fn members(&self, group: i64) -> Result<Vec<Member>> {
        let all: Vec<MemberDoc> = self.find(Query::of("group", group)).await?;
        let users = self
            .get_all::<UserDoc>(all.iter().map(|m| number(m.user)))
            .await?;
        let mut found: Vec<(&UserDoc, GroupRole)> = all
            .iter()
            .filter_map(|m| Some((users.get(&number(m.user))?, parse_role(&m.role))))
            .collect();
        found.sort_by(|(a, _), (b, _)| a.login_key.cmp(&b.login_key));
        Ok(found
            .into_iter()
            .map(|(u, role)| Member {
                login: u.login.clone(),
                display_name: u.display_name.clone(),
                role,
            })
            .collect())
    }

    async fn memberships(&self, user: i64) -> Result<Vec<Membership>> {
        let all: Vec<MemberDoc> = self.find(Query::of("user", user)).await?;
        let groups = self
            .get_all::<GroupDoc>(all.iter().map(|m| number(m.group)))
            .await?;
        let mut found: Vec<(&GroupDoc, GroupRole)> = all
            .iter()
            .filter_map(|m| Some((groups.get(&number(m.group))?, parse_role(&m.role))))
            .collect();
        found.sort_by(|(a, _), (b, _)| a.name_key.cmp(&b.name_key));
        Ok(found
            .into_iter()
            .map(|(g, role)| Membership {
                group: g.group(),
                role,
            })
            .collect())
    }

    async fn role(&self, group: i64, user: i64) -> Result<Option<GroupRole>> {
        Ok(self.membership(group, user).await?.map(|(role, _)| role))
    }

    // ---- projects ----

    async fn add_project(&self, uuid: &str, group: i64, owner: i64, file: &str) -> Result<()> {
        let p = ProjectDoc {
            uuid: uuid.to_owned(),
            group,
            owner,
            file: file.to_owned(),
            seq: seq(),
            created_at: now(),
            active: None,
        };
        // Neither is ever removed, so there is no need to look again later.
        self.user_doc(owner).await?;
        self.group(group).await?;
        whole!(self, |t| {
            if t.get::<ProjectDoc>(&p.key()).await?.is_some() {
                return Err(failed(format!("a project {uuid} already exists")));
            }
            t.put(&p)
        })
    }

    async fn terms_accepted(&self, user: i64, version: &str) -> Result<Option<String>> {
        let u: Option<UserDoc> = self.get(&number(user)).await?;
        let terms = u.map(|u| u.terms).unwrap_or_default();
        Ok(terms.into_iter().find(|t| t.0 == version).map(|t| t.1))
    }

    async fn accept_terms(&self, user: i64, version: &str) -> Result<String> {
        whole!(self, |t| {
            let u: Option<UserDoc> = t.get(&number(user)).await?;
            let mut u = u.ok_or_else(|| no_user(user))?;
            if let Some((_, at)) = u.terms.iter().find(|t| t.0 == version) {
                return Ok(at.clone());
            }
            let at = now();
            u.terms.push((version.to_owned(), at.clone()));
            t.put(&u)?;
            Ok(at)
        })
    }

    async fn user_secret(&self, user: i64, name: &str) -> Result<Option<String>> {
        let u: Option<UserDoc> = self.get(&number(user)).await?;
        let mut all = u.map(|u| u.secrets).unwrap_or_default().into_iter();
        Ok(all.find(|s| s.0 == name).map(|s| s.1))
    }

    async fn set_user_secret(&self, user: i64, name: &str, value: Option<&str>) -> Result<()> {
        whole!(self, |t| {
            let u: Option<UserDoc> = t.get(&number(user)).await?;
            let mut u = u.ok_or_else(|| no_user(user))?;
            u.secrets.retain(|s| s.0 != name);
            if let Some(v) = value {
                u.secrets.push((name.to_owned(), v.to_owned()));
            }
            t.put(&u)
        })
    }

    async fn record_open(&self, user: i64, project: &str, slide: &str) -> Result<()> {
        whole!(self, |t| {
            let r: Option<RecentDoc> = t.get(&number(user)).await?;
            let mut r = r.unwrap_or(RecentDoc {
                user,
                opens: Vec::new(),
                projects: Vec::new(),
            });
            r.opens.retain(|o| (&*o.0, &*o.1) != (project, slide));
            r.opens
                .insert(0, (project.to_owned(), slide.to_owned(), now()));
            r.opens.truncate(RECENT_KEPT);
            r.list_projects();
            t.put(&r)
        })
    }

    async fn recent_opens(&self, user: i64) -> Result<Vec<(String, String, String)>> {
        let r: Option<RecentDoc> = self.get(&number(user)).await?;
        Ok(r.map(|r| r.opens).unwrap_or_default())
    }

    async fn remove_project(&self, uuid: &str) -> Result<()> {
        whole!(self, |t| {
            for mut r in t.find::<RecentDoc>(Query::of("projects", uuid)).await? {
                r.opens.retain(|o| o.0 != uuid);
                r.list_projects();
                t.put(&r)?;
            }
            super::imaging::unlink_project(&mut t, uuid).await?;
            for u in t.find::<UsageDoc>(Query::of("project", uuid)).await? {
                t.delete::<UsageDoc>(&u.key());
            }
            t.delete::<ProjectDoc>(&key(&[uuid]));
            Ok(())
        })
    }

    async fn move_project(&self, uuid: &str, group: i64) -> Result<()> {
        self.group(group).await?;
        whole!(self, |t| {
            if let Some(mut p) = t.get::<ProjectDoc>(&key(&[uuid])).await? {
                p.group = group;
                t.put(&p)?;
            }
            Ok(())
        })
    }

    async fn project(&self, uuid: &str) -> Result<Option<ProjectRow>> {
        let p: Option<ProjectDoc> = self.get(&key(&[uuid])).await?;
        Ok(self.project_rows(p.into_iter().collect()).await?.pop())
    }

    async fn projects(&self) -> Result<Vec<ProjectRow>> {
        let all = self.find(Query::all().by("seq")).await?;
        self.project_rows(all).await
    }

    // ---- annotation history ----

    async fn add_revision(
        &self,
        project: &str,
        slide: &str,
        revision: u64,
        saved_by: &str,
        via: Option<&str>,
        features: usize,
        geojson: &str,
    ) -> Result<()> {
        let mut r = RevisionDoc {
            of: key(&[project, slide]),
            revision: i64::try_from(revision).map_err(failed)?,
            saved_by: saved_by.to_owned(),
            saved_at: now(),
            features,
            via: via.map(str::to_owned),
            geojson: Text::default(),
        };
        whole!(self, |t| {
            if let Some(old) = t.get::<RevisionDoc>(&r.key()).await? {
                t.drop_text(old.geojson);
            }
            r.geojson = t.text("annotations", geojson).await?;
            t.put(&r)
        })
    }

    async fn prune_revisions(&self, project: &str, slide: &str, keep: usize) -> Result<()> {
        let of = key(&[project, slide]);
        whole!(self, |t| {
            let q = Query::of("of", &*of).latest("revision");
            // Without the text, a look at what there is costs little.
            let all: Vec<RevisionDoc> = self.find(q.without(&["geojson"])).await?;
            let old: Vec<String> = all.iter().skip(keep).map(Row::key).collect();
            t.load::<RevisionDoc>(old.iter().cloned()).await?;
            for id in old {
                if let Some(r) = t.get::<RevisionDoc>(&id).await? {
                    t.delete::<RevisionDoc>(&id);
                    t.drop_text(r.geojson);
                }
            }
            Ok(())
        })
    }

    async fn revisions(&self, project: &str, slide: &str) -> Result<Vec<RevisionInfo>> {
        let q = Query::of("of", key(&[project, slide]))
            .latest("revision")
            .without(&["geojson"]);
        let all: Vec<RevisionDoc> = self.find(q).await?;
        Ok(all
            .into_iter()
            .map(|r| RevisionInfo {
                revision: r.revision as u64,
                saved_by: r.saved_by,
                saved_at: r.saved_at,
                features: r.features,
                via: r.via,
            })
            .collect())
    }

    async fn revision(&self, project: &str, slide: &str, revision: u64) -> Result<Option<String>> {
        let Ok(revision) = i64::try_from(revision) else {
            return Ok(None);
        };
        let id = revision_key(&key(&[project, slide]), revision);
        steady!({
            match self.get::<RevisionDoc>(&id).await? {
                Some(r) => self.read_text(r.geojson).await.map(Some),
                None => Ok(None),
            }
        })
    }

    // ---- slide flags ----

    async fn phi(&self, project: &str, slide: &str) -> Result<String> {
        self.phi_doc(project, slide).await
    }

    async fn phi_states(&self, project: &str) -> Result<HashMap<String, PhiFlag>> {
        self.phi_docs(project).await
    }

    async fn set_phi(
        &self,
        project: &str,
        slides: &[String],
        state: &str,
        by: &str,
    ) -> Result<Vec<String>> {
        self.set_phi_docs(project, slides, state, by).await
    }

    // ---- audit ----

    async fn audit(
        &self,
        actor: &str,
        action: &str,
        project: Option<&str>,
        target: Option<&str>,
        detail: Value,
    ) -> Result<()> {
        let detail = detail.to_string();
        let _turn = self.logs[0].lock().await;
        whole!(self, |t| {
            // The number comes with the entry, so whoever reads on after an
            // entry never misses one that is written later.
            let id = t.next("audit").await?;
            t.put(&AuditDoc {
                id,
                at: now(),
                actor: actor.to_owned(),
                action: action.to_owned(),
                project: project.map(str::to_owned),
                target: target.map(str::to_owned),
                detail: detail.clone(),
            })
        })
    }

    async fn audit_after(&self, id: i64, limit: usize) -> Result<Vec<AuditEntry>> {
        let q = Query::all().above("id", id).by("id").limit(limit);
        let all: Vec<AuditDoc> = self.find(q).await?;
        Ok(all.into_iter().map(Into::into).collect())
    }

    async fn audit_log(
        &self,
        project: Option<&str>,
        before: Option<i64>,
        limit: usize,
    ) -> Result<Vec<AuditEntry>> {
        let mut q = Query::all().latest("id").limit(limit);
        if let Some(p) = project {
            q = q.and("project", p);
        }
        if let Some(b) = before {
            q = q.below("id", b);
        }
        let all: Vec<AuditDoc> = self.find(q).await?;
        Ok(all.into_iter().map(Into::into).collect())
    }
}

#[async_trait]
impl AiRecords for Docs {
    async fn add_ai_connection(&self, c: &NewAiConnection, by: &str) -> Result<AiConnection> {
        let id = whole!(self, |t| {
            let id = t.next("ai_connection").await?;
            t.put(&AiDoc {
                id,
                said: NewAiConnectionDoc {
                    name: c.name.clone(),
                    service: c.service.clone(),
                    agreement: c.agreement.clone(),
                    approved_by: c.approved_by.clone(),
                    note: c.note.clone(),
                    expires_at: c.expires_at.clone(),
                },
                added_by: by.to_owned(),
                added_at: now(),
                ended_by: None,
                ended_at: None,
            })?;
            Ok(id)
        })?;
        self.ai_connection(id).await
    }

    async fn ai_connection(&self, id: i64) -> Result<AiConnection> {
        let c: Option<AiDoc> = self.get(&number(id)).await?;
        self.ai_docs(c.into_iter().collect())
            .await?
            .pop()
            .ok_or_else(|| PatinaError::NotFound(format!("AI connection {id}")))
    }

    async fn ai_connections(&self) -> Result<Vec<AiConnection>> {
        let all = self.find(Query::all().latest("id")).await?;
        self.ai_docs(all).await
    }

    async fn end_ai_connection(&self, id: i64, by: &str) -> Result<()> {
        whole!(self, |t| {
            if let Some(mut c) = t.get::<AiDoc>(&number(id)).await? {
                if c.ended_at.is_none() {
                    c.ended_by = Some(by.to_owned());
                    c.ended_at = Some(now());
                }
                t.put(&c)?;
            }
            for token in t.find::<TokenDoc>(Query::of("ai", id)).await? {
                t.delete::<TokenDoc>(&token.hash);
            }
            Ok(())
        })
    }

    async fn add_ai_token(
        &self,
        connection: i64,
        user: i64,
        hash: &str,
        name: &str,
        expires_at: &str,
    ) -> Result<()> {
        whole!(self, |t| {
            for (there, missing) in [
                (
                    t.get::<UserDoc>(&number(user)).await?.is_some(),
                    no_user(user),
                ),
                (
                    t.get::<AiDoc>(&number(connection)).await?.is_some(),
                    PatinaError::NotFound(format!("AI connection {connection}")),
                ),
                (
                    t.get::<TokenDoc>(hash).await?.is_none(),
                    failed("this token is in use"),
                ),
            ] {
                if !there {
                    return Err(missing);
                }
            }
            // Whoever ends the approval, or this person's sign-ins, now must
            // see this token too.
            t.hold::<UserDoc>(&number(user));
            t.hold::<AiDoc>(&number(connection));
            t.put(&TokenDoc {
                expires_at: Some(expires_at.to_owned()),
                ai: Some(connection),
                ..token(user, hash, name)
            })
        })
    }

    async fn ai_of_token(&self, hash: &str) -> Result<Option<(i64, bool)>> {
        let token: Option<TokenDoc> = self.get(hash).await?;
        let Some(id) = token.and_then(|t| t.ai) else {
            return Ok(None);
        };
        let c: Option<AiDoc> = self.get(&number(id)).await?;
        Ok(c.map(|c| (id, c.active())))
    }
}

#[async_trait]
impl GuestRecords for Docs {
    async fn add_guest(&self, user: i64) -> Result<()> {
        self.change_user(user, |u| {
            u.guest_since.get_or_insert_with(now);
        })
        .await
    }

    async fn is_guest(&self, user: i64) -> Result<bool> {
        let u: Option<UserDoc> = self.get(&number(user)).await?;
        Ok(u.is_some_and(|u| u.guest_since.is_some()))
    }

    async fn finished_guests(&self, before: &str) -> Result<Vec<i64>> {
        let guests: Vec<UserDoc> = self.find(Query::all().below("guest_since", before)).await?;
        let at = now();
        let mut out = Vec::new();
        for g in guests.into_iter().filter(|g| !g.disabled) {
            let tokens: Vec<TokenDoc> = self.find(Query::of("user", g.id)).await?;
            if tokens
                .iter()
                .all(|t| t.expires_at.as_ref().is_some_and(|e| *e <= at))
            {
                out.push(g.id);
            }
        }
        out.sort_unstable();
        Ok(out)
    }

    async fn touch_project(&self, project: &str) -> Result<()> {
        whole!(self, |t| {
            if let Some(mut p) = t.get::<ProjectDoc>(&key(&[project])).await?
                && p.active.is_none_or(|a| secs() - a >= NOTE_USE_SECS)
            {
                p.active = Some(secs());
                t.put(&p)?;
            }
            Ok(())
        })
    }

    async fn last_activity(&self, project: &str) -> Result<Option<String>> {
        let p: Option<ProjectDoc> = self.get(&key(&[project])).await?;
        Ok(p.map(|p| p.last_activity()))
    }

    async fn idle_personal_projects(&self, cutoff: &str) -> Result<Vec<String>> {
        let groups: Vec<GroupDoc> = self.find(Query::all().above("personal", 0)).await?;
        let mut out = Vec::new();
        for g in groups {
            let projects: Vec<ProjectDoc> = self.find(Query::of("group", g.id)).await?;
            out.extend(
                projects
                    .into_iter()
                    .filter(|p| *p.last_activity() < *cutoff)
                    .map(|p| p.uuid),
            );
        }
        out.sort_unstable();
        Ok(out)
    }

    async fn is_personal_group(&self, group: i64) -> Result<bool> {
        let g: Option<GroupDoc> = self.get(&number(group)).await?;
        Ok(g.is_some_and(|g| g.personal.is_some()))
    }

    async fn personal_group(&self, user: i64) -> Result<Option<Group>> {
        let u: Option<UserDoc> = self.get(&number(user)).await?;
        match u.and_then(|u| u.personal_group) {
            Some(id) => self.group(id).await.map(Some),
            None => Ok(None),
        }
    }

    async fn set_personal_group(&self, group: i64, user: i64) -> Result<()> {
        whole!(self, |t| {
            let u: Option<UserDoc> = t.get(&number(user)).await?;
            let mut u = u.ok_or_else(|| no_user(user))?;
            let g: Option<GroupDoc> = t.get(&number(group)).await?;
            let mut g = g.ok_or_else(|| no_group(group))?;
            // One each: whoever was first stays.
            if u.personal_group.is_none() && g.personal.is_none() {
                u.personal_group = Some(group);
                g.personal = Some(user);
                t.put(&u)?;
                t.put(&g)?;
            }
            Ok(())
        })
    }

    async fn owned_projects(&self, owner_id: i64) -> Result<usize> {
        self.count::<ProjectDoc>(Query::of("owner", owner_id)).await
    }

    async fn set_annotation_usage(
        &self,
        login: &str,
        project: &str,
        slide: &str,
        bytes: u64,
    ) -> Result<u64> {
        let new = UsageDoc {
            login: login.to_owned(),
            project: project.to_owned(),
            slide: slide.to_owned(),
            bytes: i64::try_from(bytes).unwrap_or(i64::MAX),
        };
        whole!(self, |t| { t.put(&new) })?;
        let others = self.annotation_usage_except(login, project, slide).await?;
        Ok(others.saturating_add(bytes))
    }

    async fn annotation_usage_except(
        &self,
        login: &str,
        project: &str,
        slide: &str,
    ) -> Result<u64> {
        Ok(self
            .usage(login)
            .await?
            .iter()
            .filter(|u| (&*u.project, &*u.slide) != (project, slide))
            .fold(0, |sum: u64, u| {
                sum.saturating_add(u64::try_from(u.bytes).unwrap_or(0))
            }))
    }
}
