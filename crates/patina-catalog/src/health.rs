//! The catalog's nightly health check: is every dataset still where its
//! entry says, and still what it says?
//!
//! For each entry [`check`] lists the source afresh (a new lock), compares
//! it with the last lock kept (drift: files added, removed or changed),
//! compares the slide count with the entry's, reads the first bytes of a
//! few slides to see their sizes still match the lock, opens one slide
//! the way Patina streams it, reads a few slides' channel names where the
//! dataset has a mapping, and counts each annotation layer's slides.
//! Problems that stop a dataset loading are **errors**; drift and counts
//! that moved are **warnings** for a person to look at (a publisher adding
//! files is news, not breakage). [`markdown`] writes the report the
//! workflow publishes.

use std::time::Instant;

use serde::Serialize;

use patina_slide::ByteSource;

use crate::{Entry, Lock, LockRow};

/// How one dataset fared.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Health {
    pub id: String,
    pub version: String,
    pub title: String,
    /// Files and slides in the fresh lock.
    pub files: usize,
    pub slides: usize,
    pub slide_bytes: u64,
    /// The entry's own slide count.
    pub expected_slides: u64,
    /// Against the last lock kept, when there is one.
    pub drift: Option<crate::Drift>,
    /// Slides whose first bytes were read, and what came back.
    pub probes: Vec<Probe>,
    /// The slide opened as Patina streams it: name and pyramid size.
    pub opened: Option<String>,
    /// Each layer: id and slides covered.
    pub layers: Vec<(String, usize)>,
    pub seconds: f64,
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
}

impl Health {
    pub fn ok(&self) -> bool {
        self.errors.is_empty()
    }
}

/// One slide's first bytes.
#[derive(Debug, Clone, Serialize)]
pub struct Probe {
    pub slide: String,
    pub url: String,
    pub ok: bool,
    pub detail: String,
}

/// How the lines about drift start.
const CHANGED: &str = "the source changed since";

/// Check the datasets with errors again, `tries` times in all at most, with
/// `wait` before each round: an archive that drops a connection now and then
/// says nothing about its datasets. One at a time, to go easy on it.
pub fn again(
    all: &mut [Health],
    tries: usize,
    wait: impl Fn(usize),
    check: impl Fn(usize) -> Result<Health, String>,
) -> Result<(), String> {
    for round in 1..tries {
        if all.iter().all(Health::ok) {
            break;
        }
        wait(round);
        for (i, h) in all.iter_mut().enumerate().filter(|(_, h)| !h.ok()) {
            let mut new = check(i)?;
            // Listed before, the source was compared with its last lock
            // then. That lock has been replaced since, so what it showed is
            // carried over.
            if h.files > 0 {
                new.drift = h.drift.take();
                new.warnings.retain(|w| !w.starts_with(CHANGED));
                let old = h.warnings.iter().filter(|w| w.starts_with(CHANGED));
                new.warnings.extend(old.cloned());
            }
            *h = new;
        }
    }
    Ok(())
}

/// Up to `n` slides spread over the lock: first, last and between.
fn sample(rows: &[&LockRow], n: usize) -> Vec<LockRow> {
    if rows.is_empty() || n == 0 {
        return Vec::new();
    }
    let mut idx: Vec<usize> = (0..n.min(rows.len()))
        .map(|i| {
            if n <= 1 {
                0
            } else {
                i * (rows.len() - 1) / (n.min(rows.len()) - 1).max(1)
            }
        })
        .collect();
    idx.dedup();
    idx.into_iter().map(|i| rows[i].clone()).collect()
}

/// [`probe_once`], again after 1, 2 and 4 seconds when no answer came. Not
/// when the host stayed quiet: that took minutes, with tries of its own.
fn probe(row: &LockRow) -> Probe {
    let mut p = probe_once(row);
    for wait in [1, 2, 4] {
        // A size that differs is an answer.
        if p.ok || p.detail.starts_with("size ") || p.detail.contains("timeout: ") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_secs(wait));
        p = probe_once(row);
    }
    p
}

