//! How a project file keeps a slide's detections.
//!
//! A set is one value in `detection_set`, as it always was, up to
//! [`WHOLE`]. SQLite takes at most a gigabyte in one value, and the largest
//! published slides have more nuclei than that (issue 420), so a larger set
//! is cut into rows of `detection_part`, and its value in `detection_set`
//! only says how long the whole is. That value reads as a set of a version
//! no app has, so a Patina from before the parts says that the set is newer
//! than it is, rather than showing none. When such a Patina saves its own
//! set over it, the value is whole again and the parts are not looked at.

use std::io::{self, Read, Write};
use std::sync::Arc;

use patina_core::genes::Genes;
use patina_core::{Detections, PatinaError, Result};
use rusqlite::{Connection, OptionalExtension, params};

use crate::{LocalStore, db, now};

/// The largest set kept as one value, which every Patina can read.
#[cfg(not(test))]
const WHOLE: usize = 256 << 20;
/// The size of a part: all of a large set that is in memory twice.
#[cfg(not(test))]
const PART: usize = 32 << 20;
#[cfg(test)]
const WHOLE: usize = 4_000;
#[cfg(test)]
const PART: usize = 1_000;

/// What a set in parts begins with: the format's name and version 5.
const IN_PARTS: &[u8; 8] = b"PDET\x05\0\0\0";

/// What gene counts in parts begin with: the format's name and version 2.
/// Older Patina versions read version 2 as newer than they support and keep
/// the slide's cell outlines without touching the stored gene counts.
const GENES_IN_PARTS: &[u8; 5] = b"PGEN\x02";

/// How long the set is, when `data` says that it is in parts.
fn in_parts(data: &[u8]) -> Option<usize> {
    let len = data.strip_prefix(IN_PARTS)?;
    usize::try_from(u64::from_le_bytes(len.try_into().ok()?)).ok()
}

/// How long the gene counts are, when `data` says that they are in parts.
fn genes_in_parts(data: &[u8]) -> Option<usize> {
    let len = data.strip_prefix(GENES_IN_PARTS)?;
    usize::try_from(u64::from_le_bytes(len.try_into().ok()?)).ok()
}

#[derive(Clone, Copy)]
enum PartTable {
    Detections,
    Genes,
}

impl PartTable {
    fn select_sql(self) -> &'static str {
        match self {
            Self::Detections => "SELECT data FROM detection_part WHERE slide_id = ?1 AND part = ?2",
            Self::Genes => "SELECT data FROM gene_part WHERE slide_id = ?1 AND part = ?2",
        }
    }

    fn insert_sql(self) -> &'static str {
        match self {
            Self::Detections => {
                "INSERT INTO detection_part (slide_id, part, data) VALUES (?1, ?2, ?3)"
            }
            Self::Genes => "INSERT INTO gene_part (slide_id, part, data) VALUES (?1, ?2, ?3)",
        }
    }
}

fn value_of(c: &Connection, slide: i64) -> Result<Option<Vec<u8>>> {
    c.query_row(
        "SELECT data FROM detection_set WHERE slide_id = ?1",
        [slide],
        |r| r.get(0),
    )
    .optional()
    .map_err(db)
}

fn part_of(
    c: &Connection,
    table: PartTable,
    slide: i64,
    part: i64,
) -> rusqlite::Result<Option<Vec<u8>>> {
    c.query_row(table.select_sql(), [slide, part], |r| r.get(0))
        .optional()
}

/// A set's parts, read one after the other.
struct Parts<'a> {
    c: &'a Connection,
    table: PartTable,
    slide: i64,
    next: i64,
    now: io::Cursor<Vec<u8>>,
}

impl<'a> Parts<'a> {
    fn new(c: &'a Connection, table: PartTable, slide: i64) -> Self {
        Self {
            c,
            table,
            slide,
            next: 0,
            now: io::Cursor::default(),
        }
    }
}

