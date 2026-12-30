//! Open files in the National Cancer Institute's Cancer Research Data Commons
//! (CRDC), which its General Commons lists.
//!
//! A file is named `crdc://dg.4DFC/<UUID>/<file name>`. The part before the
//! file name is the commons' own lasting name for the file; the file name is
//! there for people, and tells Patina the format.
//!
//! The commons keeps its files in a private bucket and hands out a signed
//! address, good for an hour, to anyone who asks for an open file. No account
//! is needed, so Patina sends nothing about the person. Files that need an
//! approved request are refused.

use std::sync::RwLock;
use std::time::Duration;

use patina_types::{PatinaError, Result};

use crate::hf::Place;

const SCHEME: &str = "crdc://";
const HOST: &str = "https://nci-crdc.datacommons.io";
/// How the commons starts the name of each of its files.
const PREFIX: &str = "dg.4DFC";
/// It answers within a second or two; when it is down it says so only after
/// more than two minutes.
const PATIENCE: Duration = Duration::from_secs(20);
/// Ask for a new address well before the last one's hour is over.
pub(crate) const ASK_AGAIN: Duration = Duration::from_secs(40 * 60);

static ENDPOINT: RwLock<Option<String>> = RwLock::new(None);

/// Talk to a stand-in for the commons, for tests.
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

/// True for a `crdc://` address.
pub fn is_crdc_url(url: &str) -> bool {
    url.starts_with(SCHEME)
}

fn err(m: impl Into<String>) -> PatinaError {
    PatinaError::Backend(m.into())
}

/// A file of the commons.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrdcFile {
    /// The part of its name after `dg.4DFC/`.
    pub uuid: String,
    pub name: String,
}

fn is_uuid(s: &str) -> bool {
    s.len() == 36
        && s.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
}

impl CrdcFile {
    pub fn parse(url: &str) -> Result<Self> {
        let parts = || {
            let rest = url
                .strip_prefix(SCHEME)?
                .strip_prefix(PREFIX)?
                .strip_prefix('/')?;
            let (uuid, name) = rest.split_once('/')?;
            (is_uuid(uuid) && !name.is_empty() && !name.contains('/') && name != "..").then(|| {
                Self {
                    uuid: uuid.to_owned(),
                    name: name.to_owned(),
                }
            })
        };
        parts().ok_or_else(|| err(format!("{url}: not crdc://{PREFIX}/<UUID>/<file name>")))
    }

    /// Its `crdc://` name.
    pub fn url(&self) -> String {
        format!("{SCHEME}{PREFIX}/{}/{}", self.uuid, self.name)
    }

    /// Where the commons hands out its address, as JSON.
    pub fn web_url(&self) -> String {
        format!("{HOST}/user/data/download/{PREFIX}/{}", self.uuid)
    }
}

const DOWN: &str = "the National Cancer Institute's download service is not answering. It has been down for a day at a time before; try again later";

/// The signed address of a file for the next hour.
pub fn locate(url: &str) -> Result<Place> {
    let file = CrdcFile::parse(url)?;
    let host = endpoint();
    let ask = format!("{host}/user/data/download/{PREFIX}/{}", file.uuid);
    let agent = ureq::Agent::new_with_config(
        ureq::Agent::config_builder()
            .timeout_global(Some(PATIENCE))
            .http_status_as_error(false)
            .build(),
    );
    let mut answer = None;
    for attempt in 0..2 {
        if attempt > 0 {
            std::thread::sleep(Duration::from_millis(800));
        }
        match agent.get(&ask).call() {
            Ok(r) if r.status().as_u16() == 429 || r.status().is_server_error() => {}
            Ok(r) => {
                answer = Some(r);
                break;
            }
            // Waiting as long again would not help.
            Err(ureq::Error::Timeout(_)) => break,
            Err(_) => {}
        }
    }
    let Some(r) = answer else {
        return Err(err(format!("{url}: {DOWN}")));
    };
    match r.status().as_u16() {
        200 => {}
        401 | 403 => {
            return Err(err(format!(
                "{url}: this file is not open to everyone at the National Cancer Institute"
            )));
        }
        404 => {
            return Err(err(format!(
                "{url}: the National Cancer Institute has no such file"
            )));
        }
        s => return Err(err(format!("{url}: could not ask for the file: HTTP {s}"))),
    }
    let body = r
        .into_body()
        .into_with_config()
        .limit(1 << 20)
        .read_to_string()
        .map_err(|_| err(format!("{url}: {DOWN}")))?;
    let address = serde_json::from_str::<serde_json::Value>(&body)
        .ok()
        .and_then(|v| Some(v["url"].as_str()?.to_owned()))
        .filter(|a| a.starts_with("https://") || (host != HOST && a.starts_with("http://")))
        .ok_or_else(|| {
            err(format!(
                "{url}: the National Cancer Institute gave no address for the file"
            ))
        })?;
    Ok(Place {
        address,
        authorization: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses() {
        let u = "crdc://dg.4DFC/0034B61B-4352-47A5-BC0A-45F35E56FC2C/a b_deid.svs";
        let f = CrdcFile::parse(u).unwrap();
        assert_eq!(f.name, "a b_deid.svs");
        assert_eq!(f.url(), u);
        for bad in [
            "crdc://dg.4DFC/0034B61B-4352-47A5-BC0A-45F35E56FC2C",
            "crdc://dg.4DFC/0034B61B-4352-47A5-BC0A-45F35E56FC2C/",
            "crdc://dg.4DFC/0034B61B-4352-47A5-BC0A-45F35E56FC2C/../a.svs",
            "crdc://dg.4DFC/0034B61B-4352-47A5-BC0A-45F35E56FC2C/..",
            "crdc://dg.4DFC/0034B61B/a.svs",
            "crdc://dg.4DFC/../../../../user/user/xxxxxxxxxxxxxx/a.svs",
            "crdc://dg.XXXX/0034B61B-4352-47A5-BC0A-45F35E56FC2C/a.svs",
            "crdc://0034B61B-4352-47A5-BC0A-45F35E56FC2C/a.svs",
        ] {
            assert!(CrdcFile::parse(bad).is_err(), "{bad}");
        }
    }
}
