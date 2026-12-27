//! The server's records as documents: one storage code for databases that
//! keep documents rather than tables, such as Firestore.
//!
//! What a record means is written once, here and in the files beside this
//! one. A database only has to do the four things in [`Driver`], and large
//! pieces go to [`Files`]. [`memory::Memory`] is the simplest driver, for
//! tests; `mongo` (feature `firestore`) talks to Firestore's
//! MongoDB-compatible form, and to MongoDB itself; `postgres` (feature
//! `postgres`) to PostgreSQL.
//!
//! How each method keeps the promises in [`crate::records`]:
//!
//! - It reads what it needs, collects its changes in a [`Tx`], and commits
//!   them together. Every document has a revision, and the commit goes
//!   through only if each changed document is still as it was read. If not,
//!   the method starts again from what is there now (`whole!`).
//! - A name that may be used once (a login, a group's name) is a document
//!   whose id is the name, because two documents cannot have one id.
//! - A commit runs to its end also when the request that asked for it is
//!   dropped.
//!
//! What to look out for when adding a method: a decision that rests on a
//! document it does not change needs [`Tx::hold`], and one that rests on a
//! document *not* being there needs a write that would clash with making it.
//! Documents are read one after the other, not all as they were at one
//! moment, so the document that would clash is read first.

mod access;
mod accounts;
mod archive;
mod bucket;
mod contents;
mod files;
mod imaging;
mod jobs;
pub mod memory;
#[cfg(feature = "firestore")]
pub mod mongo;
mod news;
#[cfg(feature = "postgres")]
pub mod postgres;
mod reading;
mod reviews;
mod shares;
mod short_term;

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use patina_core::{PatinaError, Result};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::sync::runtime;

pub use archive::Archive;
pub use bucket::Bucket;
pub(crate) use bucket::TOKEN as GOOGLE_TOKEN;
pub use contents::Projects;
pub use files::{Files, Folder};
pub(crate) use short_term::now_ms;
pub use short_term::{Lock, ShortTerm};

pub type Body = Map<String, Value>;

/// A document as a database returns it.
#[derive(Debug, Clone, PartialEq)]
pub struct Doc {
    pub id: String,
    /// Changes with every write; never used twice for one document.
    pub rev: i64,
    pub body: Body,
}

/// What a change needs the document to be for the commit to go through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Was {
    /// Anything, or not there.
    Any,
    Missing,
    At(i64),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Change {
    /// The document stays the same, with a new revision: whoever read it
    /// before this commit and changes it after notices.
    Hold,
    Put(Body),
    Delete,
}

/// One change of a commit. A commit has at most one for each document.
#[derive(Debug, Clone, PartialEq)]
pub struct Op {
    pub kind: &'static str,
    pub id: String,
    pub was: Was,
    pub change: Change,
}