impl Read for Parts<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            let n = self.now.read(buf)?;
            if n > 0 || buf.is_empty() {
                return Ok(n);
            }
            // Let go of the last part before the next one comes.
            self.now = io::Cursor::default();
            match part_of(self.c, self.table, self.slide, self.next).map_err(io::Error::other)? {
                Some(data) => self.now = io::Cursor::new(data),
                None => return Ok(0),
            }
            self.next += 1;
        }
    }
}

/// A slide's stored set, whole.
pub(crate) fn load(c: &Connection, slide: i64) -> Result<Option<Vec<u8>>> {
    let Some(data) = value_of(c, slide)? else {
        return Ok(None);
    };
    let Some(len) = in_parts(&data) else {
        return Ok(Some(data));
    };
    let mut all = Vec::new();
    all.try_reserve_exact(len).map_err(|_| {
        PatinaError::Backend("not enough memory for this slide's detections".into())
    })?;
    Parts::new(c, PartTable::Detections, slide).read_to_end(&mut all)?;
    if all.len() != len {
        return Err(PatinaError::Backend(
            "this slide's detections are cut short".into(),
        ));
    }
    Ok(Some(all))
}

/// A slide's stored set, read a part at a time.
pub(crate) fn read(c: &Connection, slide: i64) -> Result<Option<Detections>> {
    let Some(data) = value_of(c, slide)? else {
        return Ok(None);
    };
    let mut set = match in_parts(&data) {
        Some(len) => Detections::decode_from(Parts::new(c, PartTable::Detections, slide), len),
        None => Detections::decode(&data),
    }
    .map_err(PatinaError::Backend)?;
    if set.runs.iter().any(|r| r["genes"].is_string()) {
        let genes = "SELECT data FROM gene_set WHERE slide_id = ?1";
        let genes: Option<Vec<u8>> = c
            .query_row(genes, [slide], |r| r.get(0))
            .optional()
            .map_err(db)?;
        // The cells are worth having without their counts, and counts that
        // can't be read stay in the file.
        let decoded = genes.map(|g| match genes_in_parts(&g) {
            Some(len) => Genes::decode_from(Parts::new(c, PartTable::Genes, slide), len),
            None => Genes::decode(&g),
        });
        if let Some(Ok(g)) = decoded {
            set.set_genes(Arc::new(g));
        }
    }
    Ok(Some(set))
}

/// Cuts what is written to it into parts.
struct Cutter<'a> {
    c: &'a Connection,
    table: PartTable,
    slide: i64,
    next: i64,
    now: Vec<u8>,
}

impl Cutter<'_> {
    fn store(&mut self) -> io::Result<()> {
        self.c
            .execute(
                self.table.insert_sql(),
                params![self.slide, self.next, self.now],
            )
            .map_err(|e| io::Error::other(format!("part {}: {e}", self.next)))?;
        self.next += 1;
        self.now.clear();
        Ok(())
    }
}

impl Write for Cutter<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let n = buf.len().min(PART - self.now.len());
        self.now.extend_from_slice(&buf[..n]);
        if self.now.len() == PART {
            self.store()?;
        }
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        if !self.now.is_empty() {
            self.store()?;
        }
        Ok(())
    }
}

/// When a set is saved, to the millionth of a second: counts of the cells go
/// by it to tell one set from the next ([`patina_core::project::Slide::cells`]).
fn moment() -> String {
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    let micros = t.map_or(0, |t| t.subsec_micros());
    format!("{}.{micros:06}Z", now().trim_end_matches('Z'))
}

