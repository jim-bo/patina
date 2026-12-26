//! Files in Hugging Face dataset repositories, read with the person's own
//! account.
//!
//! A file is named `hf://datasets/<owner>/<name>@<commit>/<path>`, the form
//! Hugging Face's own tools use. Many slide datasets there are *gated*: the
//! files are given only to people who agreed to the dataset's terms on its
//! page, and a request proves who is asking with an access token.
//!
//! The token is the person's own. The desktop app and `patina catalog` say
//! where theirs is kept with [`use_account`]. A Patina server never does: it
//! reads a gated file only for a person it names ([`crate::open_as`]), so
//! nobody's access opens a gated slide to other people
//! ([`crate::is_account_url`]). It is sent to Hugging Face alone: the file's
//! bytes come from a download host, at a signed address that Hugging Face
//! answers with, and that host never sees the token. Signed addresses work
//! for anyone who has them, so they stay out of messages and logs.

use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use patina_core::{PatinaError, Result};

use crate::stream::{Fetcher, HttpFetcher, encode_key};

const SCHEME: &str = "hf://datasets/";
const HOST: &str = "https://huggingface.co";

/// A signed address works for about an hour. Asking again well before that
/// also notices access that was taken back.
const ASK_AGAIN: Duration = Duration::from_secs(20 * 60);

/// An access token. It never shows in debug output.
#[derive(Clone, PartialEq, Eq)]
pub struct Token(String);

impl Token {
    /// `None` for text that cannot be a token.
    pub fn new(text: &str) -> Option<Self> {
        let t = text.trim();
        (!t.is_empty() && t.bytes().all(|b| b.is_ascii_graphic())).then(|| Self(t.to_owned()))
    }

    /// The token itself, to keep it somewhere safe.
    pub fn secret(&self) -> &str {
        &self.0
    }

    fn header(&self) -> String {
        format!("Bearer {}", self.0)
    }
}

impl std::fmt::Debug for Token {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Token(…)")
    }
}

/// Gives one person's token whenever it is needed, or `None` once they have
/// disconnected.
pub type Account = Arc<dyn Fn() -> Option<Token> + Send + Sync>;

static ACCOUNT: RwLock<Option<Account>> = RwLock::new(None);
static ENDPOINT: RwLock<Option<String>> = RwLock::new(None);

/// Read gated files with the token `account` gives, from now on. For
/// programs one person runs for themselves, never for a server.
pub fn use_account(account: impl Fn() -> Option<Token> + Send + Sync + 'static) {
    if let Ok(mut a) = ACCOUNT.write() {
        *a = Some(Arc::new(account));
    }
}

/// The person's token, if this program has one.
pub fn token() -> Option<Token> {
    let account = ACCOUNT.read().ok()?.clone()?;
    account()
}

/// Talk to a stand-in for Hugging Face, for tests.
#[doc(hidden)]
pub fn use_endpoint(url: &str) {
    if let Ok(mut e) = ENDPOINT.write() {
        *e = Some(url.trim_end_matches('/').to_owned());
    }
}

/// Where Hugging Face is.
pub fn endpoint() -> String {
    ENDPOINT
        .read()
        .ok()
        .and_then(|e| e.clone())
        .unwrap_or_else(|| HOST.to_owned())
}

/// True for an `hf://` address.
pub fn is_hf_url(url: &str) -> bool {
    url.starts_with("hf://")
}

fn err(m: impl Into<String>) -> PatinaError {
    PatinaError::Backend(m.into())
}

/// One file of a dataset repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HfFile {
    /// `owner/name`.
    pub repo: String,
    /// The commit it is read at.
    pub revision: String,
    pub path: String,
}

/// Whether `repo` is `owner/name` in letters Hugging Face allows.
pub fn is_repo(repo: &str) -> bool {
    let part = |p: &str| {
        !p.is_empty()
            && !p.starts_with('.')
            && p.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
    };
    repo.split_once('/')
        .is_some_and(|(owner, name)| part(owner) && part(name))
}

/// Whether `rev` is a full commit id.
pub fn is_commit(rev: &str) -> bool {
    rev.len() == 40 && rev.bytes().all(|b| b.is_ascii_hexdigit())
}

