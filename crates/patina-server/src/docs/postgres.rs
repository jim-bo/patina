//! Documents in PostgreSQL (13 or later): a table for each kind, with the
//! document as `jsonb`.
//!
//! - All tables are in one schema, so that Patina can share a database.
//! - A commit locks the documents it changes, in the order of their ids so
//!   that two commits never wait for each other, and then compares them with
//!   what was read. The default isolation level is enough for that.
//! - Text compares by its bytes, whatever language the database was made for.
//!   `jsonb` itself follows the database's language, so an order by text is
//!   made here.
//! - `jsonb` cannot hold the character NUL, which a slide's own header may
//!   have in it. It is written another way; see [`escaped`].

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use deadpool_postgres::{
    Manager, ManagerConfig, Object, Pool, PoolError, RecyclingMethod, Runtime,
};
use patina_core::Result;
use rustls::pki_types::CertificateDer;
use rustls::pki_types::pem::PemObject;
use rustls_platform_verifier::BuilderVerifierExt;
use serde_json::Value;
use tokio_postgres::config::SslMode;
use tokio_postgres::error::SqlState;
use tokio_postgres::types::ToSql;
use tokio_postgres::{Config, Error, Row};
use tokio_postgres_rustls::MakeRustlsConnect;

use super::{Change, Doc, Driver, INDEXES, Op, Query, Was, failed, memory};
use crate::sync::runtime;

/// The kinds that nothing is looked up in but by id, so that [`INDEXES`]
/// does not name them.
const BY_ID: &[&str] = &[
    "access_end",
    "contents",
    "counter",
    "dicom_archive",
    "dicom_public",
    "image",
    "independent_reading",
    "name",
    "shipped",
    "slide_text",
    "slide_uri",
    "tag_name",
];

/// The fields of [`INDEXES`] that are lists. They need another sort of index,
/// which cannot also keep an order, and [`Postgres::commit`] refuses a list in
/// any other field it names.
const LISTS: &[(&str, &str)] = &[
    ("access", "about"),
    ("check_points", "slides"),
    ("recent", "projects"),
    ("registration", "slides"),
    ("slide", "datasets"),
    ("slide", "tags"),
];

const CONNECTIONS: usize = 16;

/// Two servers that start at once make the tables one after the other.
const SETTING_UP: i64 = 0x7061_7469_6e61;

type Param = Box<dyn ToSql + Sync + Send>;

pub struct Postgres {
    pool: Pool,
    /// The schema, quoted.
    schema: String,
}

/// An error with its reasons, which `Display` leaves out.
fn why(e: impl std::error::Error) -> String {
    let mut out = e.to_string();
    let mut next = e.source();
    while let Some(e) = next {
        let s = e.to_string();
        if !out.contains(&s) {
            out = format!("{out}: {s}");
        }
        next = e.source();
    }
    out
}

