//! Slowing down password guessing.
//!
//! Every password sign-in counts against the login typed and against the
//! caller's address. Once either count reaches its threshold, each further
//! attempt must wait: one delay after the threshold, then twice as long
//! after each further failure, up to a ceiling. A correct password clears
//! the account's count. There is no hard lockout, so someone guessing at an
//! account cannot lock its owner out for good; they only make each guess
//! slow. Counts are forgotten after a quiet period.
//!
//! An attempt is counted when it starts, before the password is checked,
//! so a burst of requests sent at once cannot slip past the limit. A
//! success then takes its own attempt back off the address's count.
//!
//! The counts are kept in [`ShortTerm`], so guessing through another copy
//! of the server counts too.
//!
//! Single sign-on, device codes approved through single sign-on and
//! one-time sign-in links do not pass through here.

use std::net::IpAddr;
use std::time::Duration;

use patina_core::Result;
use serde::{Deserialize, Serialize};

use crate::docs::{ShortTerm, now_ms};

/// `[auth.rate_limit]`: when password sign-in slows down.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct RateLimit {
    /// Failed sign-ins to one account before each further attempt must
    /// wait. 0 turns the per-account limit off.
    pub after_failures: u32,
    /// Failed sign-ins from one address (an IPv6 /64) before each further
    /// attempt must wait. Higher than the per-account limit because a
    /// hospital's people may all reach the server from one address.
    /// Loopback addresses are not counted: behind a reverse proxy every
    /// caller looks like the proxy. 0 turns the per-address limit off.
    pub ip_after_failures: u32,
    /// The wait once a limit is reached, in seconds; it doubles with each
    /// further failure.
    pub first_delay_secs: u64,
    /// The longest wait, in seconds.
    pub max_delay_secs: u64,
    /// Counts are forgotten this long after the last attempt, in seconds.
    pub forget_after_secs: u64,
}

impl Default for RateLimit {
    fn default() -> Self {
        Self {
            after_failures: 10,
            ip_after_failures: 100,
            first_delay_secs: 1,
            max_delay_secs: 15 * 60,
            forget_after_secs: 24 * 3600,
        }
    }
}

impl RateLimit {
    /// The wait after `failures` failures, against a threshold.
    fn delay(&self, failures: u32, threshold: u32) -> Duration {
        if threshold == 0 || failures < threshold {
            return Duration::ZERO;
        }
        let doublings = (failures - threshold).min(32);
        let secs = self
            .first_delay_secs
            .saturating_mul(1u64 << doublings)
            .min(self.max_delay_secs);
        Duration::from_secs(secs)
    }
}

#[derive(Clone, Copy, Serialize, Deserialize)]
struct Count {
    failures: u32,
    /// In milliseconds since 1970.
    last: i64,
}

/// What the counts are kept as.
pub(crate) const FAILURES: &str = "failed_sign_in";

/// Tracks failed password sign-ins per account and per address.
pub struct Throttle {
    cfg: RateLimit,
    counts: ShortTerm,
}

/// An attempt that may go ahead. Report how it went with
/// [`Throttle::succeeded`]; a failure needs no call, since it was counted
/// when the attempt started.
#[derive(Debug)]
pub struct Attempt {
    /// The account's count and, if it has one, the address's.
    counts: Vec<String>,
}

impl Throttle {
    pub fn new(cfg: RateLimit, counts: ShortTerm) -> Self {
        Self { cfg, counts }
    }

    fn forget(&self) -> Duration {
        Duration::from_secs(self.cfg.forget_after_secs.max(1))
    }

    /// Start a password attempt for `login` from `peer`. The inner `Err`
    /// holds how long to wait before trying again.
    pub async fn begin(
        &self,
        login: &str,
        peer: Option<IpAddr>,
    ) -> Result<std::result::Result<Attempt, Duration>> {
        self.begin_at(login, peer, now_ms()).await
    }

    async fn begin_at(
        &self,
        login: &str,
        peer: Option<IpAddr>,
        now: i64,
    ) -> Result<std::result::Result<Attempt, Duration>> {
        let mut counts = vec![format!("account {}", login.trim().to_lowercase())];
        counts.extend(peer.and_then(address_key).map(|a| format!("address {a}")));
        let limits = [self.cfg.after_failures, self.cfg.ip_after_failures];
        let forget = i64::try_from(self.forget().as_millis()).unwrap_or(i64::MAX);
        let wait = self
            .counts
            .change_all(
                FAILURES,
                &counts,
                self.forget(),
                |all: &mut [Option<Count>]| {
                    for c in all.iter_mut() {
                        // Another server's clock may be a little ahead.
                        *c = c.filter(|c| now.saturating_sub(c.last) < forget);
                    }
                    let wait = |(c, limit): (&Option<Count>, &u32)| {
                        c.map_or(Duration::ZERO, |c| {
                            let gone = u64::try_from(now.saturating_sub(c.last)).unwrap_or(0);
                            self.cfg
                                .delay(c.failures, *limit)
                                .saturating_sub(Duration::from_millis(gone))
                        })
                    };
                    let longest = all.iter().zip(&limits).map(wait).max().unwrap_or_default();
                    if longest.is_zero() {
                        for c in all.iter_mut() {
                            *c = Some(Count {
                                failures: c.map_or(0, |c| c.failures).saturating_add(1),
                                last: now,
                            });
                        }
                    }
                    longest
                },
            )
            .await?;
        Ok(if wait.is_zero() {
            Ok(Attempt { counts })
        } else {
            Err(wait)
        })
    }

