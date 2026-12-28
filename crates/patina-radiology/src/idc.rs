//! Series read straight from the Imaging Data Commons' public bucket, with
//! no Patina server in between: how patina.bio, a site of static files,
//! shows radiology. Nothing is re-hosted; the browser fetches IDC's own
//! files and decodes them itself.
//!
//! IDC keeps each series in one folder named by its CRDC series UUID, one
//! Part 10 file per image. [`IdcSource::series`] lists the folder and reads
//! only the start of each file, up to the pixel data, to sort the slices;
//! [`IdcSource::pixels`] fetches one whole file.
//!
//! The bucket is on Amazon S3 and Google Cloud Storage, and both answer
//! requests from any site. Google's copy is the default because it speaks
//! HTTP/2: a browser fetches many slices at once there, against six at a
//! time from S3.
//!
//! Reading every header of a long series takes seconds, and the files' names
//! say nothing of their order. [`SeriesSource::find_showing`] therefore reads
//! a few headers first and gives the slice among them nearest the middle to
//! show while it reads the rest. A site can also keep the
//! headers of the series it links to in a small file beside its pages
//! ([`IdcSource::with_index`], made by `examples/idc_index.rs`). It holds
//! where slices sit, not images or anything about the patient, and
//! without it the source reads the bucket.

use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;

use crate::{
    Early, Error, Found, Result, Series, SeriesSource, SliceHeader, SlicePixels, decode_pixels,
    header_from_part10, series_from_headers,
};

/// IDC's public bucket on Google Cloud Storage.
pub const BUCKET: &str = "https://storage.googleapis.com/idc-open-data";

/// The one for what may not be used commercially (CC BY-NC).
pub const NC_BUCKET: &str = "https://storage.googleapis.com/idc-open-cr";

/// The one for collections that IDC publishes apart (`idc-open-data-two` on
/// Amazon S3).
pub const SECOND_BUCKET: &str = "https://storage.googleapis.com/idc-open-idc1";

/// How much of each file is read for its header. CT, MR and PET headers
/// in IDC are mostly 3 to 10 KB; a longer one means reading the whole file.
const HEADER_BYTES: u64 = 8 * 1024;

/// Requests in flight at once while reading headers.
const PARALLEL: usize = 48;

/// How many headers, spread over the files, are read to find a slice near the
/// middle. The files are in no order, so with fewer it is often far from it.
const SAMPLES: usize = 15;

/// The most images one series may have.
const MAX_IMAGES: usize = 5_000;

/// Fetches byte ranges of URLs. The crate's own ([`IdcSource::new`]) uses
/// the browser's `fetch` or, natively, blocking HTTPS; tests bring theirs.
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
pub trait Fetch {
    /// `url`'s body, or only its first `first` bytes. Statuses other than
    /// 200 and 206 are errors.
    async fn get(&self, url: &str, first: Option<u64>) -> std::result::Result<Vec<u8>, String>;

    /// The first `first` bytes of each URL, in order, several at a time.
    async fn heads(&self, urls: &[String], first: u64)
    -> Vec<std::result::Result<Vec<u8>, String>>;
}

#[cfg(target_arch = "wasm32")]
type SharedFetch = Arc<dyn Fetch>;
#[cfg(not(target_arch = "wasm32"))]
type SharedFetch = Arc<dyn Fetch + Send + Sync>;

/// Takes the slice to show early.
type Show<'a> = &'a (dyn Fn(Early) + Send + Sync);

/// One series in IDC's public bucket.
pub struct IdcSource {
    folder: String,
    bucket: String,
    fetch: SharedFetch,
    index: Option<String>,
}

impl IdcSource {
    /// The series in the folder `crdc_series_uuid` (IDC's
    /// `crdc_series_uuid` column), from [`BUCKET`].
    pub fn new(crdc_series_uuid: &str) -> Self {
        Self::with_fetch(crdc_series_uuid, BUCKET, Arc::new(web::Http::new()))
    }

    /// The series `source` names: `idc:<uuid>` is in [`BUCKET`],
    /// `idc-nc:<uuid>` in [`NC_BUCKET`] and `idc-2:<uuid>` in
    /// [`SECOND_BUCKET`].
    pub fn named(source: &str) -> Option<Self> {
        let (kind, uuid) = source.split_once(':')?;
        let bucket = match kind {
            "idc" => BUCKET,
            "idc-nc" => NC_BUCKET,
            "idc-2" => SECOND_BUCKET,
            _ => return None,
        };
        Some(Self::with_fetch(uuid, bucket, Arc::new(web::Http::new())))
    }