fn quoted(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

fn is_list(kind: &str, field: &str) -> bool {
    LISTS.contains(&(kind, field))
}

fn is_indexed(kind: &str, field: &str) -> bool {
    INDEXES
        .iter()
        .any(|(k, of)| *k == kind && of.contains(&field))
}

impl Postgres {
    /// Connect to `address` (`postgres://...`), and make the tables that are
    /// not there yet in the schema `name`.
    ///
    /// The connection is encrypted, and the server's certificate checked
    /// against `ca` (PEM) or else the computer's own authorities, unless the
    /// address says `sslmode=disable`.
    pub async fn open(address: &str, name: &str, ca: Option<&[u8]>) -> Result<Self> {
        let mut config: Config = address.parse().map_err(|e: Error| failed(why(e)))?;
        if config.get_ssl_mode() == SslMode::Prefer {
            // It would go on without encryption when the server has none.
            config.ssl_mode(SslMode::Require);
        }
        if config.get_application_name().is_none() {
            config.application_name("patina");
        }
        if config.get_connect_timeout().is_none() {
            config.connect_timeout(Duration::from_secs(10));
        }
        // Notice within a minute or so that the other side is gone.
        config.keepalives_idle(Duration::from_secs(30));
        config.keepalives_interval(Duration::from_secs(10));
        config.keepalives_retries(3);
        let pool = Pool::builder(Manager::from_config(
            config,
            MakeRustlsConnect::new(tls(ca)?),
            ManagerConfig {
                recycling_method: RecyclingMethod::Fast,
            },
        ))
        .max_size(CONNECTIONS)
        .runtime(Runtime::Tokio1)
        .wait_timeout(Some(Duration::from_secs(30)))
        .build()
        .map_err(|e| failed(why(e)))?;
        let db = Self {
            pool,
            schema: quoted(name),
        };
        let name = name.to_owned();
        // The connections stay on the runtime they start on.
        runtime()
            .spawn(async move { db.set_up(&name).await.map(|()| db) })
            .await
            .map_err(failed)?
    }

    async fn set_up(&self, name: &str) -> Result<()> {
        let mut c = self.connection().await?;
        let sql = |e: Error| failed(why(e));
        let t = c.transaction().await.map_err(sql)?;
        t.execute("SELECT pg_advisory_xact_lock($1)", &[&SETTING_UP])
            .await
            .map_err(sql)?;
        // Asked first, because making one takes a right that an account
        // which was given a schema does not need.
        let there = t
            .query_opt("SELECT 1 FROM pg_namespace WHERE nspname = $1", &[&name])
            .await
            .map_err(sql)?;
        let mut all = String::new();
        if there.is_none() {
            all += &format!("CREATE SCHEMA {};\n", self.schema);
        }
        all += &self.tables();
        t.batch_execute(&all).await.map_err(sql)?;
        t.commit().await.map_err(sql)
    }

    /// The commands that make every table and index.
    fn tables(&self) -> String {
        let mut kinds: Vec<&str> = INDEXES.iter().map(|(kind, _)| *kind).collect();
        kinds.extend(BY_ID);
        kinds.sort_unstable();
        kinds.dedup();
        // No word about each one that is there already.
        let mut out = String::from("SET LOCAL client_min_messages = warning;\n");
        for kind in kinds {
            out += &format!(
                "CREATE TABLE IF NOT EXISTS {} (id text COLLATE \"C\" PRIMARY KEY, rev bigint NOT NULL, body jsonb NOT NULL);\n",
                self.table(kind)
            );
        }
        for (kind, of) in INDEXES {
            let lists: Vec<&str> = of.iter().copied().filter(|f| is_list(kind, f)).collect();
            let (using, class, fields) = if lists.is_empty() {
                ("btree", "", *of)
            } else {
                ("gin", " jsonb_path_ops", &*lists)
            };
            let named = quoted(&format!("{kind}_by_{}", fields.join("_")));
            let fields: Vec<String> = fields
                .iter()
                .map(|f| format!("(body->'{f}'){class}"))
                .collect();
            out += &format!(
                "CREATE INDEX IF NOT EXISTS {named} ON {} USING {using} ({});\n",
                self.table(kind),
                fields.join(", "),
            );
        }
        out
    }

    fn table(&self, kind: &str) -> String {
        format!("{}.{}", self.schema, quoted(kind))
    }

    async fn connection(&self) -> Result<Object> {
        self.pool.get().await.map_err(|e| match e {
            PoolError::Backend(e) => failed(why(e)),
            e => failed(why(e)),
        })
    }

    /// End every connection of this pool from the database's side, for tests.
    #[doc(hidden)]
    pub async fn end_connections(&self) -> Result<()> {
        let mut held = Vec::new();
        for _ in 0..self.pool.status().size {
            held.push(self.connection().await?);
        }
        let Some((last, others)) = held.split_last() else {
            return Ok(());
        };
        for c in others {
            let r = c.query_one("SELECT pg_backend_pid()", &[]).await;
            let pid: i32 = r.map_err(|e| failed(why(e)))?.get(0);
            let sql = "SELECT pg_terminate_backend($1)";
            let r = last.execute(sql, &[&pid]).await;
            r.map_err(|e| failed(why(e)))?;
        }
        let _ = last
            .execute("SELECT pg_terminate_backend(pg_backend_pid())", &[])
            .await;
        Ok(())
    }

    /// The rows of a query, asked again if the connection turns out to have
    /// ended since it was last used, as after a restart of the database.
    async fn rows(&self, sql: &str, params: &[Param]) -> Result<Vec<Row>> {
        let params: Vec<&(dyn ToSql + Sync)> = params.iter().map(|p| &**p as _).collect();
        let mut again = true;
        loop {
            let c = self.connection().await?;
            let asked = async {
                let s = c.prepare_cached(sql).await?;
                c.query(&s, &params).await
            };
            match asked.await {
                Err(e) if again && ended(&e) => again = false,
                done => return done.map_err(|e| failed(why(e))),
            }
        }
    }

    /// Make the changes, in the order of the kinds, but do not commit them.
    async fn write(
        &self,
        t: &deadpool_postgres::Transaction<'_>,
        kinds: &BTreeMap<&'static str, Kind>,
        rev: i64,
    ) -> Result<bool, Error> {
        for (kind, k) in kinds {
            let table = self.table(kind);
            let s = t
                .prepare_cached(&format!(
                    "SELECT id, rev FROM {table} WHERE id = ANY($1) ORDER BY id FOR UPDATE"
                ))
                .await?;
            let now: BTreeMap<String, i64> = t
                .query(&s, &[&k.was.iter().map(|(id, _)| id).collect::<Vec<_>>()])
                .await?
                .iter()
                .map(|r| (r.get(0), r.get(1)))
                .collect();
            let as_it_was = k.was.iter().all(|(id, was)| match was {
                Was::Any => true,
                Was::Missing => !now.contains_key(id),
                Was::At(rev) => now.get(id) == Some(rev),
            });
            if !as_it_was {
                return Ok(false);
            }
            for (docs, on_conflict) in [
                // Someone else may have made it since the look above.
                (&k.new, "NOTHING"),
                (
                    &k.put,
                    "UPDATE SET rev = excluded.rev, body = excluded.body",
                ),
            ] {
                if docs.0.is_empty() {
                    continue;
                }
                let on = if on_conflict == "NOTHING" {
                    ""
                } else {
                    "(id) "
                };
                let s = t
                    .prepare_cached(&format!(
                        "INSERT INTO {table} (id, rev, body) \
                         SELECT d.id, $1, d.body::jsonb FROM unnest($2::text[], $3::text[]) AS d(id, body) \
                         ON CONFLICT {on}DO {on_conflict}"
                    ))
                    .await?;
                let n = t.execute(&s, &[&rev, &docs.0, &docs.1]).await?;
                if n != docs.0.len() as u64 {
                    return Ok(false);
                }
            }
            if !k.hold.is_empty() {
                let s = format!("UPDATE {table} SET rev = $1 WHERE id = ANY($2)");
                let s = t.prepare_cached(&s).await?;
                t.execute(&s, &[&rev, &k.hold]).await?;
            }
            if !k.delete.is_empty() {
                let s = format!("DELETE FROM {table} WHERE id = ANY($1)");
                let s = t.prepare_cached(&s).await?;
                t.execute(&s, &[&k.delete]).await?;
            }
        }
        Ok(true)
    }
}

fn tls(ca: Option<&[u8]>) -> Result<rustls::ClientConfig> {
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let builder = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(failed)?;
    let Some(pem) = ca else {
        let builder = builder.with_platform_verifier().map_err(failed)?;
        return Ok(builder.with_no_client_auth());
    };
    let mut roots = rustls::RootCertStore::empty();
    for cert in CertificateDer::pem_slice_iter(pem) {
        let cert = cert.map_err(|e| failed(format!("ca_file: {e}")))?;
        roots
            .add(cert)
            .map_err(|e| failed(format!("ca_file: {e}")))?;
    }
    if roots.is_empty() {
        return Err(failed("ca_file: no certificate in it"));
    }
    Ok(builder.with_root_certificates(roots).with_no_client_auth())
}

/// The connection is gone, and nothing was done with what was asked.
fn ended(e: &Error) -> bool {
    e.is_closed()
        || matches!(
            e.code(),
            Some(&SqlState::ADMIN_SHUTDOWN | &SqlState::CRASH_SHUTDOWN)
        )
}

/// Whether to start again: another commit was in the way.
fn clashed(e: &Error) -> bool {
    matches!(
        e.code(),
        Some(
            &SqlState::T_R_DEADLOCK_DETECTED
                | &SqlState::T_R_SERIALIZATION_FAILURE
                | &SqlState::UNIQUE_VIOLATION
        )
    )
}

/// The changes of one kind.
#[derive(Default)]
struct Kind {
    was: Vec<(String, Was)>,
    /// Ids and documents that must not be there yet.
    new: (Vec<String>, Vec<String>),
    put: (Vec<String>, Vec<String>),
    hold: Vec<String>,
    delete: Vec<String>,
}

fn by_kind(ops: Vec<Op>) -> Result<BTreeMap<&'static str, Kind>> {
    let mut out: BTreeMap<&'static str, Kind> = BTreeMap::new();
    for op in ops {
        let k = out.entry(op.kind).or_default();
        k.was.push((op.id.clone(), op.was));
        match op.change {
            Change::Hold => k.hold.push(op.id),
            Change::Delete => k.delete.push(op.id),
            Change::Put(body) => {
                for (field, v) in &body {
                    if v.is_array() && is_indexed(op.kind, field) && !is_list(op.kind, field) {
                        return Err(failed(format!("{}.{field} is a list", op.kind)));
                    }
                }
                let docs = if op.was == Was::Missing {
                    &mut k.new
                } else {
                    &mut k.put
                };
                docs.0.push(op.id);
                docs.1.push(escaped(Value::Object(body)).to_string());
            }
        }
    }
    Ok(out)
}