impl HfFile {
    pub fn parse(url: &str) -> Result<Self> {
        let bad = || {
            err(format!(
                "{url}: not hf://datasets/<owner>/<name>@<commit>/<path>"
            ))
        };
        let rest = url.strip_prefix(SCHEME).ok_or_else(bad)?;
        let (repo, rest) = rest.split_once('@').ok_or_else(bad)?;
        let (revision, path) = rest.split_once('/').ok_or_else(bad)?;
        let climbs = path
            .split('/')
            .any(|p| p.is_empty() || p == "." || p == "..");
        if !is_repo(repo) || !is_commit(revision) || climbs {
            return Err(bad());
        }
        Ok(Self {
            repo: repo.to_owned(),
            revision: revision.to_owned(),
            path: path.to_owned(),
        })
    }

    /// Its `hf://` name.
    pub fn url(&self) -> String {
        format!("{SCHEME}{}@{}/{}", self.repo, self.revision, self.path)
    }

    /// Where a browser gets it.
    pub fn web_url(&self) -> String {
        format!(
            "{}/datasets/{}/resolve/{}/{}",
            endpoint(),
            self.repo,
            self.revision,
            encode_key(&self.path)
        )
    }
}

/// The dataset's page, where a person reads and accepts its terms.
pub fn dataset_page(repo: &str) -> String {
    format!("{HOST}/datasets/{repo}")
}

/// Hugging Face's form for a new token, filled in to allow only what Patina
/// needs: reading gated repositories the person has access to.
pub const NEW_TOKEN_PAGE: &str = "https://huggingface.co/settings/tokens/new?tokenType=fineGrained&displayName=Patina&canReadGatedRepos=true";

/// Whether the person can read a dataset's files, and if not what is missing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Access {
    Granted,
    /// Patina has no token.
    NoToken,
    /// Hugging Face does not know the token (mistyped, deleted, expired).
    BadToken,
    /// The token works, but may not read gated repositories.
    TokenTooNarrow,
    /// The terms are not accepted yet.
    NeedsTerms,
    /// Asked for; the dataset's owners have not answered.
    Waiting,
    /// The owners said no.
    Refused,
    /// No such dataset, or one this account cannot see.
    NotFound,
    /// Hugging Face could not be asked.
    Unknown(String),
}

impl Access {
    /// A word for scripts and agents.
    pub fn key(&self) -> &'static str {
        match self {
            Self::Granted => "granted",
            Self::NoToken => "no-token",
            Self::BadToken => "bad-token",
            Self::TokenTooNarrow => "token-too-narrow",
            Self::NeedsTerms => "needs-terms",
            Self::Waiting => "waiting",
            Self::Refused => "refused",
            Self::NotFound => "not-found",
            Self::Unknown(_) => "unknown",
        }
    }

    /// What it means, and what the person can do about it.
    pub fn message(&self) -> String {
        match self {
            Self::Granted => "You have access to this dataset.".into(),
            Self::NoToken => "This dataset needs your own Hugging Face account. Accept its terms on its page, then connect your account in the Data catalog.".into(),
            Self::BadToken => "Hugging Face does not accept the token Patina has. It may be mistyped, deleted or expired: connect again with a new one.".into(),
            Self::TokenTooNarrow => "Your token may not read gated datasets. Create one that allows \"read access to public gated repositories\", and connect again.".into(),
            Self::NeedsTerms => "Your account is connected, but has no access to this dataset yet. Accept its terms on its page, then check again.".into(),
            Self::Waiting => "Your request is with the dataset's owners. Check again once they have approved it.".into(),
            Self::Refused => "The dataset's owners turned down your request.".into(),
            Self::NotFound => "Hugging Face has no such dataset, or your account cannot see it.".into(),
            Self::Unknown(e) => format!("Could not ask Hugging Face: {e}"),
        }
    }

    /// Read a refusal. Hugging Face says why in two headers.
    fn refused(status: u16, code: &str, says: &str, sent_token: bool) -> Self {
        let says = says.to_ascii_lowercase();
        if says.contains("fine-grained") {
            Self::TokenTooNarrow
        } else if says.contains("awaiting") {
            Self::Waiting
        } else if says.contains("rejected") {
            Self::Refused
        } else if code == "GatedRepo" && status == 403 {
            Self::NeedsTerms
        } else if matches!(status, 401 | 403) {
            if sent_token {
                Self::BadToken
            } else {
                Self::NoToken
            }
        } else if status == 404 {
            Self::NotFound
        } else {
            Self::Unknown(format!("HTTP {status}"))
        }
    }
}

