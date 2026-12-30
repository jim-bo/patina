//! Files on Synapse, Sage Bionetworks' store of research data, read with the
//! person's own account.
//!
//! A file is named `synapse://syn<number>.<version>/<file name>`. The number
//! and version are Synapse's own way to name one state of a file; the file
//! name is there for people, and tells Patina the format.
//!
//! Synapse shows many files to anyone but hands them out only to people who
//! are signed in, and some only once they accept more terms. The token is the
//! person's own; [`crate::accounts`] says where it goes.

use std::sync::{Arc, RwLock};

use patina_types::{PatinaError, Result};

use crate::hf::{Access, Account, Place, Response, Token, ask};

const SCHEME: &str = "synapse://";
const HOST: &str = "https://repo-prod.prod.sagebase.org";

/// Where a person makes a token. Synapse's form cannot be filled in from an
/// address.
pub const NEW_TOKEN_PAGE: &str = "https://www.synapse.org/PersonalAccessTokens:0";

static ACCOUNT: RwLock<Option<Account>> = RwLock::new(None);
static ENDPOINT: RwLock<Option<String>> = RwLock::new(None);

/// Read files with the token `account` gives, from now on. For programs one
/// person runs for themselves, never for a server.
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

/// Talk to a stand-in for Synapse, for tests.
#[doc(hidden)]
pub fn use_endpoint(url: &str) {
    if let Ok(mut e) = ENDPOINT.write() {
        *e = Some(url.trim_end_matches('/').to_owned());
    }
}

fn endpoint() -> String {
    ENDPOINT
        .read()
        .ok()
        .and_then(|e| e.clone())
        .unwrap_or_else(|| HOST.to_owned())
}

/// True for a `synapse://` address.
pub fn is_synapse_url(url: &str) -> bool {
    url.starts_with(SCHEME)
}

fn err(m: impl Into<String>) -> PatinaError {
    PatinaError::Backend(m.into())
}

/// One version of a file on Synapse.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SynapseFile {
    /// `syn` and a number.
    pub id: String,
    pub version: u32,
    pub name: String,
}