impl LocalStore {
    /// Keep the gene counts of the set just stored. They never change, so
    /// they are written once, not each time a cell gets another class.
    pub(crate) fn put_genes(&self, slide: i64, set: &Detections) -> Result<()> {
        let mut c = self.conn.lock().expect("project lock");
        let tx = c.transaction().map_err(db)?;
        let kept: Option<String> = tx
            .query_row(
                "SELECT fingerprint FROM gene_set WHERE slide_id = ?1",
                [slide],
                |r| r.get(0),
            )
            .optional()
            .map_err(db)?;
        let named = |k: &String| set.runs.iter().any(|r| r["genes"] == **k);
        if kept.as_ref().is_some_and(|k| !named(k)) {
            tx.execute("DELETE FROM gene_set WHERE slide_id = ?1", [slide])
                .map_err(db)?;
        }
        if let Some(g) = set.genes().filter(|g| !g.listed_only())
            && kept.as_deref() != Some(g.fingerprint())
        {
            let len = g.encoded_len();
            let whole = len <= WHOLE;
            let mut value = Vec::new();
            if whole {
                value.reserve_exact(len);
                g.encode_into(&mut value)?;
            } else {
                value.extend_from_slice(GENES_IN_PARTS);
                value.extend_from_slice(&(len as u64).to_le_bytes());
            }
            tx.execute(
                "INSERT INTO gene_set (slide_id, fingerprint, data) VALUES (?1, ?2, ?3)
                 ON CONFLICT (slide_id) DO UPDATE SET fingerprint = ?2, data = ?3",
                params![slide, g.fingerprint(), value],
            )
            .map_err(db)?;
            tx.execute("DELETE FROM gene_part WHERE slide_id = ?1", [slide])
                .map_err(db)?;
            if !whole {
                let mut w = Cutter {
                    c: &tx,
                    table: PartTable::Genes,
                    slide,
                    next: 0,
                    now: Vec::with_capacity(PART),
                };
                g.encode_into(&mut w)?;
                w.flush()?;
            }
        }
        tx.commit().map_err(db)
    }

    /// Replace a slide's set with the `len` bytes that `write` writes.
    pub(crate) fn put_detections(
        &self,
        slide: i64,
        len: usize,
        write: impl FnOnce(&mut dyn Write) -> io::Result<()>,
    ) -> Result<()> {
        let whole = len <= WHOLE;
        let mut value = Vec::new();
        let mut write = Some(write);
        if whole {
            value.reserve_exact(len);
            write.take().expect("not written yet")(&mut value)?;
        } else {
            value.extend_from_slice(IN_PARTS);
            value.extend_from_slice(&(len as u64).to_le_bytes());
        }
        let mut c = self.conn.lock().expect("project lock");
        let tx = c.transaction().map_err(db)?;
        tx.execute(
            "INSERT INTO detection_set (slide_id, data, created_by, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?4)
             ON CONFLICT (slide_id) DO UPDATE SET data = ?2, updated_at = ?4",
            params![slide, value, self.actor(), moment()],
        )
        .map_err(db)?;
        tx.execute("DELETE FROM detection_part WHERE slide_id = ?1", [slide])
            .map_err(db)?;
        if let Some(write) = write {
            let mut w = Cutter {
                c: &tx,
                table: PartTable::Detections,
                slide,
                next: 0,
                now: Vec::with_capacity(PART),
            };
            write(&mut w)?;
            w.flush()?;
        }
        tx.commit().map_err(db)
    }
}