    /// The same from another copy of the bucket, or through another
    /// [`Fetch`].
    pub fn with_fetch(crdc_series_uuid: &str, bucket: &str, fetch: SharedFetch) -> Self {
        Self {
            folder: crdc_series_uuid.trim().to_ascii_lowercase(),
            bucket: bucket.trim_end_matches('/').to_owned(),
            fetch,
            index: None,
        }
    }

    /// Read the series' headers from `url` (what [`IdcSource::headers`]
    /// gives, as JSON) before trying the bucket.
    pub fn with_index(mut self, url: impl Into<String>) -> Self {
        self.index = Some(url.into());
        self
    }

    /// The headers kept at the index, if there is one that fits.
    async fn indexed(&self) -> Option<Vec<SliceHeader>> {
        let url = self.index.as_ref()?;
        let read = async {
            let body = self.fetch.get(url, None).await?;
            let headers: Vec<SliceHeader> =
                serde_json::from_slice(&body).map_err(|e| e.to_string())?;
            // Only this series' own files, from the bucket.
            let prefix = format!("{}/{}/", self.bucket, self.folder);
            let ours = |h: &SliceHeader| h.key.strip_prefix(&prefix).is_some_and(is_plain);
            if headers.is_empty() || !headers.iter().all(ours) {
                return Err("it is for another series".to_owned());
            }
            Ok(headers)
        };
        read.await
            .map_err(|e| log::warn!("{url}: {e}; reading the bucket instead"))
            .ok()
    }

    /// Every image's header, read from the bucket.
    pub async fn headers(&self) -> Result<Vec<SliceHeader>> {
        self.headers_showing(None).await
    }

    async fn headers_showing(&self, early: Option<Show<'_>>) -> Result<Vec<SliceHeader>> {
        let mut urls: Vec<String> = self
            .files()
            .await?
            .into_iter()
            .map(|k| format!("{}/{k}", self.bucket))
            .collect();
        // Fewer are all asked for at once: nothing to show sooner.
        let Some(show) = early.filter(|_| urls.len() > PARALLEL) else {
            return self.heads(&urls).await;
        };
        let n = urls.len();
        let mut i = 0;
        let (sample, rest): (Vec<_>, Vec<_>) = urls.drain(..).partition(|_| {
            i += 1;
            // Whether a sample falls on this file.
            i * SAMPLES / n > (i - 1) * SAMPLES / n
        });
        let mut headers = self.heads(&sample).await?;
        // The slice is asked for first, then the headers beside it.
        let (_, rest) = futures_util::future::join(
            async {
                match self.near_middle(headers.clone()).await {
                    Ok(slice) => show(slice),
                    // The series may still open; if not, that says why.
                    Err(e) => log::warn!("no slice to show early: {e}"),
                }
            },
            self.heads(&rest),
        )
        .await;
        headers.extend(rest?);
        Ok(headers)
    }

    /// The headers of the images at `urls`.
    async fn heads(&self, urls: &[String]) -> Result<Vec<SliceHeader>> {
        let heads = self.fetch.heads(urls, HEADER_BYTES).await;
        let mut headers = Vec::with_capacity(urls.len());
        for (url, head) in urls.iter().zip(heads) {
            // A missing slice would look like anatomy that is not there,
            // so one failure fails the series.
            headers.push(self.header(url, head).await?);
        }
        Ok(headers)
    }

    /// Of the slices with these headers, the one nearest the middle of their
    /// extent.
    async fn near_middle(&self, headers: Vec<SliceHeader>) -> Result<Early> {
        let series = series_from_headers(headers).into_iter().next();
        let series = series.ok_or_else(|| Error::NoImages(PathBuf::from(&self.folder)))?;
        let at = |k: usize| series.slices[k].location;
        let last = series.slices.len() - 1;
        let index = match (at(0), at(last)) {
            (Some(a), Some(b)) => {
                let off = |k: &usize| at(*k).map_or(f64::MAX, |x| (x - (a + b) / 2.0).abs());
                (0..=last).min_by(|j, k| off(j).total_cmp(&off(k)))
            }
            _ => None,
        }
        .unwrap_or(last / 2);
        let plane = decode_pixels(&series, index, self.pixels(&series, index).await?)?;
        Ok(Early {
            series,
            index,
            plane,
        })
    }

    async fn found(&self, early: Option<Show<'_>>) -> Result<Found> {
        if !is_uuid(&self.folder) {
            return Err(self.error("not a CRDC series UUID"));
        }
        let headers = match self.indexed().await {
            Some(h) => h,
            None => self.headers_showing(early).await?,
        };
        let series = series_from_headers(headers);
        if series.is_empty() {
            return Err(Error::NoImages(PathBuf::from(&self.folder)));
        }
        Ok(Found {
            series,
            outlines: Vec::new(),
        })
    }