/// Never follows a redirect: where one leads decides whether the token goes
/// along.
fn agent() -> ureq::Agent {
    static AGENT: std::sync::OnceLock<ureq::Agent> = std::sync::OnceLock::new();
    AGENT
        .get_or_init(|| {
            let tls = ureq::tls::TlsConfig::builder()
                .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                .build();
            ureq::Agent::config_builder()
                .tls_config(tls)
                .user_agent(concat!("patina/", env!("CARGO_PKG_VERSION")))
                .timeout_connect(Some(Duration::from_secs(15)))
                .timeout_global(Some(Duration::from_secs(60)))
                .max_redirects(0)
                .http_status_as_error(false)
                .build()
                .new_agent()
        })
        .clone()
}

type Response = ureq::http::Response<ureq::Body>;

fn header(r: &Response, name: &str) -> String {
    r.headers()
        .get(name)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_owned()
}

/// GET an address on Hugging Face's own host, trying again when it is busy
/// or the connection breaks.
fn ask(
    url: &str,
    token: Option<&Token>,
    range: Option<&str>,
) -> std::result::Result<Response, String> {
    let mut last = String::new();
    for attempt in 0..3 {
        if attempt > 0 {
            std::thread::sleep(Duration::from_millis(400 << attempt));
        }
        let mut req = agent().get(url);
        if let Some(t) = token {
            req = req.header("authorization", t.header());
        }
        if let Some(r) = range {
            req = req.header("range", r);
        }
        match req.call() {
            Ok(r) if r.status().as_u16() == 429 || r.status().is_server_error() => {
                last = format!("HTTP {}", r.status().as_u16());
            }
            Ok(r) => return Ok(r),
            Err(e) => last = e.to_string(),
        }
    }
    Err(last)
}

fn refusal(r: &Response, sent_token: bool) -> Access {
    Access::refused(
        r.status().as_u16(),
        &header(r, "x-error-code"),
        &header(r, "x-error-message"),
        sent_token,
    )
}

/// Whether `token` (none: anybody) can read the files of dataset `repo`.
pub fn check_access(repo: &str, token: Option<&Token>) -> Access {
    if !is_repo(repo) {
        return Access::NotFound;
    }
    let url = format!("{}/api/datasets/{repo}/auth-check", endpoint());
    match ask(&url, token, None) {
        Err(e) => Access::Unknown(e),
        Ok(r) if r.status().is_success() => Access::Granted,
        Ok(r) => match refusal(&r, token.is_some()) {
            // It may not say that the token itself is the trouble.
            Access::NeedsTerms | Access::NotFound
                if token.is_some_and(|t| who(t) == Err(Access::BadToken)) =>
            {
                Access::BadToken
            }
            a => a,
        },
    }
}

/// The name of the account `token` belongs to.
pub fn who(token: &Token) -> std::result::Result<String, Access> {
    let url = format!("{}/api/whoami-v2", endpoint());
    let r = ask(&url, Some(token), None).map_err(Access::Unknown)?;
    match r.status().as_u16() {
        200 => {}
        401 | 403 => return Err(Access::BadToken),
        s => return Err(Access::Unknown(format!("HTTP {s}"))),
    }
    let text = r
        .into_body()
        .into_with_config()
        .limit(1 << 20)
        .read_to_string()
        .map_err(|e| Access::Unknown(e.to_string()))?;
    serde_json::from_str::<serde_json::Value>(&text)
        .ok()
        .and_then(|v| Some(v["name"].as_str()?.to_owned()))
        .ok_or_else(|| Access::Unknown("it did not say whose token this is".into()))
}

/// A file in a dataset's listing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed {
    pub path: String,
    pub size: u64,
    /// Lower-case hex, for files kept in large file storage.
    pub sha256: Option<String>,
}

