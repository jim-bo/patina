//! AWS Signature Version 4 for S3 requests.
//!
//! Signs the GET requests the streamer makes (range reads and object
//! listings) so Patina can read private buckets on AWS and on S3-compatible
//! stores (Versity S3 Gateway, Ceph RGW, NetApp StorageGRID, Dell ECS and
//! others) that are reached through a custom endpoint. Only headers are
//! signed; bodies are always empty.

use std::time::{SystemTime, UNIX_EPOCH};

use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};

/// SHA-256 of an empty body.
pub const EMPTY_SHA256: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

/// An access key pair, with a session token for temporary credentials.
#[derive(Clone)]
pub struct Credentials {
    pub access_key_id: String,
    pub secret_access_key: String,
    pub session_token: Option<String>,
}

impl std::fmt::Debug for Credentials {
    // Never print the secret or the token.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Credentials")
            .field("access_key_id", &self.access_key_id)
            .finish_non_exhaustive()
    }
}

/// Signs requests for one region with one set of credentials.
#[derive(Clone, Debug)]
pub struct Signer {
    pub region: String,
    pub credentials: Credentials,
}

impl Signer {
    /// The headers to add to a GET of `url` that already carries `headers`
    /// (lower-case names, such as `range`): `x-amz-date`,
    /// `x-amz-content-sha256`, `x-amz-security-token` when there is a
    /// session token, and `authorization`.
    pub fn sign_get(&self, url: &str, headers: &[(&str, &str)]) -> Vec<(String, String)> {
        self.sign_get_at(url, headers, SystemTime::now())
    }

    fn sign_get_at(
        &self,
        url: &str,
        headers: &[(&str, &str)],
        now: SystemTime,
    ) -> Vec<(String, String)> {
        let secs = now
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);
        let (amz_date, day) = amz_date(secs);
        let (host, path, query) = split_url(url);

        let mut all: Vec<(String, String)> = vec![
            ("host".into(), host),
            ("x-amz-content-sha256".into(), EMPTY_SHA256.into()),
            ("x-amz-date".into(), amz_date.clone()),
        ];
        if let Some(t) = &self.credentials.session_token {
            all.push(("x-amz-security-token".into(), t.clone()));
        }
        for (k, v) in headers {
            all.push((k.to_ascii_lowercase(), v.trim().to_owned()));
        }
        all.sort_by(|a, b| a.0.cmp(&b.0));
        let signed: Vec<&str> = all.iter().map(|(k, _)| k.as_str()).collect();
        let signed = signed.join(";");
        let canonical_headers: String = all.iter().map(|(k, v)| format!("{k}:{v}\n")).collect();
        let canonical = format!(
            "GET\n{}\n{}\n{canonical_headers}\n{signed}\n{EMPTY_SHA256}",
            canonical_path(&path),
            canonical_query(&query)
        );

        let scope = format!("{day}/{}/s3/aws4_request", self.region);
        let to_sign = format!(
            "AWS4-HMAC-SHA256\n{amz_date}\n{scope}\n{}",
            hex(&Sha256::digest(canonical.as_bytes()))
        );
        let key = [day.as_str(), self.region.as_str(), "s3", "aws4_request"]
            .iter()
            .fold(
                format!("AWS4{}", self.credentials.secret_access_key).into_bytes(),
                |k, part| hmac(&k, part.as_bytes()),
            );
        let signature = hex(&hmac(&key, to_sign.as_bytes()));

        let mut out = vec![
            ("x-amz-date".to_owned(), amz_date),
            ("x-amz-content-sha256".to_owned(), EMPTY_SHA256.to_owned()),
        ];
        if let Some(t) = &self.credentials.session_token {
            out.push(("x-amz-security-token".to_owned(), t.clone()));
        }
        out.push((
            "authorization".to_owned(),
            format!(
                "AWS4-HMAC-SHA256 Credential={}/{scope}, SignedHeaders={signed}, Signature={signature}",
                self.credentials.access_key_id
            ),
        ));
        out
    }
}