/// Stands for NUL and for itself in what is stored, with `0` or `1` behind
/// it. A character for private use, so hardly any text has it.
const MARK: char = '\u{E000}';

fn each_text(v: Value, change: &dyn Fn(String) -> String) -> Value {
    match v {
        Value::String(s) => Value::String(change(s)),
        Value::Array(a) => a.into_iter().map(|v| each_text(v, change)).collect(),
        Value::Object(o) => o
            .into_iter()
            .map(|(k, v)| (change(k), each_text(v, change)))
            .collect(),
        other => other,
    }
}

fn escaped(v: Value) -> Value {
    each_text(v, &|s| {
        if !s.contains(['\0', MARK]) {
            return s;
        }
        s.replace(MARK, "\u{E000}1").replace('\0', "\u{E000}0")
    })
}

fn plain(v: Value) -> Value {
    each_text(v, &|s| {
        if !s.contains(MARK) {
            return s;
        }
        s.replace("\u{E000}0", "\0")
            .replace("\u{E000}1", "\u{E000}")
    })
}

fn parse(row: &Row) -> Result<Doc> {
    let id: String = row.get(0);
    let body: &str = row.get(2);
    match serde_json::from_str(body).map(plain) {
        Ok(Value::Object(body)) => Ok(Doc {
            id,
            rev: row.get(1),
            body,
        }),
        Ok(_) => Err(failed(format!("{id} is not a record"))),
        Err(e) => Err(failed(format!("{id}: {e}"))),
    }
}