/// Read a file's first 16 bytes and check its full size against the lock.
/// Folders (DICOM series) are listed instead.
fn probe_once(row: &LockRow) -> Probe {
    let mut p = Probe {
        slide: row.slide.clone(),
        url: row.url.clone(),
        ok: false,
        detail: String::new(),
    };
    if row.url.ends_with('/') {
        // A series: its files must still add up to the lock's size.
        let listed = row
            .url
            .strip_prefix("s3://")
            .and_then(|r| r.split_once('/'))
            .ok_or_else(|| "not an s3:// folder".to_owned())
            .and_then(|(b, k)| crate::list_s3(b, k));
        match listed.map(|o| o.iter().map(|f| f.size).sum::<u64>()) {
            Ok(t) if t == row.size => {
                p.ok = true;
                p.detail = format!("{t} bytes");
            }
            Ok(t) => p.detail = format!("size {t}, the lock says {}", row.size),
            Err(e) => p.detail = e,
        }
        return p;
    }
    if let Some(size) = crate::runs::size(&row.url) {
        match size {
            Ok(t) if t == row.size => {
                p.ok = true;
                p.detail = format!("{t} bytes in all its files");
            }
            Ok(t) => p.detail = format!("size {t}, the lock says {}", row.size),
            Err(e) => p.detail = e.to_string(),
        }
        return p;
    }
    if let Some((zip, member)) = crate::zipped::split(&row.url) {
        let all = crate::zipped::members(zip);
        match all.and_then(|all| crate::zipped::find(zip, &all, member).cloned()) {
            Ok(m) if m.size == row.size => {
                p.ok = true;
                p.detail = format!("{} bytes in its archive", m.size);
            }
            Ok(m) => p.detail = format!("size {}, the lock says {}", m.size, row.size),
            Err(e) => p.detail = e.to_string(),
        }
        return p;
    }
    // Behind an address that the source gives out for a while.
    if patina_slide::is_account_url(&row.url) || patina_slide::crdc::is_crdc_url(&row.url) {
        match patina_slide::HttpSource::open(&row.url) {
            Ok(s) if s.len() == row.size => {
                p.ok = true;
                p.detail = format!("{} bytes", s.len());
            }
            Ok(s) => p.detail = format!("size {}, the lock says {}", s.len(), row.size),
            Err(e) => p.detail = e.to_string(),
        }
        return p;
    }
    let url = match crate::fetch::https(&row.url) {
        Ok(u) => u,
        Err(e) => {
            p.detail = e;
            return p;
        }
    };
    let agent = crate::resolve::agent();
    match agent.get(&url).header("Range", "bytes=0-15").call() {
        Ok(resp) => {
            if let Err(e) = crate::fetch::no_page(&resp, &url) {
                p.detail = e.to_string();
                return p;
            }
            let total = resp
                .headers()
                .get("content-range")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.rsplit('/').next())
                .and_then(|v| v.parse::<u64>().ok());
            match total {
                Some(t) if row.size > 0 && t != row.size => {
                    p.detail = format!("size {t}, the lock says {}", row.size);
                }
                Some(t) => {
                    p.ok = true;
                    p.detail = format!("{t} bytes");
                }
                None => {
                    p.detail = format!("no Content-Range (status {})", resp.status());
                }
            }
        }
        Err(e) => p.detail = e.to_string(),
    }
    p
}

