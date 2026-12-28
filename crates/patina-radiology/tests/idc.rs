//! `IdcSource` against a pretend bucket holding the phantom: it must give
//! the same series as the files on disk, whatever the listing's pages and
//! the headers' lengths, and never a series with slices missing.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use patina_radiology::idc::Fetch;
use patina_radiology::testing::{Phantom, write_phantom};
use patina_radiology::{DiskSource, Early, Found, IdcSource, SeriesSource, Values, decode_pixels};

const FOLDER: &str = "f2a9d551-9135-4060-9366-de13a99c6dd2";
const BUCKET: &str = "https://bucket.example";

#[derive(Default)]
struct Bucket {
    objects: BTreeMap<String, Vec<u8>>,
    /// Keys per listing page.
    page: usize,
    /// Give at most this much of a file's start, as if headers were longer.
    cut: Option<usize>,
    broken: Option<String>,
    /// Files on the page's own site.
    site: BTreeMap<String, Vec<u8>>,
    asked: Mutex<Vec<String>>,
}

#[async_trait]
impl Fetch for Bucket {
    async fn get(&self, url: &str, first: Option<u64>) -> Result<Vec<u8>, String> {
        self.asked.lock().unwrap().push(url.to_owned());
        if let Some(query) = url.strip_prefix(&format!("{BUCKET}?")) {
            let part = |name: &str| {
                query
                    .split('&')
                    .find_map(|p| p.strip_prefix(&format!("{name}=")))
                    .unwrap()
            };
            let (prefix, marker) = (part("prefix"), part("marker"));
            let left: Vec<_> = self
                .objects
                .keys()
                .filter(|k| k.starts_with(prefix) && k.as_str() > marker)
                .collect();
            let keys: String = left
                .iter()
                .take(self.page)
                .map(|k| format!("<Contents><Key>{k}</Key></Contents>"))
                .collect();
            return Ok(format!(
                "<ListBucketResult><IsTruncated>{}</IsTruncated>{keys}</ListBucketResult>",
                left.len() > self.page
            )
            .into_bytes());
        }
        if let Some(name) = url.strip_prefix("/radiology/") {
            return self.site.get(name).cloned().ok_or("404".into());
        }
        let key = url.strip_prefix(&format!("{BUCKET}/")).unwrap();
        if self.broken.as_deref() == Some(key) {
            return Err("the bucket answered 503".into());
        }
        let bytes = self.objects.get(key).ok_or("the bucket answered 404")?;
        let n = first.map_or(bytes.len(), |n| self.cut.unwrap_or(n as usize));
        Ok(bytes[..n.min(bytes.len())].to_vec())
    }

    async fn heads(&self, urls: &[String], first: u64) -> Vec<Result<Vec<u8>, String>> {
        let mut out = Vec::new();
        for u in urls {
            out.push(self.get(u, Some(first)).await);
        }
        out
    }
}

fn bucket() -> (tempfile::TempDir, Bucket) {
    let dir = tempfile::tempdir().unwrap();
    // 128 x 128 x 2 bytes: longer than the part read for headers.
    let p = Phantom {
        size: 128,
        ..Phantom::default()
    };
    let objects = write_phantom(dir.path(), &p)
        .unwrap()
        .iter()
        .enumerate()
        .map(|(i, f)| (format!("{FOLDER}/{i:03}.dcm"), std::fs::read(f).unwrap()))
        .collect();
    let b = Bucket {
        objects,
        page: 5,
        ..Bucket::default()
    };
    (dir, b)
}

#[test]
fn same_series_as_on_disk() {
    for cut in [None, Some(200)] {
        let (dir, mut b) = bucket();
        b.cut = cut;
        b.objects
            .insert(format!("{FOLDER}/readme.txt"), b"not an image".to_vec());
        let b = Arc::new(b);
        let idc = IdcSource::with_fetch(FOLDER, BUCKET, b.clone());
        let got = pollster::block_on(idc.series()).unwrap();
        let disk = DiskSource {
            path: dir.path().to_path_buf(),
        };
        let want = pollster::block_on(disk.series()).unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].slices.len(), 12);
        for i in 0..12 {
            assert_eq!(
                got[0].slices[i].sop_instance_uid,
                want[0].slices[i].sop_instance_uid
            );
            let g = pollster::block_on(idc.pixels(&got[0], i)).unwrap();
            let w = pollster::block_on(disk.pixels(&want[0], i)).unwrap();
            let (Values::I16(g), Values::I16(w)) = (
                decode_pixels(&got[0], i, g).unwrap().values,
                decode_pixels(&want[0], i, w).unwrap().values,
            ) else {
                panic!("CT fits i16");
            };
            assert_eq!(g, w, "slice {i}");
        }
        let lists = b
            .asked
            .lock()
            .unwrap()
            .iter()
            .filter(|u| u.contains("?prefix"))
            .count();
        assert_eq!(lists, 3, "13 keys, five to a page");
    }
}

#[test]
fn one_missing_slice_fails_the_series() {
    let (_dir, mut b) = bucket();
    b.broken = Some(format!("{FOLDER}/007.dcm"));
    let e = pollster::block_on(IdcSource::with_fetch(FOLDER, BUCKET, Arc::new(b)).series())
        .unwrap_err();
    assert!(e.to_string().contains("503"), "{e}");
}

