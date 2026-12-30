//! The DICOM archive: each file where the large pieces go, and what searches
//! need to know in documents.
//!
//! A study is one document with its series and their counts, and each
//! instance is one that names its file. Storing or deleting an instance
//! changes its study's document too, so the counts are right and a study is
//! there exactly as long as it has instances, whichever copies of the server
//! change it at once.

use patina_core::{PatinaError, Result as CoreResult};
use patina_dicom_store::{
    DicomStore, Error, Instance, Outcome, Parsed, Result, SeriesRow, Stored, StudyRow, read,
};
use serde::{Deserialize, Serialize};

use super::{Docs, Query, Row, Tx, key, steady, whole};
use crate::sync::wait;

/// Instances deleted in one commit.
const DELETE_AT_ONCE: usize = 200;

/// What was read last is kept at hand, up to this much, because a file with
/// many frames is asked for frame by frame.
const AT_HAND_BYTES: u64 = 128 << 20;

#[derive(Serialize, Deserialize)]
struct StudyDoc {
    /// Its counts and modalities are not kept up to date here.
    study: StudyRow,
    /// Each with its count of instances, which is never 0.
    series: Vec<SeriesRow>,
}

impl Row for StudyDoc {
    const KIND: &'static str = "dicom_archive";

    fn key(&self) -> String {
        key(&[&self.study.study_instance_uid])
    }
}

impl StudyDoc {
    fn row(&self) -> StudyRow {
        let mut modalities: Vec<String> = self.series.iter().map(|s| s.modality.clone()).collect();
        modalities.retain(|m| !m.is_empty());
        modalities.sort_unstable();
        modalities.dedup();
        StudyRow {
            modalities,
            series: self.series.len() as i64,
            instances: self.series.iter().map(|s| s.instances).sum(),
            ..self.study.clone()
        }
    }

    /// One more instance (or with `more` 0, the same number) of a series, and
    /// what its file says of the series and the study. `replaced` is what the
    /// older copy of the file said.
    fn add(&mut self, p: &Parsed, more: i64, replaced: Option<&Parsed>) {
        let was = replaced.map(|r| &r.study);
        self.study = p.study.clone().joined(&self.study, was);
        let uid = &p.series.series_instance_uid;
        let at = self
            .series
            .iter()
            .position(|s| s.series_instance_uid == *uid);
        let at = at.unwrap_or_else(|| {
            self.series.push(p.series.clone());
            self.series.len() - 1
        });
        let instances = self.series[at].instances + more;
        self.series[at] = SeriesRow {
            instances,
            ..(p.series.clone()).joined(&self.series[at], replaced.map(|r| &r.series))
        };
    }

    fn remove(&mut self, series: &str) {
        for s in &mut self.series {
            if s.series_instance_uid == series {
                s.instances -= 1;
            }
        }
        self.series.retain(|s| s.instances > 0);
    }

    /// Keep it, or let it go with its last instance.
    fn save(&self, t: &mut Tx<'_>) -> CoreResult<()> {
        if self.series.is_empty() {
            t.delete::<Self>(&self.key());
            return Ok(());
        }
        t.put(self)
    }
}

#[derive(Serialize, Deserialize)]
struct InstanceDoc {
    /// As in `instance`, to find it by.
    study: String,
    series: String,
    instance: Instance,
    file: String,
}

impl Row for InstanceDoc {
    const KIND: &'static str = "dicom_instance";

    fn key(&self) -> String {
        key(&[&self.instance.sop_instance_uid])
    }
}

/// The archive of every server on a database.
pub struct Archive {
    docs: Docs,
    /// Files by name; a name always means the same bytes.
    at_hand: moka::sync::Cache<String, std::sync::Arc<Vec<u8>>>,
}

fn failed(e: PatinaError) -> Error {
    Error::Elsewhere(e.to_string())
}

fn unknown(what: &str, uid: &str) -> Error {
    Error::NotFound(format!("{what} {uid}"))
}

impl Archive {
    pub fn new(docs: Docs) -> Self {
        Self {
            docs,
            at_hand: moka::sync::Cache::builder()
                .weigher(|_, b: &std::sync::Arc<Vec<u8>>| b.len().try_into().unwrap_or(u32::MAX))
                .max_capacity(AT_HAND_BYTES)
                .build(),
        }
    }

    async fn keep(&self, p: &Parsed, bytes: &[u8]) -> CoreResult<Outcome> {
        let i = &p.instance;
        let id = key(&[&i.sop_instance_uid]);
        whole!(self.docs, |t| {
            let was: Option<InstanceDoc> = t.get(&id).await?;
            if was.as_ref().is_some_and(|w| w.instance.sha256 == i.sha256) {
                return Ok(Outcome::Unchanged);
            }
            let new = InstanceDoc {
                study: i.study_instance_uid.clone(),
                series: i.series_instance_uid.clone(),
                instance: i.clone(),
                file: t.file("dicom", bytes).await?,
            };
            let mut more = 1;
            let mut replaced = None;
            if let Some(w) = &was {
                let old = self.docs.read_file(&w.file).await.ok();
                replaced = old.and_then(|b| read(&b).ok());
                t.drop_file(w.file.clone());
                if (&w.study, &w.series) == (&new.study, &new.series) {
                    more = 0;
                } else if let Some(mut old) = t.get::<StudyDoc>(&key(&[&w.study])).await? {
                    // It moved to another series.
                    old.remove(&w.series);
                    old.save(&mut t)?;
                }
            }
            let study: Option<StudyDoc> = t.get(&key(&[&new.study])).await?;
            let mut study = study.unwrap_or_else(|| StudyDoc {
                study: p.study.clone(),
                series: Vec::new(),
            });
            study.add(p, more, replaced.as_ref());
            study.save(&mut t)?;
            t.put(&new)?;
            Ok(match was {
                Some(_) => Outcome::Replaced,
                None => Outcome::Stored,
            })
        })
    }