/// Check one dataset. `previous` is the last lock kept for it; `open`
/// also opens one slide (a few MB streamed); `probes` is how many slides'
/// first bytes to read. Returns the health and the fresh lock, to keep for
/// the next run.
pub fn check(
    entry: &Entry,
    previous: Option<&Lock>,
    probes: usize,
    open: bool,
) -> (Health, Option<Lock>) {
    let start = Instant::now();
    let mut h = Health {
        id: entry.id.clone(),
        version: entry.version.clone(),
        title: entry.title.clone(),
        expected_slides: entry.slides,
        ..Default::default()
    };
    if entry.homepage.is_empty() {
        h.warnings.push("no homepage".into());
    }
    if entry.licence.is_empty() {
        h.errors.push("no licence".into());
    }
    // Files that need somebody's access are only listed, unless this program
    // has a token that can read them.
    let readable = !entry.needs_account()
        || entry.account().is_some_and(|(site, what)| {
            site.check_access(&what, site.token().as_ref())
                == patina_slide::accounts::Access::Granted
        });
    let (probes, open) = if readable { (probes, open) } else { (0, false) };
    if !readable {
        h.opened = Some("not opened: needs an account".into());
    }
    let lock = match crate::resolve(entry) {
        Ok(l) => l,
        Err(e) => {
            h.errors.push(format!("cannot list the source: {e}"));
            h.seconds = start.elapsed().as_secs_f64();
            return (h, None);
        }
    };
    h.files = lock.rows.len();
    let (n, bytes) = lock.slide_totals();
    h.slides = n;
    h.slide_bytes = bytes;
    let scans = lock.scan_totals().0;
    if n == 0 && scans == 0 {
        h.errors.push("the source lists no slides".into());
    } else if entry.slides > 0 && n as u64 != entry.slides {
        h.warnings.push(format!(
            "{n} slides at the source; the entry says {}",
            entry.slides
        ));
    }
    if let Some(old) = previous {
        let d = lock.diff(old);
        if !d.is_empty() {
            h.warnings.push(format!(
                "{CHANGED} {}: {} added, {} removed, {} changed",
                old.resolved,
                d.added.len(),
                d.removed.len(),
                d.changed.len()
            ));
        }
        h.drift = Some(d);
    }
    let slides: Vec<&LockRow> = lock
        .rows
        .iter()
        .filter(|r| r.role == "slide" && r.action == "stream")
        .collect();
    let series: Vec<&LockRow> = lock.rows.iter().filter(|r| r.opens_whole()).collect();
    for row in sample(&slides, probes)
        .into_iter()
        .chain(sample(&series, probes))
    {
        let p = probe(&row);
        if !p.ok {
            h.errors.push(format!("{}: {}", p.slide, p.detail));
        }
        h.probes.push(p);
    }
    // These have no address to read a few bytes from, so see that the
    // archive still gives a link to each package.
    let mut packages: Vec<(String, &str)> = lock
        .rows
        .iter()
        .filter_map(|r| crate::aspera::split(&r.url))
        .map(|(page, package, _)| (page, package))
        .collect();
    packages.sort();
    packages.dedup();
    for (page, package) in packages {
        let found = crate::aspera::link(&page, package);
        match &found {
            Ok(_) => {}
            // The archive's website does not answer every network, which
            // says nothing about the dataset.
            Err(e @ crate::FetchError::Network(_)) => h.warnings.push(e.to_string()),
            Err(e) => h.errors.push(e.to_string()),
        }
        h.probes.push(Probe {
            slide: format!("package {package}"),
            url: page,
            ok: found.is_ok(),
            detail: found.map_or_else(|e| e.to_string(), |_| "its link is there".into()),
        });
    }
    if open && let Some(row) = slides.first() {
        match patina_slide::open_url(&row.url) {
            Ok(s) => {
                let i = s.info();
                h.opened = Some(format!(
                    "{}: {} × {}, {} levels",
                    row.slide,
                    i.width(),
                    i.height(),
                    i.levels.len()
                ));
            }
            Err(e) => h.errors.push(format!("cannot open {}: {e}", row.slide)),
        }
    }
    if open {
        h.warnings.extend(crate::names::drift(entry, &lock));
    }
    for l in &entry.layers {
        let c = l.coverage(&lock);
        if c == 0 {
            h.errors.push(format!("layer {} covers no slides", l.id));
        }
        h.layers.push((l.id.clone(), c));
    }
    h.seconds = start.elapsed().as_secs_f64();
    (h, Some(lock))
}

fn gb(b: u64) -> String {
    format!("{:.1} GB", b as f64 / 1e9)
}

