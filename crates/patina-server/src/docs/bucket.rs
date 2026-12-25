//! Files in a Google Cloud Storage bucket.
//!
//! Through the service's plain HTTP interface: `PUT`, `GET` and `DELETE` of
//! `https://storage.googleapis.com/BUCKET/NAME`. On Google Cloud the server
//! asks the machine it runs on for a token of its own service account, so
//! there is no key to keep.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use patina_core::{PatinaError, Result};
use serde::Deserialize;

use super::Files;
use crate::sync::Locked;

const STORAGE: &str = "https://storage.googleapis.com";
pub(crate) const TOKEN: &str =
    "http://metadata.google.internal/computeMetadata/v1/instance/service-accounts/default/token";

/// How often a request is sent before it counts as failed.
const TRIES: u32 = 5;

/// What Google Cloud Storage says may be tried again: 408, 429 and 5xx.
/// Sending one of ours again is safe, because a name is only ever written
/// with the same bytes.
fn passing(status: u16) -> bool {
    matches!(status, 408 | 429 | 500..=599)
}

fn failed(what: impl std::fmt::Display) -> PatinaError {
    PatinaError::Backend(format!("file storage: {what}"))
}

#[derive(Clone)]
struct Token {
    value: String,
    until: Instant,
}

/// A bucket, or a folder in one.
#[derive(Clone)]
pub struct Bucket(Arc<Inner>);

struct Inner {
    agent: ureq::Agent,
    /// Up to and with the `/` before a file's name.
    base: String,
    token_url: String,
    token: Mutex<Option<Token>>,
}

impl Bucket {
    /// The bucket and folder at `gs://BUCKET/FOLDER`.
    pub fn open(uri: &str) -> Result<Self> {
        Self::at(uri, STORAGE, TOKEN)
    }

    /// [`Self::open`] with the storage and the tokens somewhere else, for
    /// tests.
    pub fn at(uri: &str, storage: &str, token_url: &str) -> Result<Self> {
        let path = uri.strip_prefix("gs://").map(|p| p.trim_end_matches('/'));
        let plain = |c: char| c.is_ascii_alphanumeric() || "-_./".contains(c);
        let path = path
            .filter(|p| {
                p.chars().all(plain) && p.split('/').all(|s| !matches!(s, "" | "." | ".."))
            })
            .ok_or_else(|| {
                failed(format!(
                    "{uri:?} is not gs://BUCKET or gs://BUCKET/FOLDER with letters, digits, - _ and ."
                ))
            })?;
        #[allow(deprecated)] // the one that builds without cmake
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let tls = ureq::tls::TlsConfig::builder()
            .unversioned_rustls_crypto_provider(provider)
            .root_certs(ureq::tls::RootCerts::PlatformVerifier)
            .build();
        let agent = ureq::Agent::config_builder()
            .tls_config(tls)
            .user_agent(concat!("patina-server/", env!("CARGO_PKG_VERSION")))
            .http_status_as_error(false)
            .timeout_connect(Some(Duration::from_secs(10)))
            .timeout_global(Some(Duration::from_secs(300)))
            .build()
            .new_agent();
        Ok(Self(Arc::new(Inner {
            agent,
            base: format!("{storage}/{path}/"),
            token_url: token_url.to_owned(),
            token: Mutex::default(),
        })))
    }

    async fn run<T: Send + 'static>(
        &self,
        f: impl FnOnce(&Inner) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let inner = self.0.clone();
        // The HTTP client waits on its thread.
        crate::sync::runtime()
            .spawn_blocking(move || f(&inner))
            .await
            .map_err(failed)?
    }
}

type Answer = ureq::http::Response<ureq::Body>;