fn hmac(key: &[u8], data: &[u8]) -> Vec<u8> {
    let mut m = <Hmac<Sha256> as Mac>::new_from_slice(key).expect("HMAC takes any key length");
    m.update(data);
    m.finalize().into_bytes().to_vec()
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// `20130524T000000Z` and `20130524` for a Unix time.
fn amz_date(secs: i64) -> (String, String) {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    let day = format!("{y:04}{m:02}{d:02}");
    let time = format!(
        "{day}T{:02}{:02}{:02}Z",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    );
    (time, day)
}

/// Days since 1970-01-01 to a proleptic Gregorian date (Howard Hinnant's
/// algorithm).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Host (with a non-default port), path and query of a URL.
fn split_url(url: &str) -> (String, String, String) {
    let (scheme, rest) = url.split_once("://").unwrap_or(("https", url));
    let (authority, path_query) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    let host = match (scheme, authority.rsplit_once(':')) {
        ("https", Some((h, "443"))) | ("http", Some((h, "80"))) => h.to_owned(),
        _ => authority.to_owned(),
    };
    let (path, query) = path_query.split_once('?').unwrap_or((path_query, ""));
    (host, path.to_owned(), query.to_owned())
}

/// The path as sent, which Patina already percent-encodes (S3 does not
/// encode it a second time).
fn canonical_path(path: &str) -> String {
    if path.is_empty() {
        "/".into()
    } else {
        path.to_owned()
    }
}

/// Query parameters sorted by name, each name and value encoded the AWS
/// way.
fn canonical_query(query: &str) -> String {
    if query.is_empty() {
        return String::new();
    }
    let mut parts: Vec<(String, String)> = query
        .split('&')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            (aws_encode(&decode(k)), aws_encode(&decode(v)))
        })
        .collect();
    parts.sort();
    parts
        .into_iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("&")
}

fn aws_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16)
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn example() -> Signer {
        // The example credentials from the AWS SigV4 documentation.
        Signer {
            region: "us-east-1".into(),
            credentials: Credentials {
                access_key_id: "AKIAIOSFODNN7EXAMPLE".into(),
                secret_access_key: "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY".into(),
                session_token: None,
            },
        }
    }

    fn may_24_2013() -> SystemTime {
        // 2013-05-24T00:00:00Z
        UNIX_EPOCH + Duration::from_secs(1_369_353_600)
    }

    fn auth(h: &[(String, String)]) -> &str {
        &h.iter().find(|(k, _)| k == "authorization").unwrap().1
    }

    #[test]
    fn matches_the_aws_get_object_example() {
        // "Example: GET Object" in the S3 SigV4 header-signing docs.
        let h = example().sign_get_at(
            "https://examplebucket.s3.amazonaws.com/test.txt",
            &[("range", "bytes=0-9")],
            may_24_2013(),
        );
        assert_eq!(
            auth(&h),
            "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20130524/us-east-1/s3/aws4_request, \
             SignedHeaders=host;range;x-amz-content-sha256;x-amz-date, \
             Signature=f0e8bdb87c964420e857bd35b5d6ed310bd44f0170aba48dd91039c6036bdb41"
        );
    }

    #[test]
    fn matches_the_aws_list_objects_example() {
        // "Example: GET Bucket (List Objects)".
        let h = example().sign_get_at(
            "https://examplebucket.s3.amazonaws.com/?max-keys=2&prefix=J",
            &[],
            may_24_2013(),
        );
        assert!(
            auth(&h).ends_with(
                "Signature=34b48302e7b5fa45bde8084f4b7868a86f0a534bc59db6670ed5711ef69dc6f7"
            ),
            "{}",
            auth(&h)
        );
    }

    #[test]
    fn dates_and_ports() {
        assert_eq!(amz_date(0), ("19700101T000000Z".into(), "19700101".into()));
        assert_eq!(amz_date(951_825_600).1, "20000229");
        assert_eq!(
            split_url("http://127.0.0.1:7070/b/k?x=1").0,
            "127.0.0.1:7070"
        );
        assert_eq!(
            split_url("https://s3.example.org:443/b").0,
            "s3.example.org"
        );
    }
}