/// Which documents of a kind to find.
#[derive(Debug, Clone, Default)]
pub struct Query {
    /// The field has this value or, if it is a list, holds it.
    pub is: Vec<(&'static str, Value)>,
    pub above: Vec<(&'static str, Value)>,
    pub from: Vec<(&'static str, Value)>,
    pub below: Vec<(&'static str, Value)>,
    /// The field to order by, and whether the largest comes first.
    pub sort: Option<(&'static str, bool)>,
    pub limit: Option<usize>,
    /// Fields left out of what comes back, because they are large.
    pub without: &'static [&'static str],
}

impl Query {
    pub fn all() -> Self {
        Self::default()
    }

    pub fn of(field: &'static str, value: impl Into<Value>) -> Self {
        Self::default().and(field, value)
    }

    pub fn and(mut self, field: &'static str, value: impl Into<Value>) -> Self {
        self.is.push((field, value.into()));
        self
    }

    pub fn above(mut self, field: &'static str, value: impl Into<Value>) -> Self {
        self.above.push((field, value.into()));
        self
    }

    pub fn from(mut self, field: &'static str, value: impl Into<Value>) -> Self {
        self.from.push((field, value.into()));
        self
    }

    pub fn below(mut self, field: &'static str, value: impl Into<Value>) -> Self {
        self.below.push((field, value.into()));
        self
    }

    /// Smallest first.
    pub fn by(mut self, field: &'static str) -> Self {
        self.sort = Some((field, false));
        self
    }

    /// Largest first.
    pub fn latest(mut self, field: &'static str) -> Self {
        self.sort = Some((field, true));
        self
    }

    pub fn limit(mut self, n: usize) -> Self {
        self.limit = Some(n);
        self
    }

    pub fn without(mut self, fields: &'static [&'static str]) -> Self {
        self.without = fields;
        self
    }
}

/// What a document database has to do.
#[async_trait]
pub trait Driver: Send + Sync {
    /// The documents with these ids, in any order. Missing ones are left out.
    async fn get(&self, kind: &'static str, ids: Vec<String>) -> Result<Vec<Doc>>;

    async fn find(&self, kind: &'static str, q: Query) -> Result<Vec<Doc>>;

    async fn count(&self, kind: &'static str, q: Query) -> Result<usize>;

    /// Make every change, giving each document written the revision `rev`, or
    /// none of them. False when a document was not as its change needs it.
    async fn commit(&self, ops: Vec<Op>, rev: i64) -> Result<bool>;
}

/// A record kept as one document.
pub(crate) trait Row: Serialize + DeserializeOwned + Send + Sync {
    /// The collection it is in.
    const KIND: &'static str;

    /// The document's id.
    fn key(&self) -> String;
}

/// The fields the records are looked up by, for a database that wants to be
/// told: the kind, the fields compared, and the one it is ordered by last.
pub const INDEXES: &[(&str, &[&str])] = &[
    ("access", &["id"]),
    ("access", &["project", "id"]),
    ("access", &["about", "id"]),
    ("access", &["actor_key", "id"]),
    ("access", &["action", "id"]),
    ("ai_connection", &["id"]),
    ("annotation_revision", &["of", "revision"]),
    ("annotation_usage", &["login"]),
    ("annotation_usage", &["project"]),
    ("assignment", &["assignee"]),
    ("assignment", &["workflow", "case"]),
    ("audit", &["id"]),
    ("audit", &["project", "id"]),
    ("check_points", &["project"]),
    ("check_points", &["slides"]),
    ("clinical", &["project", "seq"]),
    ("scans", &["project", "seq"]),
    ("dataset", &["project", "seq"]),
    ("dicom_instance", &["series"]),
    ("dicom_instance", &["study"]),
    ("dicom_study", &["project", "seq"]),
    ("figure", &["project", "seq"]),
    ("finding", &["project", "seq"]),
    ("grp", &["name_key"]),
    ("image_link", &["image"]),
    ("image_link", &["project"]),
    ("job", &["finished", "ended"]),
    ("job", &["finished", "seq"]),
    ("job", &["seq"]),
    ("member", &["group"]),
    ("member", &["user"]),
    ("project", &["group"]),
    ("project", &["owner"]),
    ("project", &["seq"]),
    ("project_share", &["asked"]),
    ("project_share", &["project"]),
    ("reading_done", &["project"]),
    ("recent", &["projects"]),
    ("registration", &["project", "seq"]),
    ("registration", &["slides"]),
    ("short_term", &["until"]),
    ("short_term", &["what", "until"]),
    ("slide", &["datasets"]),
    ("slide", &["project", "noted"]),
    ("slide", &["project", "seq"]),
    ("slide", &["tags"]),
    ("slide_change", &["project"]),
    ("slide_flag", &["project"]),
    ("slide_pairs", &["of"]),
    ("slide_pairs", &["project", "source"]),
    ("slide_view", &["of", "seq"]),
    ("slide_visits", &["project"]),
    ("slide_visits", &["user"]),
    ("study", &["seq"]),
    ("study_read", &["study"]),
    ("study_read_revision", &["study"]),
    ("tag", &["project"]),
    ("token", &["ai"]),
    ("token", &["endless"]),
    ("token", &["user"]),
    ("trash", &["project", "seq"]),
    ("user", &["guest_since"]),
    ("user", &["login_key"]),
    ("user", &["oidc"]),
    ("workflow", &["project", "seq"]),
    ("workflow", &["seq"]),
];

fn failed(what: impl std::fmt::Display) -> PatinaError {
    PatinaError::Backend(format!("server database: {what}"))
}

/// An id from parts, different for different parts whatever is in them.
/// Databases limit an id's length, so a long one becomes its hash.
fn key(parts: &[&str]) -> String {
    let mut out = String::new();
    for (i, p) in parts.iter().enumerate() {
        if i > 0 {
            out.push('|');
        }
        for c in p.chars() {
            match c {
                '%' => out.push_str("%25"),
                '|' => out.push_str("%7C"),
                '/' => out.push_str("%2F"),
                c if c.is_control() => out.push_str(&format!("%{:02X}", c as u32)),
                c => out.push(c),
            }
        }
    }
    if out.len() <= 1000 {
        return out;
    }
    use sha2::{Digest, Sha256};
    let d = Sha256::digest(out.as_bytes());
    let hex: String = d.iter().map(|b| format!("{b:02x}")).collect();
    format!("sha256-{hex}")
}

/// A number's id: with leading zeros, so that ids sort as the numbers do.
fn number(n: i64) -> String {
    format!("{n:019}")
}

/// A number above every one this gave before, and above those other copies of
/// the server gave earlier, as far as their clocks agree. It orders records
/// made within one second.
fn seq() -> i64 {
    static LAST: AtomicI64 = AtomicI64::new(0);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_nanos()).unwrap_or(i64::MAX - 1));
    let mut last = LAST.load(Ordering::Relaxed);
    loop {
        let next = now.max(last + 1);
        match LAST.compare_exchange_weak(last, next, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => return next,
            Err(l) => last = l,
        }
    }
}

fn random() -> Result<u64> {
    let mut b = [0; 8];
    getrandom::fill(&mut b).map_err(failed)?;
    Ok(u64::from_le_bytes(b))
}

fn to_body<R: Serialize>(row: &R) -> Result<Body> {
    match serde_json::to_value(row).map_err(failed)? {
        Value::Object(m) => Ok(m),
        other => Err(failed(format!("not a record: {other}"))),
    }
}

fn from_body<R: Row>(id: &str, body: Body) -> Result<R> {
    serde_json::from_value(Value::Object(body))
        .map_err(|e| failed(format!("{} {id}: {e}", R::KIND)))
}

/// How many documents to ask for at once.
const GET_AT_ONCE: usize = 500;

/// How many files to delete at once.
const DROP_AT_ONCE: usize = 16;

/// Text longer than this is kept as a file. A database's limits are for the
/// whole document (16 MB) and the whole commit (10 MB in Firestore).
const TEXT_HERE: usize = 256 << 10;

/// A document database and a place for large pieces. Cheap to clone.
#[derive(Clone)]
pub struct Docs {
    driver: Arc<dyn Driver>,
    files: Arc<dyn Files>,
    /// Writers of the log of changes and of the access log wait for each
    /// other here, rather than clash in the database.
    logs: Arc<[tokio::sync::Mutex<()>; 2]>,
}

/// Text of any length: in the document, or in a file it names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Text {
    Here(String),
    File(String),
}

impl Default for Text {
    fn default() -> Self {
        Self::Here(String::new())
    }
}

impl Docs {
    pub fn new(driver: impl Driver + 'static, files: impl Files + 'static) -> Self {
        Self {
            driver: Arc::new(driver),
            files: Arc::new(files),
            logs: Arc::default(),
        }
    }

    /// The same database as another copy of the server sees it, for tests:
    /// the two share nothing in memory.
    pub fn another_server(&self) -> Self {
        Self {
            driver: self.driver.clone(),
            files: self.files.clone(),
            logs: Arc::default(),
        }
    }

    /// Run `f` on Patina's own runtime, to its end even if the caller goes.
    async fn go<T, F>(&self, f: F) -> Result<T>
    where
        T: Send + 'static,
        F: Future<Output = Result<T>> + Send + 'static,
    {
        runtime().spawn(f).await.map_err(failed)?
    }

    async fn docs(&self, kind: &'static str, ids: &[String]) -> Result<Vec<Doc>> {
        let mut out = Vec::with_capacity(ids.len());
        for some in ids.chunks(GET_AT_ONCE) {
            let (d, ids) = (self.driver.clone(), some.to_vec());
            out.extend(self.go(async move { d.get(kind, ids).await }).await?);
        }
        Ok(out)
    }

    async fn found(&self, kind: &'static str, q: Query) -> Result<Vec<Doc>> {
        let d = self.driver.clone();
        self.go(async move { d.find(kind, q).await }).await
    }

    async fn get<R: Row>(&self, id: &str) -> Result<Option<R>> {
        let d = self.docs(R::KIND, &[id.to_owned()]).await?.pop();
        d.map(|d| from_body(&d.id, d.body)).transpose()
    }

    /// The records with these ids, by id.
    async fn get_all<R: Row>(
        &self,
        ids: impl IntoIterator<Item = String>,
    ) -> Result<HashMap<String, R>> {
        let mut ids: Vec<String> = ids.into_iter().collect();
        ids.sort_unstable();
        ids.dedup();
        let docs = self.docs(R::KIND, &ids).await?;
        docs.into_iter()
            .map(|d| Ok((d.id.clone(), from_body(&d.id, d.body)?)))
            .collect()
    }

    async fn find<R: Row>(&self, q: Query) -> Result<Vec<R>> {
        let docs = self.found(R::KIND, q).await?;
        docs.into_iter().map(|d| from_body(&d.id, d.body)).collect()
    }

    async fn count<R: Row>(&self, q: Query) -> Result<usize> {
        let d = self.driver.clone();
        self.go(async move { d.count(R::KIND, q).await }).await
    }

    fn begin(&self) -> Tx<'_> {
        Tx {
            docs: self,
            seen: HashMap::new(),
            changes: BTreeMap::new(),
            made: Vec::new(),
            dropped: Vec::new(),
        }
    }

    // ---- files ----

    /// Where the large pieces go, for files that no document names.
    pub(crate) fn files(&self) -> Arc<dyn Files> {
        self.files.clone()
    }

    async fn keep_file(&self, kind: &str, bytes: Vec<u8>) -> Result<String> {
        let name = format!("{kind}/{:x}-{:016x}", seq(), random()?);
        let (f, n) = (self.files.clone(), name.clone());
        self.go(async move { f.put(&n, bytes).await }).await?;
        Ok(name)
    }

    /// The file `name`, which a document named a moment ago. See `steady!`.
    async fn read_file(&self, name: &str) -> Result<Vec<u8>> {
        let (f, n) = (self.files.clone(), name.to_owned());
        let bytes = self.go(async move { f.get(&n).await }).await?;
        bytes.ok_or_else(|| failed(format!("{name}{GONE}")))
    }

    async fn read_text(&self, text: Text) -> Result<String> {
        match text {
            Text::Here(t) => Ok(t),
            Text::File(name) => String::from_utf8(self.read_file(&name).await?)
                .map_err(|e| failed(format!("{name}: {e}"))),
        }
    }

    /// Delete files no document names any more. One that cannot be deleted
    /// only takes room, so that is not the caller's failure.
    async fn drop_files(&self, names: Vec<String>) {
        for some in names.chunks(DROP_AT_ONCE) {
            let going: Vec<_> = some
                .iter()
                .map(|name| {
                    let (f, name) = (self.files.clone(), name.clone());
                    runtime().spawn(async move {
                        if let Err(e) = f.delete(&name).await {
                            log::warn!("could not delete the file {name}: {e}");
                        }
                    })
                })
                .collect();
            for g in going {
                let _ = g.await;
            }
        }
    }
}

/// How the error for a missing file ends.
const GONE: &str = ": the file is gone";

fn is_gone(e: &PatinaError) -> bool {
    matches!(e, PatinaError::Backend(m) if m.ends_with(GONE))
}

/// Run a block that reads documents and files they name. A document that
/// was changed between the two may name a new file by then, so the block
/// runs again when a file is gone.
macro_rules! steady {
    ($body:block) => {{
        let mut left = 3;
        loop {
            let out: patina_core::Result<_> = async { $body }.await;
            match out {
                Err(e) if left > 0 && $crate::docs::is_gone(&e) => left -= 1,
                out => break out,
            }
        }
    }};
}
use steady;

type Id = (&'static str, String);

/// The reads and changes of one method, committed together.
struct Tx<'a> {
    docs: &'a Docs,
    /// What was read: the revision and the document, `None` if missing.
    seen: HashMap<Id, Option<(i64, Body)>>,
    changes: BTreeMap<Id, (Was, Change)>,
    /// Files written for these changes, which nothing names without them.
    made: Vec<String>,
    /// Files that nothing names after them.
    dropped: Vec<String>,
}

impl Tx<'_> {
    /// Read documents ahead, so that [`Self::get`] has them at hand.
    async fn load<R: Row>(&mut self, ids: impl IntoIterator<Item = String>) -> Result<()> {
        let mut ids: Vec<String> = ids
            .into_iter()
            .filter(|id| !self.seen.contains_key(&(R::KIND, id.clone())))
            .collect();
        ids.sort_unstable();
        ids.dedup();
        for d in self.docs.docs(R::KIND, &ids).await? {
            self.seen.insert((R::KIND, d.id), Some((d.rev, d.body)));
        }
        for id in ids {
            self.seen.entry((R::KIND, id)).or_insert(None);
        }
        Ok(())
    }

    /// The record as this transaction leaves it so far.
    async fn get<R: Row>(&mut self, id: &str) -> Result<Option<R>> {
        let at = (R::KIND, id.to_owned());
        match self.changes.get(&at) {
            Some((_, Change::Put(b))) => return from_body(id, b.clone()).map(Some),
            Some((_, Change::Delete)) => return Ok(None),
            _ => {}
        }
        self.load::<R>([id.to_owned()]).await?;
        match self.seen.get(&at) {
            Some(Some((_, b))) => from_body(id, b.clone()).map(Some),
            _ => Ok(None),
        }
    }

    /// The records a query finds in the database, without this transaction's
    /// own changes. One that is added meanwhile is not noticed.
    async fn find<R: Row>(&mut self, q: Query) -> Result<Vec<R>> {
        let mut out = Vec::new();
        for d in self.docs.found(R::KIND, q).await? {
            out.push(from_body(&d.id, d.body.clone())?);
            self.seen.insert((R::KIND, d.id), Some((d.rev, d.body)));
        }
        Ok(out)
    }

    fn change<R: Row>(&mut self, id: String, change: Change) {
        let at = (R::KIND, id);
        let was = match (self.changes.get(&at), self.seen.get(&at)) {
            // The first change of a document says what it was.
            (Some((was, _)), _) => *was,
            (None, Some(Some((rev, _)))) => Was::At(*rev),
            (None, Some(None)) => Was::Missing,
            (None, None) => Was::Any,
        };
        self.changes.insert(at, (was, change));
    }

    /// Write a record. If this transaction read it, only if it is unchanged.
    fn put<R: Row>(&mut self, row: &R) -> Result<()> {
        self.change::<R>(row.key(), Change::Put(to_body(row)?));
        Ok(())
    }

    fn delete<R: Row>(&mut self, id: &str) {
        self.change::<R>(id.to_owned(), Change::Delete);
    }

    /// Commit only if this record, which was read and is there, stays as it
    /// is until then, and let whoever is changing it now notice this commit.
    fn hold<R: Row>(&mut self, id: &str) {
        let at = (R::KIND, id.to_owned());
        if let Some(Some((rev, _))) = self.seen.get(&at) {
            let was = Was::At(*rev);
            self.changes.entry(at).or_insert((was, Change::Hold));
        }
    }

    /// The next number of the series `name`, from 1.
    async fn next(&mut self, name: &str) -> Result<i64> {
        let mut c = self.get::<Counter>(name).await?.unwrap_or(Counter {
            name: name.to_owned(),
            last: 0,
        });
        c.last += 1;
        self.put(&c)?;
        Ok(c.last)
    }

    /// Write a file for these changes to name. It goes away again if they
    /// are not made.
    async fn file(&mut self, kind: &str, bytes: &[u8]) -> Result<String> {
        let name = self.docs.keep_file(kind, bytes.to_vec()).await?;
        self.made.push(name.clone());
        Ok(name)
    }

    /// The same for text, which only needs a file if it is long.
    async fn text(&mut self, kind: &str, text: &str) -> Result<Text> {
        if text.len() <= TEXT_HERE {
            return Ok(Text::Here(text.to_owned()));
        }
        Ok(Text::File(self.file(kind, text.as_bytes()).await?))
    }

    /// Delete a file once these changes, after which nothing names it, are
    /// made.
    fn drop_file(&mut self, name: String) {
        self.dropped.push(name);
    }

    fn drop_text(&mut self, text: Text) {
        if let Text::File(name) = text {
            self.drop_file(name);
        }
    }

    /// Give up: nothing was changed.
    async fn undo(self) {
        self.docs.drop_files(self.made).await;
    }

    /// False if something changed since it was read, and nothing was written.
    async fn commit(self) -> Result<bool> {
        let ops: Vec<Op> = self
            .changes
            .into_iter()
            // Nothing there, and nothing wanted.
            .filter(|(_, (was, change))| !(*was == Was::Missing && *change == Change::Delete))
            .map(|((kind, id), (was, change))| Op {
                kind,
                id,
                was,
                change,
            })
            .collect();
        if ops.is_empty() {
            self.docs.drop_files(self.made).await;
            return Ok(true);
        }
        // 63 bits, so that it is a plain positive number everywhere.
        let rev = (random()? >> 1) as i64;
        let d = self.docs.driver.clone();
        // After an error the changes may have been made or not, so every
        // file stays.
        let done = self
            .docs
            .go(async move { d.commit(ops, rev).await })
            .await?;
        let unused = if done { self.dropped } else { self.made };
        self.docs.drop_files(unused).await;
        Ok(done)
    }
}

/// The last number given out in a series.
#[derive(Serialize, Deserialize)]
struct Counter {
    name: String,
    last: i64,
}

impl Row for Counter {
    const KIND: &'static str = "counter";