impl Inner {
    fn token(&self) -> Result<String, String> {
        #[derive(Deserialize)]
        struct Said {
            access_token: String,
            expires_in: u64,
        }
        let mut token = self.token.locked();
        if let Some(t) = &*token
            && t.until > Instant::now()
        {
            return Ok(t.value.clone());
        }
        let r = self.agent.get(&self.token_url);
        let mut r = r
            .header("Metadata-Flavor", "Google")
            .call()
            .map_err(|e| format!("no sign-in from Google Cloud: {e}"))?;
        if r.status() != 200 {
            return Err(format!("no sign-in from Google Cloud: {}", r.status()));
        }
        let text = r.body_mut().read_to_string().map_err(|e| e.to_string())?;
        // Without the text, which may hold the token.
        let said: Said = serde_json::from_str(&text)
            .map_err(|_| "no sign-in from Google Cloud: not a token".to_owned())?;
        // A little early, so that it lasts for the request.
        let lasts = Duration::from_secs(said.expires_in.saturating_sub(120));
        *token = Some(Token {
            value: said.access_token.clone(),
            until: Instant::now() + lasts,
        });
        Ok(said.access_token)
    }

    /// Send a request, again if what went wrong may pass, and read the
    /// answer with `read`. A 404 is `None`.
    fn ask<T>(
        &self,
        what: &str,
        send: impl Fn(&ureq::Agent, &str) -> Result<Answer, ureq::Error>,
        read: impl Fn(Answer) -> Result<T, String>,
    ) -> Result<Option<T>> {
        let mut tried = 0;
        loop {
            tried += 1;
            let (why, may_pass) = match self.token() {
                Err(e) => (e, true),
                Ok(token) => match send(&self.agent, &format!("Bearer {token}")) {
                    Err(e) => (e.to_string(), true),
                    Ok(r) => match r.status().as_u16() {
                        404 => return Ok(None),
                        200..=299 => match read(r) {
                            Ok(out) => return Ok(Some(out)),
                            Err(e) => (e, true),
                        },
                        // A token can end early; the next one is asked for.
                        401 => {
                            *self.token.locked() = None;
                            ("not signed in (401)".to_owned(), true)
                        }
                        s => (r.status().to_string(), passing(s)),
                    },
                },
            };
            if !may_pass || tried == TRIES {
                return Err(failed(format!("{what}: {why}")));
            }
            log::warn!("file storage: {what}: {why}; trying again");
            std::thread::sleep(Duration::from_millis(100 << (2 * tried)));
        }
    }
}

#[async_trait]
impl Files for Bucket {
    async fn put(&self, name: &str, bytes: Vec<u8>) -> Result<()> {
        let name = name.to_owned();
        self.run(move |b| {
            let url = format!("{}{name}", b.base);
            let what = format!("writing {name}");
            let send = |a: &ureq::Agent, token: &str| {
                a.put(&url)
                    .header("Authorization", token)
                    .header("Content-Type", "application/octet-stream")
                    .send(&bytes[..])
            };
            let done = b.ask(&what, send, |_| Ok(()))?;
            done.ok_or_else(|| failed(format!("{what}: there is no such bucket")))
        })
        .await
    }

    async fn get(&self, name: &str) -> Result<Option<Vec<u8>>> {
        let name = name.to_owned();
        self.run(move |b| {
            let url = format!("{}{name}", b.base);
            b.ask(
                &format!("reading {name}"),
                |a, token| a.get(&url).header("Authorization", token).call(),
                |mut r| {
                    let body = r.body_mut().with_config().limit(u64::MAX);
                    body.read_to_vec().map_err(|e| e.to_string())
                },
            )
        })
        .await
    }

