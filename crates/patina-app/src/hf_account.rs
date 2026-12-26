//! The person's own Hugging Face account, for datasets whose publisher asks
//! each reader to accept terms first.
//!
//! Patina keeps an access token, never a password. It lives in the operating
//! system's credential store (the Mac's keychain); where there is none, it is
//! held until Patina closes and is written nowhere. `HF_TOKEN` is read when
//! no token was connected here, as Hugging Face's own tools do.
//!
//! Only programs one person runs for themselves call [`start`]: the desktop
//! app and `patina catalog`. A server never does.

use std::sync::{Mutex, MutexGuard, PoisonError};

use patina_slide::hf::{self, Token};

/// The credential store's name for the token.
const PLACE: (&str, &str) = ("https://huggingface.co", "access token");

/// Where the token in use came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum From {
    /// The credential store.
    Keychain,
    /// Connected now, with nowhere to keep it.
    Session,
    /// `HF_TOKEN`.
    Environment,
}

struct State {
    /// Whether to use the credential store: only with the person's own
    /// settings folder, so that tests leave it alone.
    keychain: bool,
    /// The store has been asked.
    asked: bool,
    token: Option<(Token, From)>,
}

static STATE: Mutex<State> = Mutex::new(State {
    keychain: false,
    asked: false,
    token: None,
});

fn state() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Read gated datasets with this person's token from now on.
pub fn start(keychain: bool) {
    {
        let mut s = state();
        s.keychain |= keychain;
    }
    hf::use_account(|| current().map(|(t, _)| t));
}

/// The token in use and where it came from. The first call may wait for the
/// credential store, so not from the window's own thread.
pub fn current() -> Option<(Token, From)> {
    let mut s = state();
    if !s.asked {
        s.asked = true;
        if s.keychain
            && let Some(t) = crate::keychain::load(PLACE.0, PLACE.1).and_then(|t| Token::new(&t))
        {
            s.token = Some((t, From::Keychain));
        }
    }
    s.token.clone().or_else(|| {
        let t = Token::new(&std::env::var("HF_TOKEN").ok()?)?;
        Some((t, From::Environment))
    })
}

/// Use `token` from now on, and keep it if there is somewhere safe to.
pub fn connect(token: Token) -> From {
    let mut s = state();
    let from = if s.keychain && crate::keychain::save(PLACE.0, PLACE.1, token.secret()) {
        From::Keychain
    } else {
        From::Session
    };
    s.asked = true;
    s.token = Some((token, from));
    from
}

/// Forget the token, here and in the credential store.
pub fn disconnect() {
    let mut s = state();
    if s.keychain {
        crate::keychain::delete(PLACE.0, PLACE.1);
    }
    s.asked = true;
    s.token = None;
}