    /// The whole of a series that is one file, as masks are.
    pub async fn file(&self) -> Result<Vec<u8>> {
        let files = self.files().await?;
        let [key] = files.as_slice() else {
            return Err(self.error(format!("one file expected, {} there", files.len())));
        };
        let url = format!("{}/{key}", self.bucket);
        self.fetch.get(&url, None).await.map_err(|e| self.error(e))
    }

    fn error(&self, why: impl std::fmt::Display) -> Error {
        Error::Unsupported(format!(
            "Imaging Data Commons series {}: {why}",
            self.folder
        ))
    }

    /// Every image file in the folder.
    async fn files(&self) -> Result<Vec<String>> {
        // The folder becomes part of a URL and comes from links people
        // share, so it must be a UUID and nothing else.
        if !is_uuid(&self.folder) {
            return Err(self.error("not a CRDC series UUID"));
        }
        let mut files = Vec::new();
        let mut marker = String::new();
        loop {
            let url = format!("{}?prefix={}/&marker={marker}", self.bucket, self.folder);
            let body = self
                .fetch
                .get(&url, None)
                .await
                .map_err(|e| self.error(e))?;
            let xml = String::from_utf8_lossy(&body);
            let keys = elements(&xml, "Key");
            let last = keys.last().map(|k| (*k).to_owned());
            files.extend(
                keys.into_iter()
                    .filter(|k| k.ends_with(".dcm") && is_plain(k))
                    .map(str::to_owned),
            );
            if files.len() > MAX_IMAGES {
                return Err(self.error(format!("more than {MAX_IMAGES} images")));
            }
            // A page that says there is more but gives nothing, or gives
            // the same again, would loop for ever.
            let more = elements(&xml, "IsTruncated").first() == Some(&"true");
            match last.filter(|k| more && is_plain(k) && *k > marker) {
                Some(k) => marker = k,
                None => break,
            }
        }
        if files.is_empty() {
            return Err(self.error("no images there"));
        }
        Ok(files)
    }

    async fn header(
        &self,
        url: &str,
        head: std::result::Result<Vec<u8>, String>,
    ) -> Result<SliceHeader> {
        let mut bytes = head.map_err(|e| self.error(e))?;
        if !holds_pixel_tag(&bytes) {
            bytes = self.fetch.get(url, None).await.map_err(|e| self.error(e))?;
        }
        header_from_part10(&bytes, url)
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl SeriesSource for IdcSource {
    fn name(&self) -> String {
        "Imaging Data Commons".into()
    }

    async fn find(&self) -> Result<Found> {
        self.found(None).await
    }

    async fn find_showing(&self, early: Show<'_>) -> Result<Found> {
        self.found(Some(early)).await
    }

    async fn pixels(&self, series: &Series, index: usize) -> Result<SlicePixels> {
        let slice = series
            .slices
            .get(index)
            .ok_or_else(|| Error::Unsupported(format!("no slice {index}")))?;
        self.fetch
            .get(&slice.key, None)
            .await
            .map(SlicePixels::Part10)
            .map_err(|e| self.error(e))
    }
}

fn is_uuid(s: &str) -> bool {
    s.len() == 36
        && s.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
}

/// A key made only of characters that mean themselves in a URL.
fn is_plain(key: &str) -> bool {
    key.bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"-_./".contains(&b))
}

/// The text of each `<name>` in a bucket listing. The listing is flat and
/// the names wanted from it hold no markup, so this needs no XML parser.
fn elements<'a>(xml: &'a str, name: &str) -> Vec<&'a str> {
    let (open, close) = (format!("<{name}>"), format!("</{name}>"));
    xml.split(open.as_str())
        .skip(1)
        .filter_map(|rest| rest.split_once(close.as_str()).map(|(text, _)| text))
        .collect()
}

/// Whether the Pixel Data tag (little endian) is in `bytes`, so a header
/// cut off before its end is not taken for a whole one.
fn holds_pixel_tag(bytes: &[u8]) -> bool {
    bytes.windows(4).any(|w| w == [0xE0, 0x7F, 0x10, 0x00])
}

#[cfg(not(target_arch = "wasm32"))]
mod web {
    use super::{Fetch, PARALLEL};
    use async_trait::async_trait;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    /// The biggest single image read.
    const MAX_BODY: u64 = 1 << 30;

    /// Blocking HTTPS: callers are on worker threads.
    pub struct Http(ureq::Agent);

    impl Http {
        pub fn new() -> Self {
            // ring, as in patina-remote: it builds without cmake or NASM.
            #[allow(deprecated)]
            let tls = ureq::tls::TlsConfig::builder()
                .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                .unversioned_rustls_crypto_provider(Arc::new(
                    rustls::crypto::ring::default_provider(),
                ))
                .build();
            Self(
                ureq::Agent::config_builder()
                    .tls_config(tls)
                    .timeout_global(Some(Duration::from_secs(120)))
                    .max_idle_connections_per_host(PARALLEL)
                    .build()
                    .into(),
            )
        }
    }