    async fn delete(&self, name: &str) -> Result<()> {
        let name = name.to_owned();
        self.run(move |b| {
            let url = format!("{}{name}", b.base);
            b.ask(
                &format!("deleting {name}"),
                |a, token| a.delete(&url).header("Authorization", token).call(),
                |_| Ok(()),
            )
            .map(|_| ())
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicU32, Ordering};

    use axum::body::Bytes;
    use axum::extract::State;
    use axum::http::{HeaderMap, Method, StatusCode, Uri};
    use axum::response::{IntoResponse, Response};

    use super::*;

    /// A stand-in for Cloud Storage and for the machine's tokens.
    #[derive(Default)]
    struct Google {
        files: Mutex<HashMap<String, Vec<u8>>>,
        requests: AtomicU32,
        tokens: AtomicU32,
        /// Requests to answer with an error first, and with which.
        failing: Mutex<Vec<StatusCode>>,
    }

    async fn answer(
        State(g): State<Arc<Google>>,
        method: Method,
        uri: Uri,
        headers: HeaderMap,
        body: Bytes,
    ) -> Response {
        if uri.path() == "/token" {
            assert_eq!(headers["metadata-flavor"], "Google");
            let n = g.tokens.fetch_add(1, Ordering::SeqCst) + 1;
            return format!(r#"{{"access_token":"t{n}","expires_in":3599}}"#).into_response();
        }
        g.requests.fetch_add(1, Ordering::SeqCst);
        if let Some(s) = g.failing.locked().pop() {
            return s.into_response();
        }
        let now = format!("Bearer t{}", g.tokens.load(Ordering::SeqCst));
        assert_eq!(headers["authorization"], now);
        let mut files = g.files.locked();
        let missing = StatusCode::NOT_FOUND;
        match method {
            Method::PUT => {
                files.insert(uri.path().to_owned(), body.to_vec());
                StatusCode::OK.into_response()
            }
            Method::DELETE => files
                .remove(uri.path())
                .map_or(missing, |_| StatusCode::NO_CONTENT)
                .into_response(),
            _ => match files.get(uri.path()) {
                Some(b) => b.clone().into_response(),
                None => missing.into_response(),
            },
        }
    }

    async fn google() -> (Arc<Google>, Bucket) {
        let g = Arc::new(Google::default());
        let app = axum::Router::new()
            .fallback(answer)
            .layer(axum::extract::DefaultBodyLimit::disable())
            .with_state(g.clone());
        let to = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let at = format!("http://{}", to.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(to, app).await });
        let b = Bucket::at("gs://lab/patina/", &at, &format!("{at}/token")).unwrap();
        (g, b)
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_file_is_written_read_and_deleted() {
        let (g, b) = google().await;
        assert_eq!(b.get("notes/1").await.unwrap(), None);
        // More than the HTTP client reads without being told.
        let big = vec![7; 12 << 20];
        b.put("notes/1", big.clone()).await.unwrap();
        assert!(g.files.locked().contains_key("/lab/patina/notes/1"));
        assert!(b.get("notes/1").await.unwrap() == Some(big));
        b.delete("notes/1").await.unwrap();
        b.delete("notes/1").await.unwrap();
        assert_eq!(b.get("notes/1").await.unwrap(), None);
        assert_eq!(g.tokens.load(Ordering::SeqCst), 1);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn what_may_pass_is_tried_again() {
        let (g, b) = google().await;
        *g.failing.locked() = vec![StatusCode::UNAUTHORIZED, StatusCode::SERVICE_UNAVAILABLE];
        b.put("a", vec![1]).await.unwrap();
        assert_eq!(b.get("a").await.unwrap(), Some(vec![1]));
        assert_eq!(g.tokens.load(Ordering::SeqCst), 2, "a new token after 401");

        let before = g.requests.load(Ordering::SeqCst);
        *g.failing.locked() = vec![StatusCode::FORBIDDEN];
        let e = b.get("a").await.unwrap_err().to_string();
        assert!(e.contains("reading a: 403"), "{e}");
        assert_eq!(g.requests.load(Ordering::SeqCst), before + 1);
    }

    #[test]
    fn an_address_has_to_be_plain() {
        for bad in [
            "",
            "gs://",
            "s3://b",
            "gs://b//c",
            "gs://b/../c",
            "gs://b/c d",
            "gs://b?x",
        ] {
            assert!(Bucket::open(bad).is_err(), "{bad}");
        }
        for good in ["gs://b", "gs://my-bucket/patina/files/"] {
            assert!(Bucket::open(good).is_ok(), "{good}");
        }
    }
}