/// The report as Markdown: a table, then each dataset's problems.
pub fn markdown(all: &[Health], when: &str) -> String {
    let bad = all.iter().filter(|h| !h.ok()).count();
    let mut s = format!(
        "## Data catalog health, {when}\n\n{} datasets, {} with errors, {} with warnings.\n\n\
         | Dataset | Slides | Size | Layers | Opened | Time | State |\n\
         | --- | ---: | ---: | --- | --- | ---: | --- |\n",
        all.len(),
        bad,
        all.iter().filter(|h| !h.warnings.is_empty()).count()
    );
    for h in all {
        let layers: Vec<String> = h.layers.iter().map(|(id, n)| format!("{id} {n}")).collect();
        s.push_str(&format!(
            "| `{}` {} | {} | {} | {} | {} | {:.0} s | {} |\n",
            h.id,
            h.title,
            h.slides,
            gb(h.slide_bytes),
            if layers.is_empty() {
                "–".into()
            } else {
                layers.join(", ")
            },
            h.opened.as_deref().unwrap_or("–"),
            h.seconds,
            if !h.ok() {
                "error"
            } else if !h.warnings.is_empty() {
                "warning"
            } else {
                "ok"
            }
        ));
    }
    for h in all
        .iter()
        .filter(|h| !h.errors.is_empty() || !h.warnings.is_empty())
    {
        s.push_str(&format!("\n### `{}`\n\n", h.id));
        for e in &h.errors {
            s.push_str(&format!("- error: {e}\n"));
        }
        for w in &h.warnings {
            s.push_str(&format!("- warning: {w}\n"));
        }
        if let Some(d) = &h.drift {
            for (what, keys) in [
                ("added", &d.added),
                ("removed", &d.removed),
                ("changed", &d.changed),
            ] {
                for k in keys.iter().take(20) {
                    s.push_str(&format!("  - {what}: `{k}`\n"));
                }
                if keys.len() > 20 {
                    s.push_str(&format!("  - … {} more {what}\n", keys.len() - 20));
                }
            }
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(i: usize) -> LockRow {
        LockRow {
            slide: format!("s{i}"),
            ..Default::default()
        }
    }

    /// Asking a quiet host takes a minute each time, so it is not asked more
    /// often than for any file.
    #[test]
    fn a_quiet_host_does_not_hold_up_the_check() {
        use std::io::{Read, Write};
        use std::sync::atomic::{AtomicUsize, Ordering};
        static ASKED: AtomicUsize = AtomicUsize::new(0);
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/a.zip#a.tif", l.local_addr().unwrap());
        std::thread::spawn(move || {
            let mut open = Vec::new();
            for s in l.incoming() {
                let mut s = s.unwrap();
                ASKED.fetch_add(1, Ordering::Relaxed);
                let _ = s.read(&mut [0; 4096]);
                let _ = s.write_all(
                    b"HTTP/1.1 206 Partial Content\r\nContent-Length: 1\r\n\
                      Content-Range: bytes 0-0/8\r\n\r\n",
                );
                open.push(s);
            }
        });
        let p = probe(&LockRow {
            url,
            size: 8,
            ..Default::default()
        });
        assert!(!p.ok && p.detail.contains("timeout"), "{}", p.detail);
        assert_eq!(ASKED.load(Ordering::Relaxed), 4);
    }

    #[test]
    fn samples_spread_over_the_slides() {
        let rows: Vec<LockRow> = (0..10).map(row).collect();
        let refs: Vec<&LockRow> = rows.iter().collect();
        let s: Vec<String> = sample(&refs, 3).into_iter().map(|r| r.slide).collect();
        assert_eq!(s, ["s0", "s4", "s9"]);
        assert_eq!(sample(&refs[..1], 3).len(), 1);
        assert!(sample(&refs, 0).is_empty());
    }

    /// #1221: one dropped connection made a dataset count as broken.
    #[test]
    fn a_dataset_is_broken_only_if_it_fails_every_time() {
        let health = |id: &str, error: bool| Health {
            id: id.into(),
            files: 1,
            errors: error
                .then(|| "Connection reset".into())
                .into_iter()
                .collect(),
            ..Default::default()
        };
        let mut all = vec![
            health("fine", false),
            health("drops", true),
            health("gone", true),
        ];
        all[1]
            .warnings
            .push(format!("{CHANGED} yesterday: 1 added"));
        let asked = std::cell::RefCell::new(Vec::new());
        let waits = std::cell::RefCell::new(Vec::new());
        again(
            &mut all,
            3,
            |round| waits.borrow_mut().push(round),
            |i| {
                asked.borrow_mut().push(i);
                Ok(health(["fine", "drops", "gone"][i], i == 2))
            },
        )
        .unwrap();
        assert_eq!(
            all.iter().map(Health::ok).collect::<Vec<_>>(),
            [true, true, false]
        );
        assert_eq!(all[1].warnings.len(), 1, "what changed is still told");
        assert_eq!(*asked.borrow(), [1, 2, 2]);
        assert_eq!(*waits.borrow(), [1, 2]);
    }

    #[test]
    fn report_lists_errors_then_warnings() {
        let mut a = Health {
            id: "a".into(),
            title: "A".into(),
            slides: 2,
            ..Default::default()
        };
        a.errors.push("cannot open s1: gone".into());
        let b = Health {
            id: "b".into(),
            title: "B".into(),
            warnings: vec!["3 slides at the source; the entry says 2".into()],
            drift: Some(crate::Drift {
                added: vec!["x.svs".into()],
                ..Default::default()
            }),
            ..Default::default()
        };
        let md = markdown(&[a, b], "2026-12-16");
        assert!(
            md.contains("2 datasets, 1 with errors, 1 with warnings"),
            "{md}"
        );
        assert!(md.contains("- error: cannot open s1: gone"));
        assert!(md.contains("  - added: `x.svs`"));
        assert!(md.contains("| warning |"));
    }
}
