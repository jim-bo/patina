//! Documents in Firestore, through its MongoDB-compatible form, or in
//! MongoDB (a replica set, which its transactions need).
//!
//! Firestore answers MongoDB's own protocol, with some of it left out. What
//! that means here:
//!
//! - Writes are never repeated by the driver (`retryWrites=false`), because
//!   Firestore refuses that. A commit is repeated here instead, which is safe.
//! - A query that wants an order says so, and looks up plain fields only.
//! - Names that ignore case are kept in lower case beside the real ones,
//!   because there are no collations.
//!
//! On Google Cloud no password is needed: with
//! `authMechanism=MONGODB-OIDC&authMechanismProperties=ENVIRONMENT:gcp,TOKEN_RESOURCE:FIRESTORE`
//! in the address, the server signs in as its own service account.

use std::time::Duration;

use async_trait::async_trait;
use mongodb::bson::{Bson, Document, doc};
use mongodb::error::{
    Error, ErrorKind, TRANSIENT_TRANSACTION_ERROR, UNKNOWN_TRANSACTION_COMMIT_RESULT,
};
use mongodb::event::EventHandler;
use mongodb::event::cmap::CmapEvent;
use mongodb::event::command::CommandEvent;
use mongodb::options::{ClientOptions, IndexOptions, ReadConcern, WriteConcern};
use mongodb::{Client, ClientSession, Collection, Database, IndexModel};
use patina_core::Result;
use serde_json::Value;

use super::{Body, Change, Doc, Driver, INDEXES, Op, Query, Was, failed};
use crate::sync::runtime;

/// The document's revision, beside its fields.
const REV: &str = "_rev";

/// Changes sent in one command.
const AT_ONCE: usize = 1000;

/// A step of the database's that takes longer is put in the server's log: the
/// person who waits for it sees only a slow page.
const SLOW: Duration = Duration::from_secs(2);

/// Log slow and failed commands, never what they carry.
fn command_seen(e: CommandEvent) {
    match e {
        CommandEvent::Succeeded(e) if e.duration >= SLOW => {
            log::warn!("database: {} took {:.1?}", e.command_name, e.duration);
        }
        CommandEvent::Failed(e) => {
            // The kind of failure only: its text may quote a document.
            let code = match &*e.failure.kind {
                ErrorKind::Command(c) => format!("{} {}", c.code, c.code_name),
                ErrorKind::Io(io) => format!("connection: {}", io.kind()),
                _ => "failed".into(),
            };
            let labels = e.failure.labels();
            log::warn!(
                "database: {} failed after {:.1?}: {code} {labels:?}",
                e.command_name,
                e.duration
            );
        }
        _ => {}
    }
}

/// Log slow, refused and dropped connections.
fn connection_seen(e: CmapEvent) {
    match e {
        CmapEvent::ConnectionReady(e) if e.duration >= SLOW => {
            log::warn!("database: a connection took {:.1?}", e.duration);
        }
        CmapEvent::ConnectionCheckedOut(e) if e.duration >= SLOW => {
            log::warn!("database: waited {:.1?} for a connection", e.duration);
        }
        CmapEvent::ConnectionCheckoutFailed(e) => {
            log::warn!(
                "database: no connection after {:.1?}: {:?}",
                e.duration,
                e.reason
            );
        }
        CmapEvent::PoolCleared(_) => log::warn!("database: every connection was dropped"),
        _ => {}
    }
}

pub struct Mongo {
    client: Client,
    db: Database,
    /// Before the name of every collection.
    prefix: String,
}

impl Mongo {
    /// Connect to the database `name` at `uri`, and make the indexes that
    /// are not there yet. Firestore's database has to exist.
    pub async fn open(uri: &str, name: &str) -> Result<Self> {
        Self::start(uri, name, "", true).await
    }

    /// For tests that share a database: the names of the collections begin
    /// with `prefix`, and there are no indexes, which only make it faster.
    pub async fn share(uri: &str, name: &str, prefix: &str) -> Result<Self> {
        Self::start(uri, name, prefix, false).await
    }

    async fn start(uri: &str, name: &str, prefix: &str, indexes: bool) -> Result<Self> {
        let (uri, name, prefix) = (uri.to_owned(), name.to_owned(), prefix.to_owned());
        // The client's own work stays on the runtime it starts on.
        runtime()
            .spawn(async move { Self::connect(&uri, &name, prefix, indexes).await })
            .await
            .map_err(failed)?
            .map_err(failed)
    }

