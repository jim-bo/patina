//! The channel names of a dataset's slides, read from their files: what a
//! mapping (see `docs/reference/mappings.md`) is drafted from and checked
//! against.

use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use patina_core::mapping::Mapping;
use patina_core::mapping_draft::{Seen, SeenSlide};
use patina_core::{Channels, TileSource};

use crate::{Entry, Lock, LockRow};

/// Slides opened at once. Nearly all the time is waiting on their source.
const AT_ONCE: usize = 8;

/// What [`read`] found.
#[derive(Debug, Default)]
pub struct Names {
    pub seen: Seen,
    /// Slides read, and how many of them are plain pictures.
    pub read: usize,
    pub pictures: usize,
    /// Slides that could not be opened, and why.
    pub failed: Vec<(String, String)>,
}

/// The slides to read: every one the entry streams, or `limit` of them, one
/// of each stain first and the rest spread over the dataset.
pub fn choose(lock: &Lock, limit: usize) -> Vec<&LockRow> {
    let all: Vec<&LockRow> = lock
        .rows
        .iter()
        .filter(|r| r.role == "slide" && r.action == "stream")
        .collect();
    if all.len() <= limit {
        return all;
    }
    let mut stains = std::collections::BTreeSet::new();
    let mut picked: Vec<usize> = (0..all.len())
        .filter(|i| stains.insert(&all[*i].stain))
        .take(limit)
        .collect();
    let more = limit - picked.len();
    let rest: Vec<usize> = (0..all.len()).filter(|i| !picked.contains(i)).collect();
    picked.extend((0..more).map(|k| rest[k * rest.len() / more]));
    picked.sort_unstable();
    picked.into_iter().map(|i| all[i]).collect()
}

/// Open slides and read their channel names. Only headers are read.
pub fn read(rows: &[&LockRow]) -> Names {
    let next = AtomicUsize::new(0);
    let done = Mutex::new(Vec::new());
    std::thread::scope(|s| {
        for _ in 0..AT_ONCE.min(rows.len()) {
            s.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(r) = rows.get(i) else { return };
                    let got = patina_slide::open_url(&r.url)
                        .map(|s| s.info().channels.clone())
                        .map_err(|e| e.to_string());
                    if let Ok(mut d) = done.lock() {
                        d.push((i, got));
                    }
                }
            });
        }
    });
    let mut done = done.into_inner().unwrap_or_default();
    done.sort_by_key(|d| d.0);
    let mut out = Names::default();
    for (i, got) in done {
        let slide = rows[i].slide.clone();
        match got {
            Ok(Channels::Multi { channels, .. }) => {
                out.read += 1;
                out.seen.slides.push(SeenSlide { slide, channels });
            }
            Ok(Channels::Rgb) => {
                out.read += 1;
                out.pictures += 1;
            }
            Err(e) => out.failed.push((slide, e)),
        }
    }
    out
}

/// What the nightly check says about a dataset's shipped mapping: names in
/// a few of its files that the mapping does not have.
pub fn drift(entry: &Entry, lock: &Lock) -> Vec<String> {
    let Some(m) = patina_core::mapping::for_dataset(&entry.id, &entry.version) else {
        return Vec::new();
    };
    let rows: Vec<&LockRow> = if m.panels.is_empty() {
        choose(lock, 3)
    } else {
        // One slide of each panel.
        m.panels
            .iter()
            .filter_map(|p| lock.row(p.slides.first()?))
            .collect()
    };
    compare(m, &read(&rows))
}

fn compare(m: &Mapping, names: &Names) -> Vec<String> {
    let mut out: Vec<String> = names
        .failed
        .iter()
        .map(|(s, e)| format!("mapping: cannot read the channel names of {s}: {e}"))
        .collect();
    for s in &names.seen.slides {
        let have: Vec<&str> = s.channels.iter().map(|c| c.name.as_str()).collect();
        let missing = m.uncovered(&have);
        if !missing.is_empty() {
            out.push(format!(
                "mapping: {} has channels it does not cover: {}",
                s.slide,
                missing.join(", ")
            ));
        } else if !m.knows(&have) || m.panel_for_slide(&s.slide) != m.panel_of(&have) {
            out.push(format!(
                "mapping: {} no longer has its panel's channels",
                s.slide
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use patina_core::ChannelInfo;

    fn lock(stains: &[&str]) -> Lock {
        Lock {
            rows: stains
                .iter()
                .enumerate()
                .map(|(i, s)| LockRow {
                    slide: format!("s{i}"),
                    role: "slide".into(),
                    action: "stream".into(),
                    stain: (*s).into(),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        }
    }

    #[test]
    fn a_sample_has_every_stain() {
        let l = lock(&["A", "A", "A", "A", "A", "A", "A", "B", "A", "C"]);
        let names = |n| -> Vec<String> { choose(&l, n).iter().map(|r| r.slide.clone()).collect() };
        assert_eq!(names(3), ["s0", "s7", "s9"]);
        assert_eq!(names(5), ["s0", "s1", "s4", "s7", "s9"]);
        assert_eq!(names(50).len(), 10);
    }

    #[test]
    fn names_a_mapping_lacks_are_reported() {
        let m = patina_core::mapping::for_dataset("orion-crc", "2023.1").unwrap();
        let names = |extra: &[&str]| {
            let all = m.channels.iter().map(|c| c.source.as_str());
            let channels = all
                .chain(extra.iter().copied())
                .map(|n| ChannelInfo {
                    name: n.into(),
                    ..Default::default()
                })
                .collect();
            let slide = "CRC01".into();
            Names {
                seen: Seen {
                    slides: vec![SeenSlide { slide, channels }],
                },
                ..Default::default()
            }
        };
        assert!(compare(m, &names(&[])).is_empty());
        let out = compare(m, &names(&["21_CD56_Argo900"]));
        assert!(out[0].contains("21_CD56_Argo900"), "{out:?}");
    }
}