    /// Delete the instances of `study` that `which` finds. Returns how many.
    async fn delete(&self, study: &str, which: Query) -> CoreResult<u64> {
        let mut gone = 0;
        loop {
            let some: usize = whole!(self.docs, |t| {
                // Read first: whoever stores into the study changes it.
                let Some(mut doc) = t.get::<StudyDoc>(&key(&[study])).await? else {
                    return Ok(0);
                };
                let some: Vec<InstanceDoc> = t.find(which.clone().limit(DELETE_AT_ONCE)).await?;
                for i in &some {
                    doc.remove(&i.series);
                    t.delete::<InstanceDoc>(&i.key());
                    t.drop_file(i.file.clone());
                }
                if !some.is_empty() {
                    doc.save(&mut t)?;
                }
                Ok(some.len())
            })?;
            gone += some as u64;
            if some < DELETE_AT_ONCE {
                return Ok(gone);
            }
        }
    }

    fn instance_doc(&self, sop: &str) -> Result<InstanceDoc> {
        let found = wait(self.docs.get::<InstanceDoc>(&key(&[sop]))).map_err(failed)?;
        found.ok_or_else(|| unknown("instance", sop))
    }

    fn study_doc(&self, study: &str) -> Result<StudyDoc> {
        let found = wait(self.docs.get::<StudyDoc>(&key(&[study]))).map_err(failed)?;
        found.ok_or_else(|| unknown("study", study))
    }
}

/// An error for what was not there to delete.
fn some_gone(n: u64, uid: &str) -> Result<u64> {
    if n == 0 {
        return Err(Error::NotFound(uid.to_owned()));
    }
    Ok(n)
}

impl DicomStore for Archive {
    fn store(&self, bytes: &[u8]) -> Result<Stored> {
        let p = read(bytes)?;
        let outcome = wait(self.keep(&p, bytes)).map_err(failed)?;
        Ok(Stored {
            outcome,
            instance: p.instance,
        })
    }

    fn retrieve(&self, sop: &str) -> Result<Vec<u8>> {
        let found = wait(async {
            steady!({
                let Some(i) = self.docs.get::<InstanceDoc>(&key(&[sop])).await? else {
                    return Ok(None);
                };
                if let Some(b) = self.at_hand.get(&i.file) {
                    return Ok(Some(b));
                }
                let b = std::sync::Arc::new(self.docs.read_file(&i.file).await?);
                self.at_hand.insert(i.file, b.clone());
                Ok(Some(b))
            })
        });
        let bytes = found.map_err(failed)?;
        let bytes = bytes.ok_or_else(|| unknown("instance", sop))?;
        Ok(std::sync::Arc::unwrap_or_clone(bytes))
    }

    fn studies(&self) -> Result<Vec<StudyRow>> {
        let all: Vec<StudyDoc> = wait(self.docs.find(Query::all())).map_err(failed)?;
        let mut rows: Vec<StudyRow> = all.iter().map(StudyDoc::row).collect();
        rows.sort_by(|a, b| {
            let by = |s: &StudyRow| {
                let uid = s.study_instance_uid.clone();
                (s.study_date.clone(), s.study_time.clone(), uid)
            };
            by(a).cmp(&by(b))
        });
        Ok(rows)
    }

    fn study(&self, study: &str) -> Result<StudyRow> {
        Ok(self.study_doc(study)?.row())
    }

    fn series(&self, study: &str) -> Result<Vec<SeriesRow>> {
        let mut rows = self.study_doc(study)?.series;
        rows.sort_by(|a, b| {
            let uids = (&a.series_instance_uid, &b.series_instance_uid);
            (a.series_number.cmp(&b.series_number)).then_with(|| uids.0.cmp(uids.1))
        });
        Ok(rows)
    }

    fn instances(&self, series: &str) -> Result<Vec<Instance>> {
        let q = Query::of("series", series);
        let found: Vec<InstanceDoc> = wait(self.docs.find(q)).map_err(failed)?;
        if found.is_empty() {
            return Err(unknown("series", series));
        }
        let mut rows: Vec<Instance> = found.into_iter().map(|i| i.instance).collect();
        rows.sort_by(|a, b| {
            let uids = (&a.sop_instance_uid, &b.sop_instance_uid);
            (a.instance_number.cmp(&b.instance_number)).then_with(|| uids.0.cmp(uids.1))
        });
        Ok(rows)
    }

    fn instance(&self, sop: &str) -> Result<Instance> {
        Ok(self.instance_doc(sop)?.instance)
    }

    fn delete_study(&self, study: &str) -> Result<u64> {
        let n = wait(self.delete(study, Query::of("study", study))).map_err(failed)?;
        some_gone(n, study)
    }

    fn delete_series(&self, series: &str) -> Result<u64> {
        let Some(one) = self.instances(series)?.pop() else {
            return some_gone(0, series);
        };
        let which = Query::of("series", series);
        let n = wait(self.delete(&one.study_instance_uid, which)).map_err(failed)?;
        some_gone(n, series)
    }

    fn delete_instance(&self, sop: &str) -> Result<u64> {
        let n = wait(async {
            whole!(self.docs, |t| {
                let Some(i) = t.get::<InstanceDoc>(&key(&[sop])).await? else {
                    return Ok(0);
                };
                if let Some(mut study) = t.get::<StudyDoc>(&key(&[&i.study])).await? {
                    study.remove(&i.series);
                    study.save(&mut t)?;
                }
                t.delete::<InstanceDoc>(&i.key());
                t.drop_file(i.file);
                Ok(1)
            })
        });
        some_gone(n.map_err(failed)?, sop)
    }
}