/// What a query looks for, as a condition and its values.
fn condition(kind: &str, q: &Query) -> (String, Vec<Param>) {
    let mut all = Vec::new();
    let mut params: Vec<Param> = Vec::new();
    for (f, v) in &q.is {
        params.push(Box::new(escaped(v.clone()).to_string()));
        // `@>` also finds one value of a list, but only a list has an index
        // for it.
        let verb = if is_indexed(kind, f) && !is_list(kind, f) {
            "="
        } else {
            "@>"
        };
        all.push(format!("body->'{f}' {verb} ${}::text::jsonb", params.len()));
    }
    for (list, verb) in [(&q.above, ">"), (&q.from, ">="), (&q.below, "<")] {
        for (f, v) in list {
            // For jsonb, every text is above every number.
            if let Value::String(s) = v {
                params.push(Box::new(s.clone()));
                all.push(format!(
                    "(jsonb_typeof(body->'{f}') = 'string' AND (body->>'{f}') COLLATE \"C\" {verb} ${}::text)",
                    params.len()
                ));
            } else {
                params.push(Box::new(v.to_string()));
                all.push(format!(
                    "(jsonb_typeof(body->'{f}') = 'number' AND body->'{f}' {verb} ${}::text::jsonb)",
                    params.len()
                ));
            }
        }
    }
    if all.is_empty() {
        all.push("true".into());
    }
    (all.join(" AND "), params)
}

