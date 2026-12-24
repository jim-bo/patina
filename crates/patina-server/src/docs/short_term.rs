//! What a server only keeps for a while, such as a sign-in on its way to the
//! provider and back, or the lock on a project being changed. Every copy of
//! the server has to see it, because the next request may reach another one.
//!
//! With documents it is in the database. With SQLite there is one server, and
//! it is in that server's memory.

use std::collections::HashMap;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use patina_core::Result;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use super::memory::Memory;
use super::{Docs, Files, Query, Row, failed, key, random, whole};
use crate::sync::{Locked, runtime};

/// How long a lock outlives the server that holds it, should that stop.
pub const LOCK: Duration = Duration::from_secs(30);

/// Records of one sort that are kept at most; those that end first go first.
const MOST: usize = 100_000;
/// How often records that have ended are cleared away.
const CLEAR_EVERY_MS: i64 = 60_000;
/// Records cleared away in one commit.
const CLEAR_AT_ONCE: usize = 200;

#[derive(Serialize, Deserialize)]
struct Kept {
    what: String,
    id: String,
    /// In milliseconds since 1970. It has ended from then on, also while it
    /// is still there.
    until: i64,
    /// JSON.
    value: String,
}

impl Row for Kept {
    const KIND: &'static str = "short_term";

    fn key(&self) -> String {
        key(&[&self.what, &self.id])
    }
}

/// Milliseconds since 1970.
pub(crate) fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

fn millis(d: Duration) -> i64 {
    i64::try_from(d.as_millis()).unwrap_or(i64::MAX)
}

/// Cheap to clone.
#[derive(Clone)]
pub struct ShortTerm {
    docs: Docs,
    /// No other server sees these records, so locks in memory are enough.
    alone: bool,
    /// Who waits for a lock in this server, by the lock's name.
    waiting: Arc<Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>>,
    cleared: Arc<AtomicI64>,
}

/// No record here is long enough to need a file.
struct NoFiles;

#[async_trait::async_trait]
impl Files for NoFiles {
    async fn put(&self, name: &str, _: Vec<u8>) -> Result<()> {
        Err(failed(format!("{name}: no files here")))
    }

    async fn get(&self, _: &str) -> Result<Option<Vec<u8>>> {
        Ok(None)
    }

    async fn delete(&self, _: &str) -> Result<()> {
        Ok(())
    }
}

impl ShortTerm {
    /// Shared by every server on the database.
    pub fn shared(docs: Docs) -> Self {
        Self {
            docs,
            alone: false,
            waiting: Arc::default(),
            cleared: Arc::new(AtomicI64::new(now_ms())),
        }
    }

    /// In this server's memory.
    pub fn alone() -> Self {
        Self {
            alone: true,
            ..Self::shared(Docs::new(Memory::default(), NoFiles))
        }
    }

    /// Whether no other server sees these records.
    pub fn is_alone(&self) -> bool {
        self.alone
    }

    pub async fn put<T: Serialize + Sync>(
        &self,
        what: &str,
        id: &str,
        value: &T,
        lasts: Duration,
    ) -> Result<()> {
        let kept = Kept {
            what: what.to_owned(),
            id: id.to_owned(),
            until: now_ms().saturating_add(millis(lasts)),
            value: serde_json::to_string(value).map_err(failed)?,
        };
        self.clear_now_and_then();
        whole!(self.docs, |t| { t.put(&kept) })
    }

    pub async fn get<T: DeserializeOwned>(&self, what: &str, id: &str) -> Result<Option<T>> {
        let kept: Option<Kept> = self.docs.get(&key(&[what, id])).await?;
        value_at(kept, now_ms())
    }

    /// Every record of a sort.
    pub async fn all<T: DeserializeOwned>(&self, what: &str) -> Result<Vec<T>> {
        let q = Query::of("what", what).above("until", now_ms());
        let kept: Vec<Kept> = self.docs.find(q).await?;
        let now = now_ms();
        let all = kept.into_iter().map(|k| value_at(Some(k), now));
        Ok(all
            .collect::<Result<Vec<_>>>()?
            .into_iter()
            .flatten()
            .collect())
    }

    /// Every record of a sort, in the order of their ids, which are gone
    /// after that. Only for a sort that one server alone reads.
    pub async fn take_all<T: DeserializeOwned>(&self, what: &str) -> Result<Vec<T>> {
        let mut kept: Vec<Kept> = self.docs.find(Query::of("what", what)).await?;
        kept.sort_by(|a, b| a.id.cmp(&b.id));
        for some in kept.chunks(CLEAR_AT_ONCE) {
            whole!(self.docs, |t| {
                for k in some {
                    t.delete::<Kept>(&k.key());
                }
                Ok(())
            })?;
        }
        let now = now_ms();
        let all = kept.into_iter().map(|k| value_at(Some(k), now));
        all.filter_map(Result::transpose).collect()
    }

