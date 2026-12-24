//! Locks that outlive a panic, and waiting for the database from code that
//! is not async.
//!
//! A thread that panics while it holds a `std::sync` lock poisons it, and
//! `lock().expect(..)` then panics in every later caller: one bad request
//! would stop the job queue, the project map or the database for all the
//! requests after it, until the server restarts. These take the lock
//! whether or not it is poisoned. What the locks here guard is either
//! replaced whole or changed one step at a time, so the state a panic
//! leaves behind is still usable.

use std::sync::{Mutex, MutexGuard, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};

pub(crate) trait Locked<T: ?Sized> {
    /// Take the lock, poisoned or not.
    fn locked(&self) -> MutexGuard<'_, T>;
}

impl<T: ?Sized> Locked<T> for Mutex<T> {
    fn locked(&self) -> MutexGuard<'_, T> {
        self.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

pub(crate) trait Shared<T: ?Sized> {
    /// Take the lock for reading, poisoned or not.
    fn reading(&self) -> RwLockReadGuard<'_, T>;
    /// Take the lock for writing, poisoned or not.
    fn writing(&self) -> RwLockWriteGuard<'_, T>;
}

impl<T: ?Sized> Shared<T> for RwLock<T> {
    fn reading(&self) -> RwLockReadGuard<'_, T> {
        self.read().unwrap_or_else(PoisonError::into_inner)
    }

    fn writing(&self) -> RwLockWriteGuard<'_, T> {
        self.write().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The runtime that work goes to which must not depend on who asked for it:
/// a commit that has to finish although its request is gone, and the
/// connections of a database client. It lasts as long as the program.
pub(crate) fn runtime() -> &'static tokio::runtime::Runtime {
    static RUNTIME: std::sync::LazyLock<tokio::runtime::Runtime> = std::sync::LazyLock::new(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("patina-db")
            .enable_all()
            .build()
            .expect("start the database's threads")
    });
    &RUNTIME
}

/// The answer of `f`, for code that is not async: job threads, start-up,
/// the command line and tests. Blocks this thread, so a request handler
/// awaits instead.
///
/// It may be called with or without a runtime around it. Inside one, `f`
/// runs on a thread of its own, because a thread that already drives a
/// runtime cannot wait on it.
pub fn wait<F>(f: F) -> F::Output
where
    F: Future + Send,
    F::Output: Send,
{
    let Ok(rt) = tokio::runtime::Handle::try_current() else {
        return pollster::block_on(f);
    };
    let out = std::thread::scope(|s| s.spawn(|| rt.block_on(f)).join());
    out.unwrap_or_else(|e| std::panic::resume_unwind(e))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn waiting_works_inside_and_outside_a_runtime() {
        let answer = || async {
            tokio::task::yield_now().await;
            42
        };
        assert_eq!(wait(answer()), 42);
        for rt in [
            tokio::runtime::Builder::new_multi_thread().build().unwrap(),
            tokio::runtime::Builder::new_current_thread()
                .build()
                .unwrap(),
        ] {
            assert_eq!(rt.block_on(async { wait(answer()) }), 42);
            let blocking = rt.spawn_blocking(move || wait(answer()));
            assert_eq!(rt.block_on(blocking).unwrap(), 42);
        }
    }

    #[test]
    fn a_panic_under_the_lock_does_not_stop_later_callers() {
        let m = Arc::new(Mutex::new(1));
        let rw = Arc::new(RwLock::new(1));
        let (m2, rw2) = (m.clone(), rw.clone());
        let _ = std::thread::spawn(move || {
            let _a = m2.lock().unwrap();
            let _b = rw2.write().unwrap();
            panic!("on purpose");
        })
        .join();
        assert!(m.is_poisoned() && rw.is_poisoned());
        *m.locked() += 1;
        *rw.writing() += 1;
        assert_eq!((*m.locked(), *rw.reading()), (2, 2));
    }
}