    /// The password was right: clear the account's count and take this
    /// attempt off the address's.
    pub async fn succeeded(&self, a: Attempt) -> Result<()> {
        self.counts
            .change_all(
                FAILURES,
                &a.counts,
                self.forget(),
                |all: &mut [Option<Count>]| {
                    all[0] = None;
                    if let Some(Some(address)) = all.get_mut(1) {
                        address.failures = address.failures.saturating_sub(1);
                    }
                },
            )
            .await
    }
}

/// What an address counts under: itself for IPv4, its /64 for IPv6 (one
/// home or site usually has a whole /64). Loopback is not counted.
fn address_key(ip: IpAddr) -> Option<IpAddr> {
    let ip = match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(ip, IpAddr::V4),
        v4 => v4,
    };
    if ip.is_loopback() {
        return None;
    }
    Some(match ip {
        IpAddr::V6(v6) => {
            let s = v6.segments();
            IpAddr::V6(std::net::Ipv6Addr::new(s[0], s[1], s[2], s[3], 0, 0, 0, 0))
        }
        v4 => v4,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sync::wait;

    fn new(cfg: RateLimit) -> Throttle {
        Throttle::new(cfg, ShortTerm::alone())
    }

    fn begin(
        t: &Throttle,
        login: &str,
        peer: Option<IpAddr>,
        now: i64,
    ) -> std::result::Result<Attempt, Duration> {
        wait(t.begin_at(login, peer, now)).unwrap()
    }

    fn ip(s: &str) -> Option<IpAddr> {
        Some(s.parse().unwrap())
    }

    #[test]
    fn ten_free_attempts_then_a_growing_wait() {
        let t = new(RateLimit::default());
        let t0 = now_ms();
        for _ in 0..10 {
            assert!(begin(&t, "alice", ip("10.0.0.1"), t0).is_ok());
        }
        // The 11th waits 1 s after the 10th failure.
        assert_eq!(
            begin(&t, "alice", ip("10.0.0.2"), t0).err(),
            Some(Duration::from_secs(1))
        );
        let t1 = t0 + 1000;
        assert!(begin(&t, "Alice ", ip("10.0.0.2"), t1).is_ok());
        // 11 failures: 2 s.
        assert_eq!(
            begin(&t, "alice", None, t1).err(),
            Some(Duration::from_secs(2))
        );
        // Other accounts are unaffected.
        assert!(begin(&t, "bob", ip("10.0.0.3"), t1).is_ok());
    }

    #[test]
    fn the_wait_is_capped_and_forgotten() {
        let t = new(RateLimit::default());
        let mut now = now_ms();
        for _ in 0..40 {
            if let Err(w) = begin(&t, "alice", None, now) {
                assert!(w <= Duration::from_secs(900));
                now += w.as_millis() as i64;
                assert!(begin(&t, "alice", None, now).is_ok());
            }
        }
        assert_eq!(
            begin(&t, "alice", None, now).err(),
            Some(Duration::from_secs(900))
        );
        now += 24 * 3600 * 1000;
        assert!(begin(&t, "alice", None, now).is_ok());
    }

    #[test]
    fn success_clears_the_account() {
        let t = new(RateLimit::default());
        let now = now_ms();
        for _ in 0..9 {
            begin(&t, "alice", None, now).unwrap();
        }
        let ok = begin(&t, "alice", None, now).unwrap();
        wait(t.succeeded(ok)).unwrap();
        for _ in 0..10 {
            assert!(begin(&t, "alice", None, now).is_ok());
        }
    }

    #[test]
    fn one_address_guessing_many_accounts_slows_down() {
        let t = new(RateLimit::default());
        let now = now_ms();
        for i in 0..100 {
            assert!(begin(&t, &format!("user{i}"), ip("203.0.113.9"), now).is_ok());
        }
        assert!(begin(&t, "someone", ip("203.0.113.9"), now).is_err());
        // The same /64 counts as one address; loopback is never counted.
        for i in 0..100 {
            let a = format!("2001:db8:1:2::{i:x}");
            assert!(begin(&t, &format!("v6user{i}"), ip(&a), now).is_ok());
        }
        assert!(begin(&t, "x", ip("2001:db8:1:2:ffff::1"), now).is_err());
        assert!(begin(&t, "x", ip("2001:db8:1:3::1"), now).is_ok());
        for i in 0..200 {
            assert!(begin(&t, &format!("local{i}"), ip("127.0.0.1"), now).is_ok());
        }
    }

    #[test]
    fn zero_turns_a_limit_off() {
        let t = new(RateLimit {
            after_failures: 0,
            ..RateLimit::default()
        });
        let now = now_ms();
        for _ in 0..50 {
            assert!(begin(&t, "alice", None, now).is_ok());
        }
    }
}