    pub async fn remove(&self, what: &str, id: &str) -> Result<()> {
        whole!(self.docs, |t| {
            t.delete::<Kept>(&key(&[what, id]));
            Ok(())
        })
    }

    /// The record, for whoever asks first: after that it is gone.
    pub async fn take<T: DeserializeOwned + Serialize + Send>(
        &self,
        what: &str,
        id: &str,
    ) -> Result<Option<T>> {
        self.change(what, id, None, Option::take).await
    }

    /// Change a record as one step. `f` gets it, or `None`, and leaves what
    /// is to be kept, for `lasts` from now if it was changed. Without
    /// `lasts` it ends when it would have. `f` may run several times.
    pub async fn change<T, R>(
        &self,
        what: &str,
        id: &str,
        lasts: impl Into<Option<Duration>> + Send,
        mut f: impl FnMut(&mut Option<T>) -> R + Send,
    ) -> Result<R>
    where
        T: DeserializeOwned + Serialize + Send,
        R: Send,
    {
        self.change_all(what, &[id.to_owned()], lasts, |all| f(&mut all[0]))
            .await
    }

    /// [`Self::change`], for several records together.
    pub async fn change_all<T, R>(
        &self,
        what: &str,
        ids: &[String],
        lasts: impl Into<Option<Duration>> + Send,
        mut f: impl FnMut(&mut [Option<T>]) -> R + Send,
    ) -> Result<R>
    where
        T: DeserializeOwned + Serialize + Send,
        R: Send,
    {
        let lasts = lasts.into();
        self.clear_now_and_then();
        whole!(self.docs, |t| {
            let now = now_ms();
            let mut all = Vec::with_capacity(ids.len());
            let mut was = Vec::with_capacity(ids.len());
            for id in ids {
                let kept: Option<Kept> = t.get(&key(&[what, id])).await?;
                let kept = kept.filter(|k| k.until > now);
                was.push(kept.as_ref().map(|k| (k.until, k.value.clone())));
                all.push(value_at(kept, now)?);
            }
            let out = f(&mut all);
            for ((id, v), was) in ids.iter().zip(&all).zip(was) {
                let new = v.as_ref().map(serde_json::to_string).transpose();
                let new = new.map_err(failed)?;
                let end = was.as_ref().map_or(now, |(end, _)| *end);
                if new == was.map(|(_, v)| v) {
                    continue;
                }
                match new {
                    Some(value) => t.put(&Kept {
                        what: what.to_owned(),
                        id: id.clone(),
                        until: lasts.map_or(end, |l| now.saturating_add(millis(l))),
                        value,
                    })?,
                    None => t.delete::<Kept>(&key(&[what, id])),
                }
            }
            Ok(out)
        })
    }

    /// Wait until nobody else holds the lock `name`, on any server, and hold
    /// it until the answer is dropped.
    pub async fn lock(&self, name: &str) -> Result<Lock> {
        let mine = {
            let mut all = self.waiting.locked();
            if all.len() > 1000 {
                // Locks that nobody holds or waits for.
                all.retain(|_, m| Arc::strong_count(m) > 1);
            }
            all.entry(name.to_owned()).or_default().clone()
        };
        let here = mine.lock_owned().await;
        if self.alone {
            return Ok(Lock {
                here: Some(here),
                everywhere: None,
            });
        }
        // On its own, so that a lock taken for a request that is gone by then
        // is let go of again.
        let (all, name) = (self.clone(), name.to_owned());
        let (to, taken) = tokio::sync::oneshot::channel();
        runtime().spawn(async move {
            let holder = format!("{:016x}", random()?);
            let mut pause = 20;
            while !to.is_closed() {
                match all.hold(&name, &holder).await {
                    Ok(true) => {
                        let _ = to.send(Ok(all.held(name, holder, here)));
                        return Ok(());
                    }
                    Ok(false) => {}
                    Err(e) => {
                        let _ = to.send(Err(e));
                        return Ok(());
                    }
                }
                let ms = pause / 2 + random()? % pause;
                tokio::time::sleep(Duration::from_millis(ms)).await;
                pause = (pause * 2).min(500);
            }
            Ok::<_, patina_core::PatinaError>(())
        });
        taken.await.map_err(failed)?
    }

    fn held(self, name: String, holder: String, here: tokio::sync::OwnedMutexGuard<()>) -> Lock {
        let (all, n, h) = (self.clone(), name.clone(), holder.clone());
        let renewing = runtime().spawn(async move {
            loop {
                tokio::time::sleep(LOCK / 3).await;
                match all.hold(&n, &h).await {
                    Ok(true) => {}
                    Ok(false) => {
                        log::error!("the lock {n} went to another server while it was held");
                        return;
                    }
                    Err(e) => log::warn!("the lock {n}: {e}"),
                }
            }
        });
        Lock {
            here: Some(here),
            everywhere: Some(Held {
                all: self,
                name,
                holder,
                renewing,
            }),
        }
    }

