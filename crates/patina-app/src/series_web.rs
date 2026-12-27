//! A series from a Patina server's DICOM archive, over DICOMweb: the
//! headers from WADO-RS metadata, each slice's pixels as a frame the server
//! has decoded (so every transfer syntax the server reads shows, in the
//! browser too, where JPEG 2000, JPEG-LS and 12-bit JPEG do not decode).

use async_trait::async_trait;
use patina_radiology::{
    Error, Found, Result, Series, SeriesSource, SliceHeader, SlicePixels, Stored,
    headers_from_json, series_from_headers,
};
use patina_remote::http::Agent;

pub struct DicomWebSource {
    agent: Agent,
    token: String,
    /// `{server}/api/v1/projects/{p}/dicomweb`.
    root: String,
    study: String,
    series: Option<String>,
}

fn err(e: impl std::fmt::Display) -> Error {
    Error::Source(e.to_string())
}

impl DicomWebSource {
    pub fn new(
        server: &str,
        token: &str,
        project: &str,
        study: &str,
        series: Option<&str>,
    ) -> Result<Self> {
        let agent = Agent::new(&patina_remote::ConnectOptions::default()).map_err(err)?;
        Ok(Self {
            agent,
            token: token.to_owned(),
            root: format!(
                "{}/api/v1/projects/{}/dicomweb",
                server.trim_end_matches('/'),
                enc(project)
            ),
            study: study.to_owned(),
            series: series.map(str::to_owned),
        })
    }

    async fn json(&self, url: &str) -> Result<serde_json::Value> {
        let r = self
            .agent
            .call_async("GET", url, Some(&self.token), None, "")
            .await
            .map_err(err)?;
        // Nothing found is an empty answer.
        if r.body.is_empty() {
            return Ok(serde_json::Value::Null);
        }
        serde_json::from_slice(&r.body).map_err(err)
    }

    /// The outlines the study holds, where only one of its series was read.
    async fn stored(&self) -> Result<Vec<Stored>> {
        let mut out = Vec::new();
        for modality in ["SEG", "RTSTRUCT"] {
            let url = format!(
                "{}/studies/{}/instances?Modality={modality}&includefield=0008103E",
                self.root, self.study
            );
            out.extend(self.outlines(headers_from_json(&self.json(&url).await?)));
        }
        Ok(out)
    }

    /// Those of `headers` that are outlines, by where the archive has them.
    fn outlines(&self, headers: Vec<SliceHeader>) -> Vec<Stored> {
        let outlines = headers.into_iter().filter(SliceHeader::is_outline);
        let stored = outlines.map(|h| Stored {
            key: format!(
                "studies/{}/series/{}/instances/{}",
                self.study, h.series, h.sop_instance
            ),
            title: h.description,
        });
        stored.collect()
    }

    fn metadata_url(&self) -> String {
        match &self.series {
            Some(s) => format!("{}/studies/{}/series/{}/metadata", self.root, self.study, s),
            None => format!("{}/studies/{}/metadata", self.root, self.study),
        }
    }
}

/// Project ids are URL-safe already; keep a stray slash or space from
/// breaking the path.
fn enc(s: &str) -> String {
    s.replace('%', "%25")
        .replace('/', "%2F")
        .replace(' ', "%20")
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl SeriesSource for DicomWebSource {
    fn name(&self) -> String {
        format!("{}/studies/{}", self.root, self.study)
    }

    fn whole_files(&self) -> bool {
        false
    }

    /// On the desktop this blocks (the command runs on the UI thread, like
    /// a disk scan); in the browser it is a `fetch` and the view shows
    /// "Loading series" until it answers.
    async fn find(&self) -> Result<Found> {
        let headers = headers_from_json(&self.json(&self.metadata_url()).await?);
        let outlines = match self.series {
            // The scan is worth showing without them.
            Some(_) => self.stored().await.unwrap_or_else(|e| {
                log::warn!("looking for outlines stored with the scan: {e}");
                Vec::new()
            }),
            None => self.outlines(headers.clone()),
        };
        Ok(Found {
            series: series_from_headers(headers),
            outlines,
        })
    }

    async fn outline(&self, key: &str) -> Result<Vec<u8>> {
        let url = format!("{}/{key}", self.root);
        let r = self
            .agent
            .call_async("GET", &url, Some(&self.token), None, "")
            .await
            .map_err(err)?;
        first_part(r.content_type.as_deref().unwrap_or(""), r.body)
    }

    async fn pixels(&self, series: &Series, index: usize) -> Result<SlicePixels> {
        let slice = series
            .slices
            .get(index)
            .ok_or_else(|| err(format!("no slice {index}")))?;
        let url = format!(
            "{}/studies/{}/series/{}/instances/{}/frames/1",
            self.root, self.study, series.series_instance_uid, slice.key
        );
        let r = self
            .agent
            .call_async("GET", &url, Some(&self.token), None, "")
            .await
            .map_err(err)?;
        let frame = first_part(r.content_type.as_deref().unwrap_or(""), r.body)?;
        Ok(SlicePixels::Native(frame))
    }
}

/// The body of the first part of a `multipart/related` reply (or the whole
/// body if it is not multipart).
fn first_part(content_type: &str, body: Vec<u8>) -> Result<Vec<u8>> {
    let Some(boundary) = content_type.split(';').find_map(|p| {
        let (k, v) = p.trim().split_once('=')?;
        k.eq_ignore_ascii_case("boundary")
            .then(|| v.trim_matches('"').to_owned())
    }) else {
        return Ok(body);
    };
    let delim = format!("--{boundary}");
    let find = |hay: &[u8], needle: &[u8], from: usize| {
        hay.get(from..)?
            .windows(needle.len())
            .position(|w| w == needle)
            .map(|i| i + from)
    };
    let start = find(&body, delim.as_bytes(), 0).ok_or_else(|| err("no multipart boundary"))?;
    let head_end = find(&body, b"\r\n\r\n", start).ok_or_else(|| err("no part headers"))? + 4;
    let end = find(&body, format!("\r\n{delim}").as_bytes(), head_end)
        .ok_or_else(|| err("unterminated multipart part"))?;
    Ok(body[head_end..end].to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_first_part() {
        let body = b"--b1\r\nContent-Type: application/octet-stream\r\n\r\n\x01\x02\r\n\x03\r\n--b1\r\n\r\nzz\r\n--b1--".to_vec();
        let got = first_part(
            "multipart/related; type=\"application/octet-stream\"; boundary=b1",
            body,
        )
        .unwrap();
        assert_eq!(got, b"\x01\x02\r\n\x03");
        assert_eq!(
            first_part("application/octet-stream", vec![7]).unwrap(),
            vec![7]
        );
    }
}
