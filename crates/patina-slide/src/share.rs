//! Memory shared by everything that is open.
//!
//! One slide may keep plenty in memory. A server, or a training program that
//! reads a whole cohort, has dozens open at once, so each keeps less the more
//! there are.

use std::sync::atomic::{AtomicUsize, Ordering};

/// An amount of memory for all the open things of one kind.
pub(crate) struct Pool {
    open: AtomicUsize,
    total: usize,
    /// What one keeps however many there are.
    least: usize,
}

impl Pool {
    pub(crate) const fn new(total: usize, least: usize) -> Self {
        Self {
            open: AtomicUsize::new(0),
            total,
            least,
        }
    }

    /// Take part until the returned [`Share`] is dropped.
    pub(crate) fn join(&'static self) -> Share {
        self.open.fetch_add(1, Ordering::Relaxed);
        Share(self)
    }
}

pub(crate) struct Share(&'static Pool);

impl Share {
    /// How many bytes this one may keep now. Ask again before each addition:
    /// others come and go. One that is not read keeps what it had, so the
    /// whole can pass the total for a while.
    pub(crate) fn bytes(&self) -> usize {
        let open = self.0.open.load(Ordering::Relaxed).max(1);
        (self.0.total / open).max(self.0.least)
    }
}

impl Drop for Share {
    fn drop(&mut self) {
        self.0.open.fetch_sub(1, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_more_are_open_the_less_each_keeps() {
        static POOL: Pool = Pool::new(1000, 50);
        let one = POOL.join();
        assert_eq!(one.bytes(), 1000);
        let more: Vec<_> = (0..9).map(|_| POOL.join()).collect();
        assert_eq!(one.bytes(), 100);
        let most: Vec<_> = (0..90).map(|_| POOL.join()).collect();
        assert_eq!(one.bytes(), 50);
        drop((more, most));
        assert_eq!(one.bytes(), 1000);
    }
}