    async fn connect(uri: &str, name: &str, prefix: String, indexes: bool) -> Result<Self, Error> {
        let mut options = ClientOptions::parse(uri).await?;
        options.app_name.get_or_insert_with(|| "patina".into());
        options.retry_writes = Some(false);
        options.write_concern = Some(WriteConcern::majority());
        options.command_event_handler = Some(EventHandler::callback(command_seen));
        options.cmap_event_handler = Some(EventHandler::callback(connection_seen));
        let client = Client::with_options(options)?;
        let db = client.database(name);
        let mine = Self { client, db, prefix };
        if !indexes {
            return Ok(mine);
        }
        let mut kinds: Vec<&str> = INDEXES.iter().map(|(kind, _)| *kind).collect();
        kinds.dedup();
        // All at once: Firestore takes a minute or two for each kind.
        let mut making = tokio::task::JoinSet::new();
        for kind in kinds {
            let models = INDEXES.iter().filter(|(k, _)| *k == kind).map(|(_, of)| {
                let keys: Document = of
                    .iter()
                    .map(|f| ((*f).to_owned(), Bson::Int32(1)))
                    .collect();
                let options = IndexOptions::builder().name(of.join("_")).build();
                IndexModel::builder().keys(keys).options(options).build()
            });
            let (c, models) = (mine.collection(kind), models.collect::<Vec<_>>());
            making.spawn(async move {
                let mut tries = 0;
                loop {
                    match c.create_indexes(models.clone()).await {
                        // Firestore refuses some while it makes others. Those
                        // that are there already are no error.
                        Err(e) if clashed(&e) && tries < 60 => {
                            tries += 1;
                            tokio::time::sleep(Duration::from_secs(5)).await;
                        }
                        made => return made.map(|_| ()),
                    }
                }
            });
        }
        while let Some(made) = making.join_next().await {
            made.map_err(Error::custom)??;
        }
        Ok(mine)
    }

    fn collection(&self, kind: &str) -> Collection<Document> {
        self.db.collection(&format!("{}{kind}", self.prefix))
    }