/// Every file under `folder` (empty for all) of a dataset at a commit. The
/// names and sizes of a gated dataset's files are public.
pub fn list(repo: &str, commit: &str, folder: &str) -> Result<Vec<Listed>> {
    let token = token();
    let base = endpoint();
    let folder = folder.trim_matches('/');
    let folder = if folder.is_empty() {
        String::new()
    } else {
        format!("/{}", encode_key(folder))
    };
    let mut url =
        format!("{base}/api/datasets/{repo}/tree/{commit}{folder}?recursive=true&limit=1000");
    let mut out = Vec::new();
    for _page in 0..10_000 {
        let r = ask(&url, token.as_ref(), None).map_err(|e| err(format!("{repo}: {e}")))?;
        if !r.status().is_success() {
            let why = refusal(&r, token.is_some());
            return Err(err(format!("{repo}: {}", why.message())));
        }
        let next = next_page(&header(&r, "link"));
        let text = r
            .into_body()
            .into_with_config()
            .limit(64 << 20)
            .read_to_string()
            .map_err(|e| err(format!("{repo}: listing: {e}")))?;
        out.extend(parse_tree(&text)?);
        match next {
            // The token goes along, so only to the same place.
            Some(n) if n.starts_with(&format!("{base}/")) => url = n,
            Some(_) => return Err(err(format!("{repo}: the listing leads to another site"))),
            None => return Ok(out),
        }
    }
    Err(err(format!("{repo}: the listing did not end")))
}

/// The address marked `rel="next"` in a `Link` header.
fn next_page(link: &str) -> Option<String> {
    link.split(',').find_map(|l| {
        let (url, rel) = l.split_once('>')?;
        rel.contains("rel=\"next\"")
            .then(|| url.trim().trim_start_matches('<').to_owned())
    })
}

fn parse_tree(json: &str) -> Result<Vec<Listed>> {
    let v: Vec<serde_json::Value> =
        serde_json::from_str(json).map_err(|e| err(format!("Hugging Face listing: {e}")))?;
    v.iter()
        .filter(|f| f["type"] == "file")
        .map(|f| {
            Some(Listed {
                path: f["path"].as_str()?.to_owned(),
                size: f["size"].as_u64()?,
                sha256: f["lfs"]["oid"].as_str().map(str::to_ascii_lowercase),
            })
        })
        .collect::<Option<_>>()
        .ok_or_else(|| err("Hugging Face listing: a file has no name or size"))
}

/// Where a file's bytes are for the next while. Not for showing: a signed
/// address works for anyone.
pub struct Place {
    pub address: String,
    /// The `authorization` header to send with it, for the small files that
    /// Hugging Face hands out itself.
    pub authorization: Option<String>,
}

/// Ask Hugging Face for a file, as the person using this program.
pub fn locate(url: &str) -> Result<Place> {
    locate_as(url, token())
}

fn locate_as(url: &str, token: Option<Token>) -> Result<Place> {
    let file = HfFile::parse(url)?;
    let base = endpoint();
    let mut at = file.web_url();
    // A file may first be sent to another address on the same host.
    for _ in 0..4 {
        let r = ask(&at, token.as_ref(), Some("bytes=0-0"))
            .map_err(|e| err(format!("{url}: could not ask Hugging Face: {e}")))?;
        let status = r.status();
        if status.is_success() {
            return Ok(Place {
                address: at,
                authorization: token.map(|t| t.header()),
            });
        }
        if !status.is_redirection() {
            return Err(err(match refusal(&r, token.is_some()) {
                Access::NotFound => format!("{url}: Hugging Face has no such file"),
                Access::Unknown(e) => format!("{url}: Hugging Face answered {e}"),
                why => format!("{url}: {}", why.message()),
            }));
        }
        let to = header(&r, "location");
        if to.starts_with('/') && !to.starts_with("//") {
            at = format!("{base}{to}");
        } else if to.starts_with(&format!("{base}/")) {
            at = to;
        } else if to.starts_with("https://") || (base != HOST && to.starts_with("http://")) {
            return Ok(Place {
                address: to,
                authorization: None,
            });
        } else {
            return Err(err(format!("{url}: Hugging Face gave no address for it")));
        }
    }
    Err(err(format!(
        "{url}: Hugging Face kept sending it elsewhere"
    )))
}

/// Range reads of one file, asking for a new address before the last one
/// runs out.
pub(crate) struct HfFetcher {
    url: String,
    /// Whose token to use; `None`: that of the person using this program.
    account: Option<Account>,
    at: Mutex<Option<(Instant, Arc<HttpFetcher>)>>,
    etag: Mutex<Option<String>>,
}

impl HfFetcher {
    pub(crate) fn new(url: &str, account: Option<Account>) -> Self {
        Self {
            url: url.to_owned(),
            account,
            at: Mutex::new(None),
            etag: Mutex::new(None),
        }
    }