/// Copy a set's parts and gene counts, if it has any, to another file, one
/// at a time.
pub(crate) fn copy_parts(
    from: &LocalStore,
    slide: i64,
    to: &Connection,
    slide_there: i64,
) -> rusqlite::Result<()> {
    let from = from.conn.lock().expect("project lock");
    for part in 0.. {
        let Some(data) = part_of(&from, PartTable::Detections, slide, part)? else {
            break;
        };
        to.execute(
            "INSERT INTO detection_part (slide_id, part, data) VALUES (?1, ?2, ?3)",
            params![slide_there, part, data],
        )?;
    }
    let genes: Option<(String, Vec<u8>)> = from
        .query_row(
            "SELECT fingerprint, data FROM gene_set WHERE slide_id = ?1",
            [slide],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if let Some((fingerprint, data)) = genes {
        to.execute(
            "INSERT INTO gene_set (slide_id, fingerprint, data) VALUES (?1, ?2, ?3)",
            params![slide_there, fingerprint, data],
        )?;
        for part in 0.. {
            let Some(data) = part_of(&from, PartTable::Genes, slide, part)? else {
                break;
            };
            to.execute(
                "INSERT INTO gene_part (slide_id, part, data) VALUES (?1, ?2, ?3)",
                params![slide_there, part, data],
            )?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use patina_core::Detection;
    use patina_core::project::{NewSlide, ProjectStore};
    use pollster::block_on;

    fn cells(n: usize) -> Detections {
        let mut d = Detections::new();
        let row = |i: usize| {
            let x = i as f32;
            let cell = Detection {
                nucleus: vec![[x, 0.0], [x + 4.0, 0.0], [x + 4.0, 4.0]],
                class: i.is_multiple_of(2).then(|| "Tumor".to_owned()),
                ..Default::default()
            };
            (cell, vec![x])
        };
        d.append(&["Area".to_owned()], (0..n).map(row).collect());
        d.runs.push(serde_json::json!({ "model": "test" }));
        d
    }

    fn add(s: &LocalStore, p: &String) -> String {
        let slide = NewSlide {
            uri: "/data/a.svs".into(),
            name: "a".into(),
            ..Default::default()
        };
        block_on(s.add_slide(p, slide)).unwrap()
    }

    fn folder(name: &str) -> std::path::PathBuf {
        let d = format!("patina-project-{name}-{}", std::process::id());
        let d = std::env::temp_dir().join(d);
        std::fs::remove_dir_all(&d).ok();
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn count(s: &LocalStore, sql: &str) -> i64 {
        s.with(|c| c.query_row(sql, [], |r| r.get(0))).unwrap()
    }

    const PARTS: &str = "SELECT COUNT(*) FROM detection_part";

    fn holds(s: &LocalStore, p: &String, id: &String, d: &Detections) {
        assert_eq!(
            block_on(s.load_detections(p, id)).unwrap().unwrap(),
            d.encode()
        );
        let read = block_on(s.read_detections(p, id)).unwrap().unwrap();
        assert_eq!(read.encode(), d.encode());
        assert_eq!(read.genes(), d.genes());
    }

    #[test]
    fn a_large_set_is_kept_in_parts_and_a_small_one_as_before() {
        let s = LocalStore::in_memory("p", "me").unwrap();
        let p = s.id().to_owned();
        let id = add(&s, &p);
        let (large, small) = (cells(300), cells(3));
        assert_eq!(large.encoded_len(), large.encode().len());
        block_on(s.write_detections(&p, &id, &large)).unwrap();
        assert_eq!(count(&s, PARTS), large.encode().len().div_ceil(PART) as i64);
        assert!(count(&s, "SELECT MAX(length(data)) FROM detection_part") <= PART as i64);
        holds(&s, &p, &id, &large);
        // A Patina from before the parts says what is wrong.
        let value = value_of(&s.conn.lock().unwrap(), 1).unwrap().unwrap();
        let e = Detections::decode(&value).unwrap_err();
        assert!(e.contains("newer than this app"), "{e}");
        // The same from bytes, as a server gets them.
        block_on(s.save_detections(&p, &id, Some(large.encode()))).unwrap();
        holds(&s, &p, &id, &large);

        // One value, as every Patina keeps it.
        block_on(s.write_detections(&p, &id, &small)).unwrap();
        assert_eq!(count(&s, PARTS), 0);
        let value = value_of(&s.conn.lock().unwrap(), 1).unwrap().unwrap();
        assert_eq!(value, small.encode());
        holds(&s, &p, &id, &small);

        block_on(s.write_detections(&p, &id, &large)).unwrap();
        block_on(s.save_detections(&p, &id, None)).unwrap();
        assert_eq!(
            block_on(s.read_detections(&p, &id))
                .unwrap()
                .map(|d| d.len()),
            None
        );
        assert_eq!(count(&s, PARTS), 0);
    }

    /// The cells of [`cells`] with counts of one gene.
    fn counted(n: usize) -> Detections {
        let mut d = cells(n);
        let ids: Vec<u64> = d.items().iter().map(|d| d.id).collect();
        let names = ids.iter().map(|i| format!("c-{i}")).collect();
        let gene = ["ENSG1", "EPCAM", "Gene Expression"].map(str::to_owned);
        let g = Genes::new(vec![gene], ids, names, |_| [(1, 7)]);
        d.runs.push(serde_json::json!({ "genes": g.fingerprint() }));
        assert!(d.set_genes(Arc::new(g)));
        d
    }

    #[test]
    fn gene_counts_are_kept_beside_the_cells_and_go_with_them() {
        const GENES: &str = "SELECT COUNT(*) FROM gene_set";
        let s = LocalStore::in_memory("p", "me").unwrap();
        let p = s.id().to_owned();
        let id = add(&s, &p);
        let mut d = counted(5);
        block_on(s.write_detections(&p, &id, &d)).unwrap();
        let read = |s: &LocalStore| block_on(s.read_detections(&p, &id)).unwrap().unwrap();
        assert_eq!(read(&s).genes(), d.genes());

        // Once written, they are not written again.
        s.with(|c| c.execute("CREATE TRIGGER once BEFORE INSERT ON gene_set BEGIN SELECT RAISE(FAIL, 'again'); END", []))
            .unwrap();
        d.show_gene(0).unwrap();
        block_on(s.write_detections(&p, &id, &d)).unwrap();
        assert_eq!(read(&s).column_index("Gene: EPCAM"), Some(1));

        // An older Patina that found other cells: the counts are not theirs.
        block_on(s.save_detections(&p, &id, Some(cells(5).encode()))).unwrap();
        assert!(read(&s).genes().is_none());
        block_on(s.write_detections(&p, &id, &cells(5))).unwrap();
        assert_eq!(count(&s, GENES), 0);
        s.with(|c| c.execute("DROP TRIGGER once", [])).unwrap();

        // Out of the project and back.
        block_on(s.write_detections(&p, &id, &d)).unwrap();
        block_on(s.remove_slides(&p, std::slice::from_ref(&id))).unwrap();
        assert_eq!(count(&s, GENES), 0);
        let entry = block_on(s.list_trash(&p)).unwrap().remove(0).id;
        let id = block_on(s.restore(&p, &entry)).unwrap().id;
        holds(&s, &p, &id, &d);

        block_on(s.save_detections(&p, &id, None)).unwrap();
        assert_eq!(count(&s, GENES), 0);
    }

    /// An older Patina writes `detection_set` alone.
    #[test]
    fn a_set_an_older_patina_saved_over_parts_is_the_one_read() {
        let s = LocalStore::in_memory("p", "me").unwrap();
        let p = s.id().to_owned();
        let id = add(&s, &p);
        block_on(s.write_detections(&p, &id, &cells(300))).unwrap();
        let theirs = cells(5);
        s.with(|c| c.execute("UPDATE detection_set SET data = ?1", [theirs.encode()]))
            .unwrap();
        holds(&s, &p, &id, &theirs);
    }

    #[test]
    fn a_missing_part_is_an_error() {
        let s = LocalStore::in_memory("p", "me").unwrap();
        let p = s.id().to_owned();
        let id = add(&s, &p);
        block_on(s.write_detections(&p, &id, &cells(300))).unwrap();
        s.with(|c| c.execute("DELETE FROM detection_part WHERE part = 4", []))
            .unwrap();
        assert!(block_on(s.load_detections(&p, &id)).is_err());
        assert!(block_on(s.read_detections(&p, &id)).is_err());
    }

    #[test]
    fn parts_go_to_the_trash_and_to_other_files_with_their_slide() {
        let dir = folder("parts");
        let file = dir.join("p.patina");
        let s = LocalStore::create(&file, "p", "me").unwrap();
        let p = s.id().to_owned();
        let id = add(&s, &p);
        let d = counted(300);
        let restore = |s: &LocalStore| {
            let e = block_on(s.list_trash(&p)).unwrap().remove(0);
            block_on(s.restore(&p, &e.id)).unwrap().id
        };
        block_on(s.write_detections(&p, &id, &d)).unwrap();
        block_on(s.remove_slides(&p, std::slice::from_ref(&id))).unwrap();
        assert_eq!(count(&s, PARTS), 0);
        let id = restore(&s);
        holds(&s, &p, &id, &d);

        // To another file, in use and in the trash.
        let there = LocalStore::library_in_memory("you").unwrap();
        there.import_file(&file, true).unwrap();
        let slides = block_on(there.query_slides(&p, &Default::default())).unwrap();
        holds(&there, &p, &slides[0].id, &d);
        block_on(s.remove_slides(&p, std::slice::from_ref(&id))).unwrap();
        let there = LocalStore::library_in_memory("you").unwrap();
        there.import_file(&file, true).unwrap();
        let id = restore(&there);
        holds(&there, &p, &id, &d);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn a_file_from_before_the_parts_opens_with_its_detections() {
        let dir = folder("before-parts");
        let file = dir.join("p.patina");
        let s = LocalStore::create(&file, "p", "me").unwrap();
        let p = s.id().to_owned();
        let id = add(&s, &p);
        // Longer than a part, whole, as it was then.
        let d = cells(300);
        block_on(s.write_detections(&p, &id, &cells(1))).unwrap();
        s.with(|c| {
            c.execute("UPDATE detection_set SET data = ?1", [d.encode()])?;
            c.execute_batch("DROP TABLE detection_part")
        })
        .unwrap();
        drop(s);
        let s = LocalStore::open(&file, "me").unwrap();
        holds(&s, &p, &id, &d);
        block_on(s.write_detections(&p, &id, &d)).unwrap();
        assert!(count(&s, PARTS) > 0);
        holds(&s, &p, &id, &d);
        std::fs::remove_dir_all(dir).ok();
    }

    const GENE_PARTS: &str = "SELECT COUNT(*) FROM gene_part";

    /// Cells with enough gene counts to exceed [`WHOLE`] in tests.
    fn many_genes(n: usize, n_genes: usize) -> Detections {
        let mut d = cells(n);
        let ids: Vec<u64> = d.items().iter().map(|d| d.id).collect();
        let names: Vec<String> = ids.iter().map(|i| format!("cell-{i:05}")).collect();
        let features: Vec<[String; 3]> = (0..n_genes)
            .map(|g| {
                [
                    format!("ENSG{g:06}"),
                    format!("GENE{g}"),
                    "Gene Expression".to_owned(),
                ]
            })
            .collect();
        let g = Genes::new(features, ids, names, |f| {
            (0..n as u32)
                .filter(move |&r| (r as usize + f).is_multiple_of(3))
                .map(move |r| (r, (r % 9) + 1))
        });
        assert!(g.encoded_len() > WHOLE);
        d.runs.push(serde_json::json!({ "genes": g.fingerprint() }));
        assert!(d.set_genes(Arc::new(g)));
        d
    }

    #[test]
    fn large_gene_counts_are_kept_in_parts_and_survive_trash_and_copy() {
        let dir = folder("gene-parts");
        let file = dir.join("p.patina");
        let s = LocalStore::create(&file, "p", "me").unwrap();
        let p = s.id().to_owned();
        let id = add(&s, &p);
        let mut large = many_genes(80, 40);
        let expected_parts = large.genes().unwrap().encoded_len().div_ceil(PART) as i64;
        block_on(s.write_detections(&p, &id, &large)).unwrap();
        assert_eq!(count(&s, GENE_PARTS), expected_parts);
        assert!(count(&s, "SELECT MAX(length(data)) FROM gene_part") <= PART as i64);
        holds(&s, &p, &id, &large);

        // An older Patina reading gene_set directly sees a newer version.
        let value: Vec<u8> = s
            .with(|c| {
                c.query_row("SELECT data FROM gene_set WHERE slide_id = 1", [], |r| {
                    r.get(0)
                })
            })
            .unwrap();
        let err = Genes::decode(&value).unwrap_err();
        assert!(err.contains("newer than this app"), "{err}");

        // Re-saving after showing a gene does not rewrite unchanged gene counts.
        s.with(|c| {
            c.execute(
                "CREATE TRIGGER genes_once BEFORE INSERT ON gene_part BEGIN SELECT RAISE(FAIL, 'again'); END",
                [],
            )
        })
        .unwrap();
        large.show_gene(0).unwrap();
        block_on(s.write_detections(&p, &id, &large)).unwrap();
        s.with(|c| c.execute("DROP TRIGGER genes_once", []))
            .unwrap();

        // Trash and restore keep every gene part.
        let restore = |s: &LocalStore| {
            let e = block_on(s.list_trash(&p)).unwrap().remove(0);
            block_on(s.restore(&p, &e.id)).unwrap().id
        };
        block_on(s.remove_slides(&p, std::slice::from_ref(&id))).unwrap();
        assert_eq!(count(&s, GENE_PARTS), 0);
        let id = restore(&s);
        assert_eq!(count(&s, GENE_PARTS), expected_parts);
        holds(&s, &p, &id, &large);

        // Copy to another file, both live and from trash.
        let there = LocalStore::library_in_memory("you").unwrap();
        there.import_file(&file, true).unwrap();
        let slides = block_on(there.query_slides(&p, &Default::default())).unwrap();
        assert_eq!(count(&there, GENE_PARTS), expected_parts);
        holds(&there, &p, &slides[0].id, &large);

        block_on(s.remove_slides(&p, std::slice::from_ref(&id))).unwrap();
        let there = LocalStore::library_in_memory("you").unwrap();
        there.import_file(&file, true).unwrap();
        let id = restore(&there);
        assert_eq!(count(&there, GENE_PARTS), expected_parts);
        holds(&there, &p, &id, &large);

        // Replacing with small gene counts drops old gene_part rows.
        let small = counted(5);
        block_on(there.write_detections(&p, &id, &small)).unwrap();
        assert_eq!(count(&there, GENE_PARTS), 0);
        holds(&there, &p, &id, &small);

        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn old_file_without_gene_part_opens_and_missing_part_keeps_cells() {
        let dir = folder("before-gene-parts");
        let file = dir.join("p.patina");
        let s = LocalStore::create(&file, "p", "me").unwrap();
        let p = s.id().to_owned();
        let id = add(&s, &p);
        let d = many_genes(80, 40);
        let g = d.genes().unwrap();
        block_on(s.write_detections(&p, &id, &cells(80))).unwrap();
        // Simulate a project saved before gene_part existed: whole blob > WHOLE.
        s.with(|c| {
            c.execute("UPDATE detection_set SET data = ?1", [d.encode()])?;
            c.execute("DELETE FROM detection_part", [])?;
            c.execute(
                "INSERT INTO gene_set (slide_id, fingerprint, data) VALUES (1, ?1, ?2)",
                params![g.fingerprint(), g.encode()],
            )?;
            c.execute_batch("DROP TABLE gene_part")
        })
        .unwrap();
        drop(s);

        let s = LocalStore::open(&file, "me").unwrap();
        holds(&s, &p, &id, &d);

        // Force a fresh gene write and verify it moves into gene_part.
        s.with(|c| c.execute("DELETE FROM gene_set", [])).unwrap();
        block_on(s.write_detections(&p, &id, &d)).unwrap();
        assert!(count(&s, GENE_PARTS) > 0);
        holds(&s, &p, &id, &d);

        // If a gene_part is missing, the cells still open without gene counts.
        s.with(|c| c.execute("DELETE FROM gene_part WHERE part = 1", []))
            .unwrap();
        let read = block_on(s.read_detections(&p, &id)).unwrap().unwrap();
        assert_eq!(read.len(), d.len());
        assert!(read.genes().is_none());

        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn failed_gene_part_write_reports_which_part_failed_and_keeps_cells() {
        let s = LocalStore::in_memory("p", "me").unwrap();
        let p = s.id().to_owned();
        let id = add(&s, &p);
        let d = many_genes(80, 40);
        s.with(|c| {
            c.execute(
                "CREATE TRIGGER fail_part2 BEFORE INSERT ON gene_part
                 WHEN NEW.part = 2
                 BEGIN SELECT RAISE(ABORT, 'simulated disk full'); END",
                [],
            )
        })
        .unwrap();
        let err = block_on(s.write_detections(&p, &id, &d))
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("gene counts (cell outlines were saved)"),
            "{err}"
        );
        assert!(err.contains("part 2"), "{err}");
        // Cell outlines were saved even though gene counts rolled back.
        let read = block_on(s.read_detections(&p, &id)).unwrap().unwrap();
        assert_eq!(read.len(), d.len());
        assert!(read.genes().is_none());
    }
}
