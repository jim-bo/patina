//! Documents in memory, gone when dropped: for tests, and the shortest
//! statement of what a [`Driver`] does.

use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;

use async_trait::async_trait;
use patina_core::Result;
use serde_json::Value;

use super::{Body, Change, Doc, Driver, Op, Query, Was};
use crate::sync::Locked;

type Kind = BTreeMap<String, (i64, Body)>;

#[derive(Default)]
pub struct Memory {
    kinds: Mutex<HashMap<&'static str, Kind>>,
}

pub(super) fn order(a: &Value, b: &Value) -> Ordering {
    match (a, b) {
        (Value::Number(a), Value::Number(b)) => match (a.as_i64(), b.as_i64()) {
            (Some(a), Some(b)) => a.cmp(&b),
            _ => a
                .as_f64()
                .partial_cmp(&b.as_f64())
                .unwrap_or(Ordering::Equal),
        },
        (Value::String(a), Value::String(b)) => a.cmp(b),
        _ => Ordering::Equal,
    }
}

/// Whether `field` is there, comparable to `v`, and `wanted` against it.
fn compares(body: &Body, field: &str, v: &Value, wanted: &[Ordering]) -> bool {
    body.get(field).is_some_and(|x| {
        std::mem::discriminant(x) == std::mem::discriminant(v) && wanted.contains(&order(x, v))
    })
}

fn matches(body: &Body, q: &Query) -> bool {
    use Ordering::{Equal, Greater, Less};
    q.is.iter().all(|(f, v)| match body.get(*f) {
        Some(Value::Array(a)) => a.contains(v),
        Some(x) => x == v,
        None => false,
    }) && q
        .above
        .iter()
        .all(|(f, v)| compares(body, f, v, &[Greater]))
        && q.from
            .iter()
            .all(|(f, v)| compares(body, f, v, &[Greater, Equal]))
        && q.below.iter().all(|(f, v)| compares(body, f, v, &[Less]))
}

#[async_trait]
impl Driver for Memory {
    async fn get(&self, kind: &'static str, ids: Vec<String>) -> Result<Vec<Doc>> {
        let kinds = self.kinds.locked();
        let docs = kinds.get(kind);
        Ok(ids
            .into_iter()
            .filter_map(|id| {
                let (rev, body) = docs?.get(&id)?.clone();
                Some(Doc { id, rev, body })
            })
            .collect())
    }

    async fn find(&self, kind: &'static str, q: Query) -> Result<Vec<Doc>> {
        let kinds = self.kinds.locked();
        let mut found: Vec<(&String, &(i64, Body))> = kinds
            .get(kind)
            .into_iter()
            .flatten()
            .filter(|(_, (_, body))| matches(body, &q))
            .collect();
        if let Some((field, largest_first)) = q.sort {
            found.sort_by(|(_, (_, a)), (_, (_, b))| {
                let o = order(
                    a.get(field).unwrap_or(&Value::Null),
                    b.get(field).unwrap_or(&Value::Null),
                );
                if largest_first { o.reverse() } else { o }
            });
        }
        Ok(found
            .into_iter()
            .take(q.limit.unwrap_or(usize::MAX))
            .map(|(id, (rev, body))| {
                let mut body = body.clone();
                body.retain(|k, _| !q.without.contains(&k.as_str()));
                Doc {
                    id: id.clone(),
                    rev: *rev,
                    body,
                }
            })
            .collect())
    }

    async fn count(&self, kind: &'static str, q: Query) -> Result<usize> {
        Ok(self.find(kind, q).await?.len())
    }

    async fn commit(&self, ops: Vec<Op>, rev: i64) -> Result<bool> {
        let mut kinds = self.kinds.locked();
        let as_it_was = ops.iter().all(|op| {
            let now = kinds.get(op.kind).and_then(|k| k.get(&op.id));
            match op.was {
                Was::Any => true,
                Was::Missing => now.is_none(),
                Was::At(rev) => now.is_some_and(|(r, _)| *r == rev),
            }
        });
        if !as_it_was {
            return Ok(false);
        }
        for op in ops {
            let docs = kinds.entry(op.kind).or_default();
            match op.change {
                Change::Hold => {
                    if let Some(d) = docs.get_mut(&op.id) {
                        d.0 = rev;
                    }
                }
                Change::Put(body) => {
                    docs.insert(op.id, (rev, body));
                }
                Change::Delete => {
                    docs.remove(&op.id);
                }
            }
        }
        Ok(true)
    }
}