    fn key(&self) -> String {
        self.name.clone()
    }
}

/// How often a method has started again.
#[derive(Default)]
struct Tries(u32);

impl Tries {
    /// Wait a little longer each time, and not as long as the others.
    async fn again(&mut self) -> Result<()> {
        self.0 += 1;
        if self.0 > 40 {
            return Err(failed("too many changes at once; try again"));
        }
        let most = (4u64 << self.0.min(7)).min(400);
        let ms = 1 + random()? % most;
        runtime()
            // Made inside it: a timer needs a runtime around it, and a job's
            // thread has none.
            .spawn(async move { tokio::time::sleep(Duration::from_millis(ms)).await })
            .await
            .map_err(failed)
    }
}

/// Run a block with a [`Tx`] and commit what it changed, starting again when
/// something it read was changed meanwhile. The block may run several times,
/// so it does nothing else but
/// write files with [`Tx::file`] and [`Tx::text`].
macro_rules! whole {
    ($docs:expr, |$t:ident| $body:block) => {{
        let mut tries = $crate::docs::Tries::default();
        let mut gone = 0;
        loop {
            let mut $t = $docs.begin();
            let out: patina_core::Result<_> = async { $body }.await;
            let out = match out {
                Ok(out) => out,
                Err(e) => {
                    $t.undo().await;
                    // It read a file whose document was changed meanwhile.
                    // Counted apart: a busy document has many other tries.
                    if gone < 5 && $crate::docs::is_gone(&e) {
                        gone += 1;
                        tries.again().await?;
                        continue;
                    }
                    break Err(e);
                }
            };
            if $t.commit().await? {
                break Ok::<_, patina_core::PatinaError>(out);
            }
            tries.again().await?;
        }
    }};
}
use whole;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn different_parts_make_different_ids() {
        assert_eq!(key(&["a", "b"]), "a|b");
        assert_ne!(key(&["a|b"]), key(&["a", "b"]));
        assert_ne!(key(&["a%7Cb"]), key(&["a|b"]));
        assert!(!key(&["s3://x/y\0"]).contains(['/', '\0']));
        let (a, b) = ("x".repeat(3000), "x".repeat(3001));
        assert!(key(&[&a]).len() < 100);
        assert_ne!(key(&[&a]), key(&[&b]));
        assert!(number(9) < number(10));
    }

    #[test]
    fn each_seq_is_above_the_last() {
        let all: Vec<i64> = (0..1000).map(|_| seq()).collect();
        assert!(all.is_sorted_by(|a, b| a < b));
    }
}