    /// Take a lock that is free, or keep one longer. False if someone else
    /// has it.
    async fn hold(&self, name: &str, holder: &str) -> Result<bool> {
        let id = key(&["lock", name]);
        whole!(self.docs, |t| {
            let now = now_ms();
            let kept: Option<Kept> = t.get(&id).await?;
            let by: Option<String> = value_at(kept, now)?;
            if by.is_some_and(|b| b != holder) {
                return Ok(false);
            }
            t.put(&Kept {
                what: "lock".into(),
                id: name.to_owned(),
                until: now.saturating_add(millis(LOCK)),
                value: serde_json::to_string(holder).map_err(failed)?,
            })?;
            Ok(true)
        })
    }

    async fn let_go(&self, name: &str, holder: &str) -> Result<()> {
        self.change("lock", name, None, |by: &mut Option<String>| {
            if by.as_deref() == Some(holder) {
                *by = None;
            }
        })
        .await
    }

    fn clear_now_and_then(&self) {
        let (now, last) = (now_ms(), self.cleared.load(Ordering::Relaxed));
        if now - last < CLEAR_EVERY_MS
            || self
                .cleared
                .compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed)
                .is_err()
        {
            return;
        }
        let all = self.clone();
        runtime().spawn(async move {
            if let Err(e) = all.clear(MOST).await {
                log::warn!("could not clear away what has ended: {e}");
            }
        });
    }

    /// Remove what has ended and, of a sort with more than `most` records,
    /// those that end first.
    pub async fn clear(&self, most: usize) -> Result<()> {
        // What ends this very millisecond has ended ([`Kept::until`]).
        let ended = || Query::all().below("until", now_ms() + 1);
        while self
            .remove_some(ended().by("until").limit(CLEAR_AT_ONCE))
            .await?
            == CLEAR_AT_ONCE
        {}
        // Only failed sign-ins can be made in any number by anyone.
        let of = || Query::of("what", crate::throttle::FAILURES);
        let mut over = self.docs.count::<Kept>(of()).await?.saturating_sub(most);
        while over > 0 {
            let some = of().by("until").limit(over.min(CLEAR_AT_ONCE));
            match self.remove_some(some).await? {
                0 => break,
                n => over = over.saturating_sub(n),
            }
        }
        Ok(())
    }

    async fn remove_some(&self, which: Query) -> Result<usize> {
        whole!(self.docs, |t| {
            let found: Vec<Kept> = t.find(which.clone()).await?;
            for k in &found {
                t.delete::<Kept>(&k.key());
            }
            Ok(found.len())
        })
    }
}

fn value_at<T: DeserializeOwned>(kept: Option<Kept>, now: i64) -> Result<Option<T>> {
    kept.filter(|k| k.until > now)
        .map(|k| serde_json::from_str(&k.value).map_err(failed))
        .transpose()
}

struct Held {
    all: ShortTerm,
    name: String,
    holder: String,
    renewing: tokio::task::JoinHandle<()>,
}

/// A lock that is held until this is dropped.
#[must_use]
pub struct Lock {
    here: Option<tokio::sync::OwnedMutexGuard<()>>,
    everywhere: Option<Held>,
}