    impl Http {
        fn read(&self, url: &str, first: Option<u64>) -> Result<Vec<u8>, String> {
            let mut req = self.0.get(url);
            if let Some(n) = first {
                req = req.header("Range", format!("bytes=0-{}", n.saturating_sub(1)));
            }
            req.call()
                .and_then(|mut r| r.body_mut().with_config().limit(MAX_BODY).read_to_vec())
                .map_err(|e| e.to_string())
        }
    }

    #[async_trait]
    impl Fetch for Http {
        async fn get(&self, url: &str, first: Option<u64>) -> Result<Vec<u8>, String> {
            self.read(url, first)
        }

        async fn heads(&self, urls: &[String], first: u64) -> Vec<Result<Vec<u8>, String>> {
            let next = AtomicUsize::new(0);
            let mut out: Vec<_> = std::thread::scope(|s| {
                let workers: Vec<_> = (0..PARALLEL.min(urls.len()))
                    .map(|_| {
                        s.spawn(|| {
                            let mut mine = Vec::new();
                            while let Some((i, u)) = {
                                let i = next.fetch_add(1, Ordering::Relaxed);
                                urls.get(i).map(|u| (i, u))
                            } {
                                mine.push((i, self.read(u, Some(first))));
                            }
                            mine
                        })
                    })
                    .collect();
                workers
                    .into_iter()
                    .flat_map(|w| w.join().expect("header reader"))
                    .collect()
            });
            out.sort_by_key(|(i, _)| *i);
            out.into_iter().map(|(_, r)| r).collect()
        }
    }
}

#[cfg(target_arch = "wasm32")]
mod web {
    use super::{Fetch, PARALLEL};
    use async_trait::async_trait;
    use futures_util::StreamExt;
    use wasm_bindgen::JsCast;
    use wasm_bindgen_futures::JsFuture;

    /// The page's `fetch`, with no cookies: the bucket is another site.
    pub struct Http;

    impl Http {
        pub fn new() -> Self {
            Self
        }
    }

    async fn read(url: &str, first: Option<u64>) -> Result<Vec<u8>, String> {
        let js = |e: wasm_bindgen::JsValue| format!("{e:?}");
        let unreachable = || "could not reach the bucket".to_owned();
        let init = web_sys::RequestInit::new();
        init.set_credentials(web_sys::RequestCredentials::Omit);
        if let Some(n) = first {
            let headers = web_sys::Headers::new().map_err(js)?;
            headers
                .set("Range", &format!("bytes=0-{}", n.saturating_sub(1)))
                .map_err(js)?;
            init.set_headers(&headers);
        }
        let window = web_sys::window().ok_or("no window")?;
        let resp = JsFuture::from(window.fetch_with_str_and_init(url, &init))
            .await
            .map_err(|_| unreachable())?;
        let resp: web_sys::Response = resp.dyn_into().map_err(js)?;
        if !resp.ok() {
            return Err(format!("the bucket answered {}", resp.status()));
        }
        let body = JsFuture::from(resp.array_buffer().map_err(js)?)
            .await
            .map_err(|_| unreachable())?;
        Ok(js_sys::Uint8Array::new(&body).to_vec())
    }

    #[async_trait(?Send)]
    impl Fetch for Http {
        async fn get(&self, url: &str, first: Option<u64>) -> Result<Vec<u8>, String> {
            read(url, first).await
        }

        async fn heads(&self, urls: &[String], first: u64) -> Vec<Result<Vec<u8>, String>> {
            futures_util::stream::iter(urls.iter().map(|u| read(u, Some(first))))
                .buffered(PARALLEL)
                .collect()
                .await
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_uuids_and_plain_keys_reach_a_url() {
        assert!(is_uuid("f2a9d551-9135-4060-9366-de13a99c6dd2"));
        assert!(!is_uuid("f2a9d551-9135-4060-9366-de13a99c6dd"));
        assert!(!is_uuid("../../../9135-4060-9366-de13a99c6dd2"));
        assert!(is_plain("a/b-c_1.dcm"));
        assert!(!is_plain("a/b?x=1&y.dcm"));
    }

    #[test]
    fn reads_a_listing() {
        let xml = "<R><IsTruncated>false</IsTruncated><Contents><Key>a/1.dcm</Key></Contents>\
                   <Contents><Key>a/2.dcm</Key></Contents></R>";
        assert_eq!(elements(xml, "Key"), ["a/1.dcm", "a/2.dcm"]);
        assert_eq!(elements(xml, "IsTruncated"), ["false"]);
        assert!(elements(xml, "NextMarker").is_empty());
    }
}
