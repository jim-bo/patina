//! The places whose files a person reads with their own account: Hugging Face
//! ([`crate::hf`]) and Synapse ([`crate::synapse`]).
//!
//! Both work alike. An access token proves who is asking, the place answers
//! with a signed address for the file, and the bytes come from there. The
//! token goes to the place it belongs to and nowhere else.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use patina_types::{PatinaError, Result};

pub use crate::hf::{Access, Account, Place, Token};
use crate::stream::{Fetcher, HttpFetcher};
use crate::{crdc, hf, synapse};

/// A place where a person has an account of their own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Site {
    HuggingFace,
    Synapse,
}

impl Site {
    pub const ALL: [Self; 2] = [Self::HuggingFace, Self::Synapse];

    /// The place a file's address belongs to, if it needs an account.
    pub fn of(url: &str) -> Option<Self> {
        if hf::is_hf_url(url) {
            Some(Self::HuggingFace)
        } else if synapse::is_synapse_url(url) {
            Some(Self::Synapse)
        } else {
            None
        }
    }

    /// Its name, for people.
    pub fn name(self) -> &'static str {
        match self {
            Self::HuggingFace => "Hugging Face",
            Self::Synapse => "Synapse",
        }
    }

    /// Its site, which also names its token in the credential store.
    pub fn home(self) -> &'static str {
        match self {
            Self::HuggingFace => "https://huggingface.co",
            Self::Synapse => "https://www.synapse.org",
        }
    }

    /// The environment variable its own tools read a token from.
    pub fn variable(self) -> &'static str {
        match self {
            Self::HuggingFace => "HF_TOKEN",
            Self::Synapse => "SYNAPSE_AUTH_TOKEN",
        }
    }

    /// The page where a person makes a token.
    pub fn new_token_page(self) -> &'static str {
        match self {
            Self::HuggingFace => hf::NEW_TOKEN_PAGE,
            Self::Synapse => synapse::NEW_TOKEN_PAGE,
        }
    }

    /// Read its files with the token `account` gives, from now on. For
    /// programs one person runs for themselves, never for a server.
    pub fn use_account(self, account: impl Fn() -> Option<Token> + Send + Sync + 'static) {
        match self {
            Self::HuggingFace => hf::use_account(account),
            Self::Synapse => synapse::use_account(account),
        }
    }

    /// The person's token, if this program has one.
    pub fn token(self) -> Option<Token> {
        match self {
            Self::HuggingFace => hf::token(),
            Self::Synapse => synapse::token(),
        }
    }

    /// The name of the account `token` belongs to.
    pub fn who(self, token: &Token) -> std::result::Result<String, Access> {
        match self {
            Self::HuggingFace => hf::who(token),
            Self::Synapse => synapse::who(token),
        }
    }

    /// Whether `token` (none: nobody signed in) can read `what`: a dataset
    /// repository on Hugging Face, a file's address on Synapse.
    pub fn check_access(self, what: &str, token: Option<&Token>) -> Access {
        match self {
            Self::HuggingFace => hf::check_access(what, token),
            Self::Synapse => synapse::check_access(what, token),
        }
    }

    /// What `access` means here, and what the person can do about it.
    pub fn message(self, access: &Access) -> String {
        match self {
            Self::HuggingFace => access.message(),
            Self::Synapse => synapse::message(access),
        }
    }

    /// Ask for a file, as the person using this program.
    pub fn locate(self, url: &str) -> Result<Place> {
        self.locate_as(url, self.token())
    }

    fn locate_as(self, url: &str, token: Option<Token>) -> Result<Place> {
        match self {
            Self::HuggingFace => hf::locate_as(url, token),
            Self::Synapse => synapse::locate_as(url, token.as_ref()),
        }
    }

    /// When to ask for a new address: well before the last one runs out,
    /// which also notices access that was taken back.
    fn ask_again(self) -> Duration {
        match self {
            // About an hour.
            Self::HuggingFace => Duration::from_secs(20 * 60),
            // 15 minutes.
            Self::Synapse => Duration::from_secs(10 * 60),
        }
    }
}

/// Range reads of one file, asking for a new address before the last one
/// runs out.
pub(crate) struct SignedFetcher {
    url: String,
    locate: Locate,
    ask_again: Duration,
    /// Keep using an address that still works when no new one is to be had.
    /// Not for files a person needs access to: it may have been taken back.
    keep_last: bool,
    at: Mutex<Option<(Instant, Arc<HttpFetcher>)>>,
    etag: Mutex<Option<String>>,
}