    /// Send every change; false when one did not find what it needs.
    async fn write(
        &self,
        ops: Vec<Op>,
        rev: i64,
        mut session: Option<&mut ClientSession>,
    ) -> Result<bool, Error> {
        for command in commands(ops, rev, &self.prefix) {
            let mut run = self.db.run_command(command.send);
            if let Some(s) = session.as_deref_mut() {
                run = run.session(s);
            }
            let reply = run.await?;
            if let Some(e) = first_write_error(&reply) {
                // The id is there already, or someone else is writing it.
                if matches!(e.0, 11000 | 112) {
                    return Ok(false);
                }
                return Err(Error::custom(e.1));
            }
            if command.finds.is_some_and(|n| number(&reply, "n") != n) {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

/// A command for the database, and how many documents it has to find.
struct Command {
    send: Document,
    finds: Option<i64>,
}

fn number(reply: &Document, field: &str) -> i64 {
    match reply.get(field) {
        Some(Bson::Int32(n)) => i64::from(*n),
        Some(Bson::Int64(n)) => *n,
        Some(Bson::Double(n)) => *n as i64,
        _ => 0,
    }
}

fn first_write_error(reply: &Document) -> Option<(i64, String)> {
    let e = reply
        .get_array("writeErrors")
        .ok()?
        .first()?
        .as_document()?;
    let text = e.get_str("errmsg").unwrap_or("a change was refused");
    Some((number(e, "code"), text.to_owned()))
}

/// The changes as few commands: a round trip for each would take seconds
/// for a large project.
fn commands(ops: Vec<Op>, rev: i64, prefix: &str) -> Vec<Command> {
    use std::collections::BTreeMap;
    let mut inserts: BTreeMap<&str, Vec<Document>> = BTreeMap::new();
    let mut updates: BTreeMap<&str, Vec<Document>> = BTreeMap::new();
    let mut deletes: BTreeMap<&str, Vec<Document>> = BTreeMap::new();
    let mut sweeps: BTreeMap<&str, Vec<Document>> = BTreeMap::new();
    for op in ops {
        let mut q = doc! { "_id": &op.id };
        if let Was::At(at) = op.was {
            q.insert(REV, at);
        }
        match (op.change, op.was) {
            (Change::Put(body), Was::Missing) => {
                inserts
                    .entry(op.kind)
                    .or_default()
                    .push(document(op.id, body, rev));
            }
            (Change::Put(body), was) => updates.entry(op.kind).or_default().push(doc! {
                "q": q, "u": document(op.id, body, rev), "upsert": was == Was::Any,
            }),
            (Change::Hold, _) => updates.entry(op.kind).or_default().push(doc! {
                "q": q, "u": { "$set": { REV: rev } },
            }),
            (Change::Delete, Was::Any | Was::Missing) => {
                sweeps
                    .entry(op.kind)
                    .or_default()
                    .push(doc! { "q": q, "limit": 1 });
            }
            (Change::Delete, Was::At(_)) => {
                deletes
                    .entry(op.kind)
                    .or_default()
                    .push(doc! { "q": q, "limit": 1 });
            }
        }
    }
    let mut out = Vec::new();
    for (verb, list, all, counted) in [
        ("insert", "documents", inserts, true),
        ("update", "updates", updates, true),
        ("delete", "deletes", deletes, true),
        ("delete", "deletes", sweeps, false),
    ] {
        for (kind, items) in all {
            for some in items.chunks(AT_ONCE) {
                out.push(Command {
                    send: doc! { verb: format!("{prefix}{kind}"), list: some.to_vec() },
                    finds: counted.then_some(some.len() as i64),
                });
            }
        }
    }
    out
}

fn bson(v: Value) -> Bson {
    match v {
        Value::Null => Bson::Null,
        Value::Bool(b) => Bson::Boolean(b),
        Value::Number(n) => match (n.as_i64(), n.as_f64()) {
            (Some(i), _) => Bson::Int64(i),
            (None, Some(f)) => Bson::Double(f),
            (None, None) => Bson::Null,
        },
        Value::String(s) => Bson::String(s),
        Value::Array(a) => Bson::Array(a.into_iter().map(bson).collect()),
        Value::Object(o) => Bson::Document(o.into_iter().map(|(k, v)| (k, bson(v))).collect()),
    }
}

fn json(b: Bson) -> Result<Value> {
    Ok(match b {
        Bson::Null => Value::Null,
        Bson::Boolean(b) => b.into(),
        Bson::Int32(i) => i.into(),
        Bson::Int64(i) => i.into(),
        Bson::Double(f) => f.into(),
        Bson::String(s) => s.into(),
        Bson::Array(a) => Value::Array(a.into_iter().map(json).collect::<Result<_>>()?),
        Bson::Document(d) => Value::Object(
            d.into_iter()
                .map(|(k, v)| Ok((k, json(v)?)))
                .collect::<Result<_>>()?,
        ),
        other => return Err(failed(format!("a value Patina does not write: {other}"))),
    })
}

fn document(id: String, body: Body, rev: i64) -> Document {
    let mut d = doc! { "_id": id, REV: rev };
    d.extend(body.into_iter().map(|(k, v)| (k, bson(v))));
    d
}

fn parse(mut d: Document) -> Result<Doc> {
    let id = match d.remove("_id") {
        Some(Bson::String(id)) => id,
        other => return Err(failed(format!("a document with the id {other:?}"))),
    };
    let rev = number(&d, REV);
    d.remove(REV);
    let body = d
        .into_iter()
        .map(|(k, v)| Ok((k, json(v)?)))
        .collect::<Result<_>>()?;
    Ok(Doc { id, rev, body })
}

fn filter(q: &Query) -> Document {
    let mut d = Document::new();
    for (f, v) in &q.is {
        // One value of a list matches too, as `Query::is` says.
        d.insert(*f, bson(v.clone()));
    }
    for (list, verb) in [(&q.above, "$gt"), (&q.from, "$gte"), (&q.below, "$lt")] {
        for (f, v) in list {
            // Two bounds of one field go together.
            let mut bounds = match d.remove(*f) {
                Some(Bson::Document(b)) => b,
                _ => Document::new(),
            };
            bounds.insert(verb, bson(v.clone()));
            d.insert(*f, bounds);
        }
    }
    d
}

/// Whether to start again: another commit was in the way.
fn clashed(e: &Error) -> bool {
    e.contains_label(TRANSIENT_TRANSACTION_ERROR)
        || matches!(&*e.kind, ErrorKind::Command(c) if matches!(c.code, 11000 | 112 | 251))
}

async fn all(mut cursor: mongodb::Cursor<Document>) -> Result<Vec<Doc>> {
    let mut out = Vec::new();
    while cursor.advance().await.map_err(failed)? {
        out.push(parse(cursor.deserialize_current().map_err(failed)?)?);
    }
    Ok(out)
}

#[async_trait]
impl Driver for Mongo {
    async fn get(&self, kind: &'static str, ids: Vec<String>) -> Result<Vec<Doc>> {
        let c = self.collection(kind);
        // Asking for one is common, and cheaper this way.
        if let [id] = &*ids {
            let found = c.find_one(doc! { "_id": id }).await.map_err(failed)?;
            return found.into_iter().map(parse).collect();
        }
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let found = c.find(doc! { "_id": { "$in": ids } }).await;
        all(found.map_err(failed)?).await
    }

    async fn find(&self, kind: &'static str, q: Query) -> Result<Vec<Doc>> {
        // For the database, a limit of 0 is none.
        if q.limit == Some(0) {
            return Ok(Vec::new());
        }
        let c = self.collection(kind);
        let mut find = c.find(filter(&q));
        if let Some((field, largest_first)) = q.sort {
            find = find.sort(doc! { field: if largest_first { -1 } else { 1 } });
        }
        if let Some(n) = q.limit {
            find = find.limit(i64::try_from(n).unwrap_or(i64::MAX));
        }
        if !q.without.is_empty() {
            let left_out: Document = q
                .without
                .iter()
                .map(|f| ((*f).to_owned(), Bson::Int32(0)))
                .collect();
            find = find.projection(left_out);
        }
        all(find.await.map_err(failed)?).await
    }

    async fn count(&self, kind: &'static str, q: Query) -> Result<usize> {
        let c = self.collection(kind);
        let n = c.count_documents(filter(&q)).await.map_err(failed)?;
        usize::try_from(n).map_err(failed)
    }

    async fn commit(&self, ops: Vec<Op>, rev: i64) -> Result<bool> {
        // One document changes whole or not at all by itself. But outside a
        // transaction Firestore lets two changes of the same revision both
        // through, so only one that asks for no revision goes without.
        if matches!(&*ops, [one] if !matches!(one.was, Was::At(_))) {
            return match self.write(ops, rev, None).await {
                Err(e) if clashed(&e) => Ok(false),
                done => done.map_err(failed),
            };
        }
        let mut s = self.client.start_session().await.map_err(failed)?;
        s.start_transaction()
            .read_concern(ReadConcern::snapshot())
            .write_concern(WriteConcern::majority())
            .await
            .map_err(failed)?;
        match self.write(ops, rev, Some(&mut s)).await {
            Ok(true) => {}
            other => {
                // If this fails, the database ends it after a while.
                let _ = s.abort_transaction().await;
                return match other {
                    Err(e) if !clashed(&e) => Err(failed(e)),
                    _ => Ok(false),
                };
            }
        }
        let mut tries = 0;
        loop {
            match s.commit_transaction().await {
                Ok(()) => return Ok(true),
                // It may have gone through. Asking again is safe, and says.
                Err(e) if e.contains_label(UNKNOWN_TRANSACTION_COMMIT_RESULT) && tries < 5 => {
                    tries += 1;
                    tokio::time::sleep(Duration::from_millis(50 << tries)).await;
                }
                Err(e) if clashed(&e) => return Ok(false),
                Err(e) => return Err(failed(e)),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json as j;

    #[test]
    fn a_document_comes_back_as_it_went() {
        let Value::Object(body) = j!({
            "n": 5, "big": i64::MAX, "x": 2.0, "none": null, "yes": true,
            "list": ["a", ["b", "c"]], "text": { "here": "$a.b" },
        }) else {
            unreachable!()
        };
        let d = document("p|s".into(), body.clone(), 7);
        let back = parse(d).unwrap();
        assert_eq!((&*back.id, back.rev), ("p|s", 7));
        assert_eq!(back.body, body);
    }

    #[test]
    fn two_bounds_of_a_field_go_together() {
        let q = Query::of("project", "p").above("id", 3).below("id", 9);
        assert_eq!(
            filter(&q),
            doc! { "project": "p", "id": { "$gt": 3i64, "$lt": 9i64 } }
        );
    }
}
