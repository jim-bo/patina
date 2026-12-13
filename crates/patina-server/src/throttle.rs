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
//! Single sign-on, device codes approved through single sign-on and
//! one-time sign-in links do not pass through here.

use std::net::IpAddr;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::Deserialize;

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

#[derive(Clone, Copy)]
struct Count {
    failures: u32,
    last: Instant,
}

/// Tracks failed password sign-ins per account and per address.
pub struct Throttle {
    cfg: RateLimit,
    /// One lock for both maps, so a check and its count are one step.
    /// Password sign-in is rare enough that this never contends.
    lock: Mutex<()>,
    accounts: moka::sync::Cache<String, Count>,
    addresses: moka::sync::Cache<IpAddr, Count>,
}

/// Entries kept per map; the least used go first when full.
const MAX_ENTRIES: u64 = 100_000;

/// An attempt that may go ahead. Report how it went with
/// [`Throttle::succeeded`]; a failure needs no call, since it was counted
/// when the attempt started.
pub struct Attempt {
    account: String,
    address: Option<IpAddr>,
}

impl Throttle {
    pub fn new(cfg: RateLimit) -> Self {
        let forget = Duration::from_secs(cfg.forget_after_secs.max(1));
        Self {
            accounts: cache(forget),
            addresses: cache(forget),
            lock: Mutex::new(()),
            cfg,
        }
    }

    /// Start a password attempt for `login` from `peer`. `Err` holds how
    /// long to wait before trying again.
    pub fn begin(&self, login: &str, peer: Option<IpAddr>) -> Result<Attempt, Duration> {
        self.begin_at(login, peer, Instant::now())
    }

    fn begin_at(
        &self,
        login: &str,
        peer: Option<IpAddr>,
        now: Instant,
    ) -> Result<Attempt, Duration> {
        let account = login.trim().to_lowercase();
        let address = peer.and_then(address_key);
        let _g = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let forget = Duration::from_secs(self.cfg.forget_after_secs);
        let current = |c: Option<Count>| c.filter(|c| now.duration_since(c.last) < forget);
        let acc = current(self.accounts.get(&account));
        let addr = address.and_then(|a| current(self.addresses.get(&a)));
        let wait = |c: Option<Count>, threshold| {
            c.map_or(Duration::ZERO, |c| {
                let until = c.last + self.cfg.delay(c.failures, threshold);
                until.saturating_duration_since(now)
            })
        };
        let longest =
            wait(acc, self.cfg.after_failures).max(wait(addr, self.cfg.ip_after_failures));
        if !longest.is_zero() {
            return Err(longest);
        }
        let bump = |c: Option<Count>| Count {
            failures: c.map_or(0, |c| c.failures).saturating_add(1),
            last: now,
        };
        self.accounts.insert(account.clone(), bump(acc));
        if let Some(a) = address {
            self.addresses.insert(a, bump(addr));
        }
        Ok(Attempt { account, address })
    }

    /// The password was right: clear the account's count and take this
    /// attempt off the address's.
    pub fn succeeded(&self, a: Attempt) {
        let _g = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        self.accounts.invalidate(&a.account);
        if let Some(addr) = a.address
            && let Some(mut c) = self.addresses.get(&addr)
        {
            c.failures = c.failures.saturating_sub(1);
            self.addresses.insert(addr, c);
        }
    }
}

fn cache<K>(forget: Duration) -> moka::sync::Cache<K, Count>
where
    K: std::hash::Hash + Eq + Send + Sync + 'static,
{
    moka::sync::Cache::builder()
        .max_capacity(MAX_ENTRIES)
        .time_to_idle(forget)
        .build()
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

    fn ip(s: &str) -> Option<IpAddr> {
        Some(s.parse().unwrap())
    }

    #[test]
    fn ten_free_attempts_then_a_growing_wait() {
        let t = Throttle::new(RateLimit::default());
        let t0 = Instant::now();
        for _ in 0..10 {
            assert!(t.begin_at("alice", ip("10.0.0.1"), t0).is_ok());
        }
        // The 11th waits 1 s after the 10th failure.
        assert_eq!(
            t.begin_at("alice", ip("10.0.0.2"), t0).err(),
            Some(Duration::from_secs(1))
        );
        let t1 = t0 + Duration::from_secs(1);
        assert!(t.begin_at("Alice ", ip("10.0.0.2"), t1).is_ok());
        // 11 failures: 2 s.
        assert_eq!(
            t.begin_at("alice", None, t1).err(),
            Some(Duration::from_secs(2))
        );
        // Other accounts are unaffected.
        assert!(t.begin_at("bob", ip("10.0.0.3"), t1).is_ok());
    }

    #[test]
    fn the_wait_is_capped_and_forgotten() {
        let t = Throttle::new(RateLimit::default());
        let mut now = Instant::now();
        for _ in 0..40 {
            if let Err(w) = t.begin_at("alice", None, now) {
                assert!(w <= Duration::from_secs(900));
                now += w;
                assert!(t.begin_at("alice", None, now).is_ok());
            }
        }
        assert_eq!(
            t.begin_at("alice", None, now).err(),
            Some(Duration::from_secs(900))
        );
        now += Duration::from_secs(24 * 3600);
        assert!(t.begin_at("alice", None, now).is_ok());
    }

    #[test]
    fn success_clears_the_account() {
        let t = Throttle::new(RateLimit::default());
        let now = Instant::now();
        for _ in 0..9 {
            t.begin_at("alice", None, now).unwrap();
        }
        let ok = t.begin_at("alice", None, now).unwrap();
        t.succeeded(ok);
        for _ in 0..10 {
            assert!(t.begin_at("alice", None, now).is_ok());
        }
    }

    #[test]
    fn one_address_guessing_many_accounts_slows_down() {
        let t = Throttle::new(RateLimit::default());
        let now = Instant::now();
        for i in 0..100 {
            assert!(
                t.begin_at(&format!("user{i}"), ip("203.0.113.9"), now)
                    .is_ok()
            );
        }
        assert!(t.begin_at("someone", ip("203.0.113.9"), now).is_err());
        // The same /64 counts as one address; loopback is never counted.
        for i in 0..100 {
            let a = format!("2001:db8:1:2::{i:x}");
            assert!(t.begin_at(&format!("v6user{i}"), ip(&a), now).is_ok());
        }
        assert!(t.begin_at("x", ip("2001:db8:1:2:ffff::1"), now).is_err());
        assert!(t.begin_at("x", ip("2001:db8:1:3::1"), now).is_ok());
        for i in 0..200 {
            assert!(
                t.begin_at(&format!("local{i}"), ip("127.0.0.1"), now)
                    .is_ok()
            );
        }
    }

    #[test]
    fn zero_turns_a_limit_off() {
        let t = Throttle::new(RateLimit {
            after_failures: 0,
            ..RateLimit::default()
        });
        let now = Instant::now();
        for _ in 0..50 {
            assert!(t.begin_at("alice", None, now).is_ok());
        }
    }
}