type Locate = Box<dyn Fn(&str) -> Result<Place> + Send + Sync>;

impl SignedFetcher {
    /// For a file read with an account: `account`'s token, or without one
    /// that of the person using this program.
    pub(crate) fn account(site: Site, url: &str, account: Option<Account>) -> Self {
        let locate: Locate = Box::new(move |url| match &account {
            Some(account) => site.locate_as(url, account()),
            None => site.locate(url),
        });
        Self::new(url, locate, site.ask_again(), false)
    }

    /// For an open file of the Cancer Research Data Commons.
    pub(crate) fn crdc(url: &str) -> Self {
        Self::new(url, Box::new(crdc::locate), crdc::ASK_AGAIN, true)
    }

    fn new(url: &str, locate: Locate, ask_again: Duration, keep_last: bool) -> Self {
        Self {
            url: url.to_owned(),
            locate,
            ask_again,
            keep_last,
            at: Mutex::new(None),
            etag: Mutex::new(None),
        }
    }

    /// The fetcher in use, or a new one when it is `spent` or too old.
    fn fetcher(&self, spent: Option<&Arc<HttpFetcher>>) -> Result<Arc<HttpFetcher>> {
        let mut at = self
            .at
            .lock()
            .map_err(|_| PatinaError::Backend("stream lock poisoned".into()))?;
        if let Some((since, f)) = &*at
            && since.elapsed() < self.ask_again
            && spent.is_none_or(|s| !Arc::ptr_eq(s, f))
        {
            return Ok(f.clone());
        }
        let place = match ((self.locate)(&self.url), &mut *at) {
            (Ok(p), _) => p,
            (Err(_), Some((since, f)))
                if self.keep_last && spent.is_none_or(|s| !Arc::ptr_eq(s, f)) =>
            {
                *since = Instant::now();
                return Ok(f.clone());
            }
            (Err(e), _) => return Err(e),
        };
        let etag = self.etag.lock().ok().and_then(|e| e.clone());
        let f = Arc::new(
            HttpFetcher::new(&place.address)
                .named(&self.url)
                .with(place.authorization, etag),
        );
        *at = Some((Instant::now(), f.clone()));
        Ok(f)
    }
}

/// Whether a file host's refusal can mean that the signed address ran out:
/// Amazon answers 403, Google 400.
fn ran_out(e: &PatinaError) -> bool {
    let e = e.to_string();
    ["HTTP 400", "HTTP 401", "HTTP 403"]
        .iter()
        .any(|c| e.contains(c))
}

impl Fetcher for SignedFetcher {
    fn head(&self) -> Result<(u64, Option<String>)> {
        let (len, etag) = self.fetcher(None)?.head()?;
        if let Ok(mut e) = self.etag.lock() {
            // A date standing in for a missing ETag is not one to send.
            *e = etag.clone().filter(|e| !e.starts_with("modified "));
        }
        Ok((len, etag))
    }

    fn range(&self, start: u64, end: u64) -> Result<Vec<u8>> {
        let f = self.fetcher(None)?;
        match f.range(start, end) {
            // The address ran out early: once more with a new one.
            Err(e) if ran_out(&e) => self.fetcher(Some(&f))?.range(start, end),
            r => r,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_that_still_works_outlives_a_service_that_is_down() {
        use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
        let up = Arc::new(AtomicBool::new(true));
        let fetcher = |keep_last| {
            let up = up.clone();
            let locate: Locate = Box::new(move |_| {
                up.load(Relaxed)
                    .then(|| Place {
                        address: "https://example.org/a".into(),
                        authorization: None,
                    })
                    .ok_or_else(|| PatinaError::Backend("down".into()))
            });
            // Every read is time for a new address.
            SignedFetcher::new("a", locate, Duration::ZERO, keep_last)
        };
        let (open, gated) = (fetcher(true), fetcher(false));
        let first = open.fetcher(None).unwrap();
        gated.fetcher(None).unwrap();
        up.store(false, Relaxed);
        assert!(Arc::ptr_eq(&open.fetcher(None).unwrap(), &first));
        assert!(open.fetcher(Some(&first)).is_err(), "it was refused");
        assert!(gated.fetcher(None).is_err(), "access may be gone");
    }
}