#[async_trait]
impl Driver for Postgres {
    async fn get(&self, kind: &'static str, ids: Vec<String>) -> Result<Vec<Doc>> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let sql = format!(
            "SELECT id, rev, body::text FROM {} WHERE id = ANY($1)",
            self.table(kind)
        );
        let rows = self.rows(&sql, &[Box::new(ids)]).await?;
        rows.iter().map(parse).collect()
    }

    async fn find(&self, kind: &'static str, q: Query) -> Result<Vec<Doc>> {
        let (found, mut params) = condition(kind, &q);
        let mut body = "body".to_owned();
        if !q.without.is_empty() {
            let out: Vec<String> = q.without.iter().map(|f| (*f).to_owned()).collect();
            params.push(Box::new(out));
            body = format!("(body - ${}::text[])", params.len());
        }
        let mut sql = format!(
            "SELECT id, rev, {body}::text FROM {} WHERE {found}",
            self.table(kind)
        );
        if let Some(n) = q.limit {
            if let Some((field, largest_first)) = q.sort {
                let way = if largest_first { " DESC" } else { "" };
                sql += &format!(" ORDER BY body->'{field}'{way}");
            }
            params.push(Box::new(i64::try_from(n).unwrap_or(i64::MAX)));
            sql += &format!(" LIMIT ${}", params.len());
        }
        let rows = self.rows(&sql, &params).await?;
        let mut docs: Vec<Doc> = rows.iter().map(parse).collect::<Result<_>>()?;
        if let Some((field, largest_first)) = q.sort {
            let of = |d: &Doc| d.body.get(field).cloned().unwrap_or(Value::Null);
            if q.limit.is_some() && docs.iter().any(|d| of(d).is_string()) {
                // Which ones the limit left out went by the database's own
                // order of text.
                return Err(failed(format!("{kind}: the first by {field}, a text")));
            }
            docs.sort_by(|a, b| {
                let o = memory::order(&of(a), &of(b));
                if largest_first { o.reverse() } else { o }
            });
        }
        Ok(docs)
    }

    async fn count(&self, kind: &'static str, q: Query) -> Result<usize> {
        let (found, params) = condition(kind, &q);
        let sql = format!("SELECT count(*) FROM {} WHERE {found}", self.table(kind));
        let rows = self.rows(&sql, &params).await?;
        let n: i64 = rows.first().map_or(0, |r| r.get(0));
        usize::try_from(n).map_err(failed)
    }

    async fn commit(&self, ops: Vec<Op>, rev: i64) -> Result<bool> {
        let kinds = by_kind(ops)?;
        let mut again = true;
        loop {
            let mut c = self.connection().await?;
            let written = async {
                let t = c.transaction().await?;
                Ok(if self.write(&t, &kinds, rev).await? {
                    Some(t)
                } else {
                    t.rollback().await?;
                    None
                })
            };
            return match written.await {
                // If the connection ends in the middle of this, nobody here
                // can tell whether it was done.
                Ok(Some(t)) => match t.commit().await {
                    Ok(()) => Ok(true),
                    Err(e) if clashed(&e) => Ok(false),
                    Err(e) => Err(failed(why(e))),
                },
                Ok(None) => Ok(false),
                Err(e) if clashed(&e) => Ok(false),
                Err(e) if again && ended(&e) => {
                    again = false;
                    continue;
                }
                Err(e) => Err(failed(why(e))),
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A kind that is not named would have no table.
    #[test]
    fn every_kind_has_a_table() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/docs");
        let mut kinds = Vec::new();
        let mut paths = vec![dir];
        while let Some(path) = paths.pop() {
            if path.is_dir() {
                let inside = std::fs::read_dir(path).unwrap();
                paths.extend(inside.map(|f| f.unwrap().path()));
                continue;
            }
            let text = std::fs::read_to_string(path).unwrap();
            for line in text.lines() {
                let kind = line.trim().strip_prefix("const KIND: &'static str = \"");
                kinds.extend(kind.map(|k| k.trim_end_matches("\";").to_owned()));
            }
        }
        assert!(kinds.len() > 30, "{kinds:?}");
        for k in &kinds {
            let indexed = INDEXES.iter().any(|(i, _)| i == k);
            assert!(indexed != BY_ID.contains(&&**k), "{k}: INDEXES or BY_ID");
        }
        for (kind, field) in LISTS {
            assert!(is_indexed(kind, field), "{kind}.{field} is in INDEXES");
        }
    }

    #[test]
    fn any_text_comes_back_as_it_went() {
        let v = json!({ "a\0": ["x\0y", "\u{E000}", "\u{E000}0", "\0\u{E000}1\0"], "n": 5 });
        let stored = escaped(v.clone());
        assert!(!stored.to_string().contains("\\u0000"));
        assert_eq!(plain(stored), v);
    }

    #[test]
    fn a_connection_is_encrypted_unless_the_address_says_no() {
        // Nothing listens there, so all this shows is that a wrong file is
        // refused before anything is sent.
        let to = "postgres://u:secret@127.0.0.1:1/db";
        let e = crate::sync::wait(Postgres::open(to, "patina", Some(b"no PEM")))
            .err()
            .unwrap()
            .to_string();
        assert!(e.contains("ca_file"), "{e}");
        let e = crate::sync::wait(Postgres::open(to, "patina", None))
            .err()
            .unwrap()
            .to_string();
        assert!(e.contains("connecting") && !e.contains("secret"), "{e}");
    }
}