    /// The fetcher in use, or a new one when it is `spent` or too old.
    fn fetcher(&self, spent: Option<&Arc<HttpFetcher>>) -> Result<Arc<HttpFetcher>> {
        let mut at = self.at.lock().map_err(|_| err("stream lock poisoned"))?;
        if let Some((since, f)) = &*at
            && since.elapsed() < ASK_AGAIN
            && spent.is_none_or(|s| !Arc::ptr_eq(s, f))
        {
            return Ok(f.clone());
        }
        let place = match &self.account {
            Some(account) => locate_as(&self.url, account())?,
            None => locate(&self.url)?,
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

impl Fetcher for HfFetcher {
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
            Err(e) if e.to_string().contains("HTTP 403") || e.to_string().contains("HTTP 401") => {
                self.fetcher(Some(&f))?.range(start, end)
            }
            r => r,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const COMMIT: &str = "7e8d5a0b0aace41d8c8ec0f6ecea80e4ad2a61ec";

    #[test]
    fn addresses() {
        let u = format!("hf://datasets/MahmoodLab/hest@{COMMIT}/wsis/a b.tif");
        let f = HfFile::parse(&u).unwrap();
        assert_eq!(
            (f.repo.as_str(), f.path.as_str()),
            ("MahmoodLab/hest", "wsis/a b.tif")
        );
        assert_eq!(f.url(), u);
        assert!(f.web_url().ends_with(&format!(
            "/datasets/MahmoodLab/hest/resolve/{COMMIT}/wsis/a%20b.tif"
        )));
        for bad in [
            "hf://datasets/MahmoodLab/hest/wsis/a.tif".to_owned(),
            "hf://datasets/MahmoodLab/hest@main/a.tif".to_owned(),
            format!("hf://datasets/hest@{COMMIT}/a.tif"),
            format!("hf://datasets/a/../b@{COMMIT}/a.tif"),
            format!("hf://datasets/a/b@{COMMIT}/../../c/d"),
            format!("hf://models/a/b@{COMMIT}/a.tif"),
        ] {
            assert!(HfFile::parse(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn refusals_say_what_is_missing() {
        let r = Access::refused;
        let restricted = "Access to dataset MahmoodLab/hest is restricted. You must have access to it and be authenticated to access it. Please log in.";
        assert_eq!(r(401, "GatedRepo", restricted, false), Access::NoToken);
        assert_eq!(r(401, "GatedRepo", restricted, true), Access::BadToken);
        assert_eq!(
            r(
                403,
                "GatedRepo",
                "Access to dataset a/b is restricted and you are not in the authorized list. Visit https://huggingface.co/datasets/a/b to ask for access.",
                true
            ),
            Access::NeedsTerms
        );
        assert_eq!(
            r(
                403,
                "GatedRepo",
                "Your request to access dataset a/b is awaiting a review from the repo authors.",
                true
            ),
            Access::Waiting
        );
        assert_eq!(
            r(
                403,
                "",
                "Please enable access to public gated repositories in your fine-grained token settings to view this repository.",
                true
            ),
            Access::TokenTooNarrow
        );
        assert_eq!(r(404, "RepoNotFound", "", true), Access::NotFound);
    }

    #[test]
    fn a_token_does_not_show() {
        let t = Token::new(" hf_secret\n").unwrap();
        assert_eq!(t.secret(), "hf_secret");
        assert!(!format!("{t:?}").contains("secret"));
        assert!(Token::new("  ").is_none());
        assert!(Token::new("two words").is_none());
    }

    #[test]
    fn listings() {
        let l = parse_tree(
            r#"[{"type":"directory","oid":"a","size":0,"path":"wsis"},
                {"type":"file","oid":"b","size":3,"lfs":{"oid":"AB","size":3,"pointerSize":134},"path":"wsis/1.tif"},
                {"type":"file","oid":"c","size":2,"path":"README.md"}]"#,
        )
        .unwrap();
        assert_eq!(l.len(), 2);
        assert_eq!(l[0].sha256.as_deref(), Some("ab"));
        assert_eq!(l[1].sha256, None);
        assert_eq!(
            next_page(r#"<https://huggingface.co/api/x?cursor=1>; rel="next""#).as_deref(),
            Some("https://huggingface.co/api/x?cursor=1")
        );
        assert_eq!(next_page(""), None);
    }
}