/// Whether `id` is `syn` and a number.
pub fn is_id(id: &str) -> bool {
    id.strip_prefix("syn")
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

impl SynapseFile {
    pub fn parse(url: &str) -> Result<Self> {
        let bad = || {
            err(format!(
                "{url}: not synapse://syn<number>.<version>/<file name>"
            ))
        };
        let rest = url.strip_prefix(SCHEME).ok_or_else(bad)?;
        let (of, name) = rest.split_once('/').ok_or_else(bad)?;
        let (id, version) = of.split_once('.').ok_or_else(bad)?;
        let version = version.parse().map_err(|_| bad())?;
        if !is_id(id) || version == 0 || name.is_empty() || name.contains('/') || name == ".." {
            return Err(bad());
        }
        Ok(Self {
            id: id.to_owned(),
            version,
            name: name.to_owned(),
        })
    }

    /// Its `synapse://` name.
    pub fn url(&self) -> String {
        format!("{SCHEME}{}.{}/{}", self.id, self.version, self.name)
    }

    /// Its page, for a browser.
    pub fn web_url(&self) -> String {
        format!(
            "https://www.synapse.org/Synapse:{}.{}",
            self.id, self.version
        )
    }
}

/// What `access` means on Synapse, and what the person can do about it.
pub fn message(access: &Access) -> String {
    match access {
        Access::Granted => "You have access to this dataset.".into(),
        Access::NoToken => "This dataset needs your own Synapse account, which is free. Connect it in the Data catalog.".into(),
        Access::BadToken => "Synapse does not accept the token Patina has. It may be mistyped, deleted or expired: connect again with a new one.".into(),
        Access::TokenTooNarrow => "Your token may not download files. Create one that allows View and Download, and connect again.".into(),
        Access::NeedsTerms => "Synapse asks for more before you can read this dataset. Open its page on Synapse to see what, then check again.".into(),
        Access::Waiting => "Your request is with the dataset's owners. Check again once they have approved it.".into(),
        Access::Refused => "Your Synapse account may not download this dataset.".into(),
        Access::NotFound => "Synapse has no such file.".into(),
        Access::Unknown(e) => format!("Could not ask Synapse: {e}"),
    }
}

/// Read a refusal, which comes with a reason in words.
fn refused(status: u16, reason: &str, sent_token: bool) -> Access {
    let says = reason.to_ascii_lowercase();
    match status {
        _ if says.contains("scope") => Access::TokenTooNarrow,
        403 if says.contains("access requirement") => Access::NeedsTerms,
        401 if sent_token => Access::BadToken,
        401 | 403 if !sent_token => Access::NoToken,
        403 => Access::Refused,
        404 => Access::NotFound,
        s => Access::Unknown(format!("HTTP {s}")),
    }
}

fn text(r: Response) -> std::result::Result<String, String> {
    r.into_body()
        .into_with_config()
        .limit(1 << 20)
        .read_to_string()
        .map_err(|e| e.to_string())
}

/// GET a path of Synapse's API.
fn get(path: &str, token: Option<&Token>) -> std::result::Result<String, Access> {
    let r = ask(&format!("{}{path}", endpoint()), token, None).map_err(Access::Unknown)?;
    let status = r.status();
    let body = text(r).map_err(Access::Unknown)?;
    if status.is_success() {
        return Ok(body);
    }
    let reason = serde_json::from_str::<serde_json::Value>(&body)
        .ok()
        .and_then(|v| Some(v["reason"].as_str()?.to_owned()))
        .unwrap_or_default();
    Err(refused(status.as_u16(), &reason, token.is_some()))
}

/// The name of the account `token` belongs to.
pub fn who(token: &Token) -> std::result::Result<String, Access> {
    let profile = get("/repo/v1/userProfile", Some(token)).map_err(|a| match a {
        Access::Refused => Access::BadToken,
        a => a,
    })?;
    serde_json::from_str::<serde_json::Value>(&profile)
        .ok()
        .and_then(|v| Some(v["userName"].as_str()?.to_owned()))
        // What Synapse calls someone who is not signed in.
        .filter(|n| n != "anonymous")
        .ok_or(Access::BadToken)
}

/// The signed address of a file for the next 15 minutes.
fn address(file: &SynapseFile, token: Option<&Token>) -> std::result::Result<String, Access> {
    let path = format!(
        "/repo/v1/entity/{}/version/{}/file?redirect=false",
        file.id, file.version
    );
    let to = get(&path, token)?;
    let to = to.trim();
    if to.starts_with("https://") || (endpoint() != HOST && to.starts_with("http://")) {
        Ok(to.to_owned())
    } else {
        Err(Access::Unknown("it gave no address for the file".into()))
    }
}

/// Whether `token` (none: nobody signed in) can read the file at `url`.
pub fn check_access(url: &str, token: Option<&Token>) -> Access {
    let Ok(file) = SynapseFile::parse(url) else {
        return Access::NotFound;
    };
    address(&file, token).map_or_else(|a| a, |_| Access::Granted)
}

pub(crate) fn locate_as(url: &str, token: Option<&Token>) -> Result<Place> {
    let file = SynapseFile::parse(url)?;
    address(&file, token)
        .map(|address| Place {
            address,
            authorization: None,
        })
        .map_err(|a| err(format!("{url}: {}", message(&a))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses() {
        let u = "synapse://syn31778960.1/HTA9_1_22_FULLmap.ome.tif";
        let f = SynapseFile::parse(u).unwrap();
        assert_eq!((f.id.as_str(), f.version), ("syn31778960", 1));
        assert_eq!(f.url(), u);
        assert_eq!(f.web_url(), "https://www.synapse.org/Synapse:syn31778960.1");
        for bad in [
            "synapse://syn31778960/a.tif",
            "synapse://31778960.1/a.tif",
            "synapse://syn31778960.0/a.tif",
            "synapse://syn31778960.1",
            "synapse://syn31778960.1/",
            "synapse://syn31778960.1/../a.tif",
            "synapse://syn1/2.1/a.tif",
            "synapse://syn.1/a.tif",
        ] {
            assert!(SynapseFile::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn refusals_say_what_is_missing() {
        let lack = "You lack DOWNLOAD access to the requested entity.";
        assert_eq!(refused(403, lack, false), Access::NoToken);
        assert_eq!(refused(403, lack, true), Access::Refused);
        assert_eq!(refused(401, "", true), Access::BadToken);
        assert_eq!(
            refused(
                403,
                "There are unmet access requirements that must be met to read content in the requested container.",
                true
            ),
            Access::NeedsTerms
        );
        assert_eq!(
            refused(404, "Resource: 'syn9' does not exist", true),
            Access::NotFound
        );
    }
}