#[test]
fn other_folders_and_empty_ones_are_refused() {
    let (_dir, b) = bucket();
    let b = Arc::new(b);
    for bad in ["", "..", "f2a9d551-9135-4060-9366-de13a99c6dd2/../x"] {
        let e =
            pollster::block_on(IdcSource::with_fetch(bad, BUCKET, b.clone()).series()).unwrap_err();
        assert!(e.to_string().contains("UUID"), "{e}");
    }
    assert!(b.asked.lock().unwrap().is_empty(), "nothing was fetched");
    let none = "00000000-0000-4000-8000-000000000000";
    let e = pollster::block_on(IdcSource::with_fetch(none, BUCKET, b).series()).unwrap_err();
    assert!(e.to_string().contains("no images"), "{e}");
}

#[test]
fn an_index_saves_reading_headers_but_only_for_its_own_series() {
    let (_dir, mut b) = bucket();
    let plain = {
        let (_dir, b) = bucket();
        IdcSource::with_fetch(FOLDER, BUCKET, Arc::new(b))
    };
    let headers = pollster::block_on(plain.headers()).unwrap();
    let want = pollster::block_on(plain.series()).unwrap();
    b.site
        .insert("good.json".into(), serde_json::to_vec(&headers).unwrap());
    let mut other = headers;
    other[3].key = "https://elsewhere.example/x.dcm".into();
    b.site
        .insert("bad.json".into(), serde_json::to_vec(&other).unwrap());
    let b = Arc::new(b);
    for (name, asks) in [("good.json", 1), ("bad.json", 16), ("none.json", 16)] {
        b.asked.lock().unwrap().clear();
        let got = pollster::block_on(
            IdcSource::with_fetch(FOLDER, BUCKET, b.clone())
                .with_index(format!("/radiology/{name}"))
                .series(),
        )
        .unwrap();
        assert_eq!(
            serde_json::to_value(&got).unwrap(),
            serde_json::to_value(&want).unwrap(),
            "{name}"
        );
        assert_eq!(b.asked.lock().unwrap().len(), asks, "{name}");
        assert_eq!(got[0].slices[0].key, want[0].slices[0].key);
    }
}

/// A bucket of `n` slices whose files are in no order, as IDC's are.
fn shuffled(n: usize) -> (tempfile::TempDir, Bucket) {
    let dir = tempfile::tempdir().unwrap();
    let p = Phantom {
        slices: n,
        size: 128,
        ..Phantom::default()
    };
    let objects = write_phantom(dir.path(), &p)
        .unwrap()
        .iter()
        .enumerate()
        .map(|(i, f)| {
            let name = (i * 37 + 11) % n;
            (format!("{FOLDER}/{name:03}.dcm"), std::fs::read(f).unwrap())
        })
        .collect();
    let b = Bucket {
        objects,
        page: 1000,
        ..Bucket::default()
    };
    (dir, b)
}

/// What a source gives early, and what it finds.
fn showing(source: &IdcSource) -> (Vec<Early>, patina_radiology::Result<Found>) {
    let early = Mutex::new(Vec::new());
    let found = pollster::block_on(source.find_showing(&|e| early.lock().unwrap().push(e)));
    (early.into_inner().unwrap(), found)
}

#[test]
fn a_long_series_gives_a_slice_near_the_middle_before_the_rest() {
    let n = 120;
    let (_dir, b) = shuffled(n);
    let b = Arc::new(b);
    let idc = IdcSource::with_fetch(FOLDER, BUCKET, b.clone());
    let (early, found) = showing(&idc);
    let series = found.unwrap().series.remove(0);
    assert_eq!(series.slices.len(), n);

    let [early] = early.as_slice() else {
        panic!("one slice early, not {}", early.len());
    };
    let uid = &early.series.slices[early.index].sop_instance_uid;
    let at = (series.slices.iter())
        .position(|s| s.sop_instance_uid == *uid)
        .unwrap();
    assert!(at.abs_diff(n / 2) <= n / 8, "slice {at} of {n}");
    let whole = pollster::block_on(idc.pixels(&series, at)).unwrap();
    let whole = decode_pixels(&series, at, whole).unwrap();
    let (Values::I16(a), Values::I16(b_)) = (&early.plane.values, &whole.values) else {
        panic!("CT fits i16");
    };
    assert_eq!(a, b_);

    // The listing, 15 headers, the slice, then the other headers; no header twice.
    let asked = b.asked.lock().unwrap();
    assert_eq!(asked[16], early.series.slices[early.index].key);
    assert_eq!(asked.len(), 1 + n + 1 + 1, "with the slice read again here");
}

#[test]
fn a_short_or_indexed_series_gives_no_slice_early() {
    let (_dir, b) = shuffled(48);
    let (early, found) = showing(&IdcSource::with_fetch(FOLDER, BUCKET, Arc::new(b)));
    assert!(early.is_empty());
    assert_eq!(found.unwrap().series[0].slices.len(), 48);

    let (_dir, mut b) = shuffled(60);
    let headers = pollster::block_on(
        IdcSource::with_fetch(FOLDER, BUCKET, Arc::new(shuffled(60).1)).headers(),
    )
    .unwrap();
    let index = serde_json::to_vec(&headers).unwrap();
    b.site.insert("kept.json".into(), index);
    let idc = IdcSource::with_fetch(FOLDER, BUCKET, Arc::new(b)).with_index("/radiology/kept.json");
    let (early, found) = showing(&idc);
    assert!(early.is_empty());
    assert_eq!(found.unwrap().series[0].slices.len(), 60);
}

#[test]
fn a_slice_shown_early_does_not_hide_that_one_is_missing() {
    let (_dir, mut b) = shuffled(120);
    // Not one of the headers read first.
    b.broken = Some(format!("{FOLDER}/000.dcm"));
    let (early, found) = showing(&IdcSource::with_fetch(FOLDER, BUCKET, Arc::new(b)));
    assert_eq!(early.len(), 1);
    assert!(found.unwrap_err().to_string().contains("503"));
}