impl Drop for Lock {
    fn drop(&mut self) {
        let here = self.here.take();
        let Some(held) = self.everywhere.take() else {
            return;
        };
        held.renewing.abort();
        // Whoever waits in this server goes on once the others may.
        runtime().spawn(async move {
            // A renewal cut short may still be on its way to the database.
            let _ = held.renewing.await;
            if let Err(e) = held.all.let_go(&held.name, &held.holder).await {
                log::warn!("the lock {}: {e}", held.name);
            }
            drop(here);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LONG: Duration = Duration::from_secs(60);

    /// Two servers on one database.
    fn two() -> [ShortTerm; 2] {
        let docs = Docs::new(Memory::default(), NoFiles);
        [docs.another_server(), docs].map(ShortTerm::shared)
    }

    #[tokio::test]
    async fn all_of_a_sort_are_taken_in_order_and_once() {
        let [a, b] = two();
        for id in ["2", "1", "3"] {
            a.put("letter", id, &id, LONG).await.unwrap();
        }
        a.put("letter", "0", &"late", Duration::ZERO).await.unwrap();
        a.put("other", "4", &"4", LONG).await.unwrap();
        a.remove("letter", "3").await.unwrap();
        let got: Vec<String> = b.take_all("letter").await.unwrap();
        assert_eq!(got, ["1", "2"]);
        assert!(b.take_all::<String>("letter").await.unwrap().is_empty());
        assert_eq!(b.all::<String>("other").await.unwrap(), ["4"]);
    }

    #[tokio::test]
    async fn what_one_server_keeps_another_takes_once() {
        let [a, b] = two();
        a.put("code", "x", &7, LONG).await.unwrap();
        assert_eq!(b.get::<i32>("code", "x").await.unwrap(), Some(7));
        assert_eq!(b.get::<i32>("other", "x").await.unwrap(), None);
        assert_eq!(b.take::<i32>("code", "x").await.unwrap(), Some(7));
        assert_eq!(a.take::<i32>("code", "x").await.unwrap(), None);
    }

    #[tokio::test]
    async fn a_change_does_not_make_a_record_last_longer_unless_it_says_so() {
        let [a, b] = two();
        let end = async || a.docs.find::<Kept>(Query::all()).await.unwrap()[0].until;
        a.put("device", "x", &1, LONG).await.unwrap();
        let first = end().await;
        let more = |n: &mut Option<i32>| *n = n.map(|n| n + 1);
        b.change("device", "x", None, more).await.unwrap();
        assert_eq!(end().await, first);
        b.change("device", "x", LONG * 2, more).await.unwrap();
        assert!(end().await > first);
        assert_eq!(a.get::<i32>("device", "x").await.unwrap(), Some(3));
    }

    #[tokio::test]
    async fn of_many_who_take_one_gets_it() {
        let all = two();
        all[0].put("code", "x", &7, LONG).await.unwrap();
        let mut takers = tokio::task::JoinSet::new();
        for i in 0..20 {
            let s = all[i % 2].clone();
            takers.spawn(async move { s.take::<i32>("code", "x").await.unwrap() });
        }
        let got = takers.join_all().await;
        assert_eq!(got.iter().flatten().count(), 1);
    }

    #[tokio::test]
    async fn what_has_ended_is_not_there_and_is_cleared_away() {
        let [a, _] = two();
        a.put("code", "old", &1, Duration::ZERO).await.unwrap();
        a.put("code", "new", &2, LONG).await.unwrap();
        assert_eq!(a.get::<i32>("code", "old").await.unwrap(), None);
        for i in 0..5 {
            let lasts = LONG * (i + 1);
            let id = i.to_string();
            a.put(crate::throttle::FAILURES, &id, &i, lasts)
                .await
                .unwrap();
        }
        a.clear(3).await.unwrap();
        let mut left: Vec<Kept> = a.docs.find(Query::all()).await.unwrap();
        left.sort_by(|a, b| a.id.cmp(&b.id));
        let ids: Vec<&str> = left.iter().map(|k| k.id.as_str()).collect();
        assert_eq!(ids, ["2", "3", "4", "new"]);
    }

    #[tokio::test]
    async fn one_at_a_time_holds_a_lock_whichever_server_it_is_on() {
        let all = two();
        let inside = Arc::new(AtomicI64::new(0));
        let mut tasks = tokio::task::JoinSet::new();
        for i in 0..12 {
            let (s, inside) = (all[i % 2].clone(), inside.clone());
            tasks.spawn(async move {
                let _lock = s.lock("p").await.unwrap();
                assert_eq!(inside.fetch_add(1, Ordering::SeqCst), 0);
                tokio::time::sleep(Duration::from_millis(3)).await;
                inside.fetch_sub(1, Ordering::SeqCst);
            });
        }
        tasks.join_all().await;
        // Another project's lock is another lock.
        let _p = all[0].lock("p").await.unwrap();
        let q = tokio::time::timeout(LONG, all[1].lock("q")).await;
        assert!(q.is_ok());
        let p = tokio::time::timeout(Duration::from_millis(200), all[1].lock("p")).await;
        assert!(p.is_err(), "it is held");
    }

    #[tokio::test]
    async fn a_request_that_goes_away_leaves_no_lock() {
        let [a, b] = two();
        for ms in 0..20 {
            let soon = Duration::from_micros(ms * 50);
            let _ = tokio::time::timeout(soon, a.lock("p")).await;
        }
        let p = tokio::time::timeout(LOCK / 2, b.lock("p")).await;
        assert!(p.is_ok());
    }

    #[tokio::test]
    async fn a_lock_whose_server_stopped_ends() {
        let [a, b] = two();
        // As a server that stopped leaves it, long enough ago.
        let gone = Duration::from_millis(50);
        a.put("lock", "p", &"someone", gone).await.unwrap();
        let _p = tokio::time::timeout(LONG, b.lock("p"))
            .await
            .unwrap()
            .unwrap();
    }

    #[test]
    fn a_lock_is_taken_from_code_that_is_not_async() {
        for s in [ShortTerm::alone(), two()[0].clone()] {
            drop(crate::sync::wait(s.lock("p")).unwrap());
            drop(crate::sync::wait(s.lock("p")).unwrap());
        }
    }
}
