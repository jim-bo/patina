//! Measuring outlined structures on the CT series of a project's DICOM
//! archive: size, shape, attenuation and texture (`patina-radiomics`), as a job
//! for each series. Any outline stored with the scan can be measured, drawn
//! by a person or a model. The numbers go into the project's patient data,
//! one table for each structure with a row for each series, where they can be
//! compared with everything else that is known about the patients.

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::extract::{Path as UrlPath, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use patina_core::analysis::CANCELLED;
use patina_core::clinical::{self, Origin, Row, Table};
use patina_core::{Action, Progress};
use patina_dicom_store::DicomStore;
use patina_radiology::seg::{self, Placed, Structure};
use patina_radiology::{Measured, Published, Series, SeriesSource, decode_pixels};
use patina_radiomics::{Settings, unit_on_ct};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::anatomy::{Archive, Started, Stored, allowed, find, series_of, under_way};
use crate::db::User;
use crate::dicomweb::{blocking_api, held};
use crate::error::{ApiError, ApiResult, ErrorBody};
use crate::jobs::{Job, JobSpec, Work};
use crate::server::{Caller, Handle, Server, St, p_id};
use crate::sync::wait;

pub(crate) const KIND: &str = "features";

/// Structures measured by one request at most: each reads its slices again.
const MOST: usize = 20;

/// The columns in front of the features.
const SCAN: &str = "Scan";
const SERIES: &str = "Series";
const DRAWN: &str = "Outlined by";
const CHECKED: &str = "Outline checked by a person";
const SKIPPED: &str = "Slices the outline leaves out";
/// In [`CHECKED`]: a person accepted the outline in a workflow.
const YES: &str = "yes";
const FIRST: [&str; 5] = [SCAN, SERIES, DRAWN, CHECKED, SKIPPED];

/// One file of outlines on a series.
struct Outlines {
    sop: String,
    title: String,
    placed: Placed,
}

/// Every file of outlines in `study` that fits `scan`.
fn outlines_on(
    archive: &dyn DicomStore,
    study: &str,
    scan: &Series,
) -> Result<Vec<Outlines>, String> {
    let mut out = Vec::new();
    for s in archive.series(study).map_err(|e| e.to_string())? {
        if s.modality != "SEG" && s.modality != "RTSTRUCT" {
            continue;
        }
        let files = archive.instances(&s.series_instance_uid);
        for i in files.map_err(|e| e.to_string())? {
            let bytes = archive.retrieve(&i.sop_instance_uid);
            let bytes = bytes.map_err(|e| e.to_string())?;
            let read = match Published::read(&bytes) {
                Ok(p) if p.series() == scan.series_instance_uid => p.place(scan),
                Ok(_) => continue,
                Err(e) => Err(e),
            };
            match read {
                Ok(placed) => out.push(Outlines {
                    sop: i.sop_instance_uid,
                    title: s.series_description.clone(),
                    placed,
                }),
                Err(e) => log::warn!("outlines {}: {e}", i.sop_instance_uid),
            }
        }
    }
    Ok(out)
}

/// The structure of `o` called `name`, by the name that tells it from others
/// in the file.
fn named(o: &Outlines, name: &str) -> Result<Option<Structure>, String> {
    let all = o.placed.structures();
    Ok(seg::named(all, name)?.map(|i| Structure {
        name: seg::told_apart(all).swap_remove(i),
        ..all[i].clone()
    }))
}

/// Which outlines to take: a file's SOP Instance UID, those of Patina's
/// model, or the only ones that have the structure.
fn choose<'a>(
    all: &'a [Outlines],
    which: Option<&str>,
    name: &str,
) -> Result<(&'a Outlines, Structure), String> {
    let fits = |o: &Outlines| match which {
        Some("patina") => o.placed.by_patina(),
        Some(sop) => o.sop == sop,
        None => true,
    };
    let mut have = Vec::new();
    for o in all.iter().filter(|o| fits(o)) {
        have.extend(named(o, name)?.map(|s| (o, s)));
    }
    let more = have.len().saturating_sub(1);
    let mut have = have.into_iter();
    let first = have
        .next()
        .ok_or_else(|| format!("{name} is not outlined on this scan"))?;
    if more > 0 {
        return Err(format!(
            "{name} is outlined in {} files on this scan: say which one to measure",
            more + 1
        ));
    }
    Ok(first)
}

/// The table a structure's features go in.
fn table_of(structure: &str, settings: &str) -> (String, String) {
    let words: Vec<String> = structure
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect();
    let id = format!("features-{settings}-{}", words.join("-"));
    let name = match settings {
        "lung-ct" => format!("{structure} on CT: features with filters"),
        _ => format!("{structure} on CT: features"),
    };
    (id, name)
}

/// Put one series' numbers into the table, in place of its earlier ones.
fn add(old: Option<Table>, new: Table, series: &str) -> Table {
    // Another version may measure other features: its rows don't mix.
    let same = old.filter(|t| t.headers == new.headers);
    let at = FIRST.iter().position(|c| *c == SERIES).unwrap_or(1);
    let mut rows = same.map_or(Vec::new(), |t| t.rows);
    rows.retain(|r| r.values[at] != series);
    let mut t = new;
    rows.append(&mut t.rows);
    rows.sort_by(|a, b| (&a.patient, &a.values).cmp(&(&b.patient, &b.values)));
    t.rows = rows;
    t
}

/// A table with the one row that was measured.
fn row(
    patient: &str,
    study: &str,
    series: &str,
    settings: &str,
    s: &Structure,
    (checked, m): (&str, &Measured),
) -> Table {
    let (id, name) = table_of(&s.name, settings);
    let headers = FIRST.iter().map(|c| (*c).to_owned());
    let mut values = vec![
        format!("study:{study}"),
        series.to_owned(),
        s.drawn_by(),
        checked.to_owned(),
        m.slices_skipped.to_string(),
    ];
    let number = |v: f64| match v.is_finite() {
        true => format!("{v}"),
        false => String::new(),
    };
    values.extend(m.features.iter().map(|f| number(f.1)));
    let units: BTreeMap<String, String> = m
        .features
        .iter()
        .map(|f| (f.0.clone(), unit_on_ct(&f.0).unwrap_or_default().to_owned()))
        .collect();
    Table {
        id,
        name,
        origin: Origin {
            from: "Measured by Patina on the project's scans".into(),
            ..Origin::default()
        },
        headers: headers
            .chain(m.features.iter().map(|f| f.0.clone()))
            .collect(),
        rows: vec![Row {
            patient: patient.to_owned(),
            sample: String::new(),
            values,
        }],
        measured: Some(clinical::Measured {
            by: "Patina".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            scan_column: SCAN.into(),
            outlines_column: DRAWN.into(),
            groups: None,
            counted: None,
            checked_column: CHECKED.into(),
            units,
        }),
        ..Table::default()
    }
}

/// What a job measures.
#[derive(Clone)]
pub(crate) struct Task {
    pub study: String,
    pub series: String,
    pub structures: Vec<String>,
    pub outlines: Option<String>,
    pub settings: String,
    /// The step of a workflow it does, on outlines a person accepted there.
    pub step: Option<ForStep>,
}

/// The workflow step a job does, and the digest of what it does it from.
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct ForStep {
    pub workflow: String,
    pub step: String,
    pub inputs: String,
}

impl Task {
    fn json(&self) -> Value {
        json!({ "study": self.study, "series": self.series, "structures": self.structures,
            "outlines": self.outlines, "settings": self.settings, "step": self.step })
    }

    fn read(v: &Value) -> Option<Self> {
        let text = |k: &str| v[k].as_str().map(str::to_owned);
        Some(Self {
            study: text("study")?,
            series: text("series")?,
            structures: serde_json::from_value(v["structures"].clone()).ok()?,
            outlines: text("outlines"),
            settings: text("settings")?,
            step: serde_json::from_value(v["step"].clone()).ok()?,
        })
    }
}

impl Server {
    pub(crate) fn features_again(self: &Arc<Self>, job: &Job) -> Option<Work> {
        let spec = &job.spec;
        let task = spec.task.as_ref().filter(|_| spec.kind == KIND)?;
        let user = wait(self.db.user_by_login(&spec.user)).ok()?;
        let task = Task::read(task)?;
        Some(work(self.clone(), user, spec.project.clone()?, task))
    }
}

/// Measure the structures of one series and keep the numbers.
fn work(st: Arc<Server>, user: User, p: String, task: Task) -> Work {
    Box::new(move |pr: &Progress| {
        pr.set_message("Reading the scan and its outlines");
        let archive = st.archive().map_err(|e| e.message)?;
        let settings = Settings::named(&task.settings).ok_or("these settings are not known")?;
        let on: Stored = find(&archive, &task.study, &task.series)?;
        let patient = archive.study(&task.study).map_err(|e| e.to_string())?;
        let patient = patient.patient_id.trim().to_owned();
        if patient.is_empty() {
            return Err(
                "the scan has no Patient ID, so its numbers can't join the patients".into(),
            );
        }
        let scan = on.read()?;
        let all = outlines_on(archive.as_ref(), &task.study, &scan)?;
        pr.set_total(task.structures.len());
        let (mut tables, mut failed) = (Vec::new(), Vec::new());
        for name in &task.structures {
            if pr.cancelled() {
                return Err(CANCELLED.into());
            }
            pr.set_message(format!("Measuring {name}"));
            let one = choose(&all, task.outlines.as_deref(), name).and_then(|(o, s)| {
                let m = o.placed.measure(&scan, s.number, &settings, |k| {
                    if pr.cancelled() {
                        return Err(patina_radiology::Error::Unsupported(CANCELLED.into()));
                    }
                    decode_pixels(&scan, k, wait(on.pixels(&scan, k))?)
                });
                let m = m.map_err(|e| e.to_string())?;
                let checked = match (&task.step, o.placed.by_patina()) {
                    (Some(_), _) => YES,
                    (None, true) => "no",
                    (None, false) => "not stated",
                };
                Ok(row(
                    &patient,
                    &task.study,
                    &task.series,
                    &task.settings,
                    &s,
                    (checked, &m),
                ))
            });
            match one {
                Ok(t) => tables.push(t),
                Err(why) => failed.push(json!({ "structure": name, "why": why })),
            }
            pr.step();
        }
        if pr.cancelled() {
            return Err(CANCELLED.into());
        }
        if tables.is_empty() {
            let why = failed.iter().filter_map(|f| f["why"].as_str());
            return Err(why.collect::<Vec<_>>().join("; "));
        }
        pr.set_message("Storing the numbers");
        let made: Vec<Value> = tables
            .iter()
            .map(|t| json!({ "table": t.id, "name": t.name }))
            .collect();
        // Checks the right to again: they may have lost it while it ran.
        // It reads the archive off this thread, for which a runtime has to be
        // around: a job's thread has none.
        let _runtime = crate::sync::runtime().enter();
        wait(st.keep_features(&user, &p, tables, &task)).map_err(|e| e.message)?;
        Ok(json!({
            "study": task.study,
            "series": task.series,
            "patient": patient,
            "tables": made,
            "failed": failed,
        }))
    })
}

impl Server {
    /// Put the rows of one series into the project's tables. The project is
    /// held, so that two scans measured at once both end up in them.
    async fn keep_features(
        &self,
        user: &User,
        p: &str,
        tables: Vec<Table>,
        task: &Task,
    ) -> ApiResult<()> {
        let (h, _g, _) = self.writable(user, p, Action::Organise).await?;
        let series = task.series.as_str();
        // The person may have changed their mind while it ran.
        let mut run = match &task.step {
            Some(s) => Some(crate::scan_runs::still_accepted(self, p, task, s).await?),
            None => None,
        };
        let ids: Vec<String> = tables.iter().map(|t| t.id.clone()).collect();
        let mut had = h.store.list_clinical(&p_id(&h)).await?;
        for new in tables {
            let at = had.iter().position(|t| t.id == new.id);
            let t = add(at.map(|i| had.swap_remove(i)), new, series);
            let stored = h.store.save_clinical(&p_id(&h), &t).await?;
            let detail = json!({ "rows": stored.rows.len(), "series": series });
            self.audit(user, "clinical_save", Some(p), Some(&stored.id), detail)
                .await;
        }
        if let (Some(w), Some(s)) = (&mut run, &task.step) {
            crate::scan_runs::measured(w, task, s, &user.login, &ids);
            self.db.save_workflow(w).await?;
        }
        Ok(())
    }

    /// Take the numbers of one series out of the tables, where they were
    /// measured on outlines a person had accepted. The caller holds the
    /// project.
    pub(crate) async fn drop_features(
        &self,
        user: &User,
        h: &Handle,
        tables: &[String],
        series: &str,
    ) -> ApiResult<()> {
        let at = |c: &str| FIRST.iter().position(|x| *x == c).unwrap_or(0);
        let (on, checked) = (at(SERIES), at(CHECKED));
        for mut t in h.store.list_clinical(&p_id(h)).await? {
            if !tables.contains(&t.id) || t.measured.is_none() {
                continue;
            }
            let had = t.rows.len();
            t.rows
                .retain(|r| r.values[on] != series || r.values[checked] != YES);
            if t.rows.len() == had {
                continue;
            }
            if t.rows.is_empty() {
                h.store.delete_clinical(&p_id(h), &t.id).await?;
            } else {
                h.store.save_clinical(&p_id(h), &t).await?;
            }
            let detail = json!({ "rows": t.rows.len(), "left_out": series });
            self.audit(user, "clinical_save", Some(&p_id(h)), Some(&t.id), detail)
                .await;
        }
        Ok(())
    }
}

/// Start the job that measures one series.
pub(crate) async fn submit(
    st: &Arc<Server>,
    user: &User,
    p: &str,
    name: &str,
    task: Task,
) -> Arc<Job> {
    let label = match name {
        "" => "Measure features".to_owned(),
        d => format!("Measure features: {d}"),
    };
    let spec = JobSpec {
        kind: KIND.into(),
        user: user.login.clone(),
        project: Some(p.to_owned()),
        label,
        task: Some(task.json()),
        ..JobSpec::default()
    };
    let mut detail = task.json();
    let study = task.study.clone();
    let job = st
        .jobs
        .submit(spec, work(st.clone(), user.clone(), p.to_owned(), task));
    detail["kind"] = KIND.into();
    detail["job"] = job.id.clone().into();
    st.audit(user, "analysis_start", Some(p), Some(&study), detail)
        .await;
    job
}

/// The structures named, without blanks and repeats.
pub(crate) fn names<'a>(all: impl Iterator<Item = &'a str>) -> ApiResult<Vec<String>> {
    let mut out: Vec<String> = Vec::new();
    for s in all.map(str::trim) {
        if !s.is_empty() && !out.iter().any(|had| had.eq_ignore_ascii_case(s)) {
            out.push(s.to_owned());
        }
    }
    if out.is_empty() || out.len() > MOST {
        return Err(ApiError::bad(format!("Name 1 to {MOST} structures")));
    }
    Ok(out)
}

/// Which structures to measure, where, and how.
#[derive(Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
#[schema(as = MeasureAsk)]
pub(crate) struct Ask {
    /// Study Instance UID. Without it, every study of the project.
    study: Option<String>,
    /// Series Instance UID of the CT, with its study. Without it, every CT
    /// series on which one of the structures is outlined.
    series: Option<String>,
    /// The structures by the names the outlines give them, 20 at most.
    structures: Vec<String>,
    /// Which outlines, where a structure is in several files: the SOP
    /// Instance UID of a file, or `patina` for those Patina's model drew.
    outlines: Option<String>,
    /// `ct` for any structure (the default), or `lung-ct`: with the filters
    /// of a published lung tumour study.
    settings: Option<String>,
}

#[utoipa::path(
    post,
    path = "/api/v1/projects/{p}/features",
    tag = "dicom",
    summary = "Measure outlined structures on CT series: size, shape, attenuation and texture",
    description = "One background job for each series. Works on any outline stored with the scan as a DICOM Segmentation or RT Structure Set. The numbers go into the project's patient data, a table for each structure with a row for each series, and replace earlier ones of the same series.",
    params(("p" = String, Path, description = "Project id")),
    request_body = Ask,
    responses((status = 200, body = Started), (status = 400, description = "What is asked can't be measured, and why", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody), (status = 409, description = "It is being measured already", body = ErrorBody))
)]
pub(crate) async fn start(
    State(st): St,
    c: Caller,
    UrlPath(p): UrlPath<String>,
    Json(ask): Json<Ask>,
) -> ApiResult<Json<Started>> {
    allowed(&st, &c)?;
    let (_, access, _) = st.visible(&c.user, &p).await?;
    access
        .check(Action::Organise)
        .map_err(ApiError::forbidden)?;
    let structures = names(ask.structures.iter().map(String::as_str))?;
    let settings = ask.settings.clone().unwrap_or_else(|| "ct".into());
    if Settings::named(&settings).is_none() {
        let known: Vec<&str> = patina_radiomics::NAMED.iter().map(|n| n.0).collect();
        return Err(ApiError::bad(format!(
            "The settings are {}, not {settings}",
            known.join(" or ")
        )));
    }
    let studies = match &ask.study {
        Some(s) => {
            held(&st, &c, &p, s).await?;
            vec![s.clone()]
        }
        None if ask.series.is_some() => {
            return Err(ApiError::bad("say which study the series is in"));
        }
        None => st.db.dicom_studies(&p).await?,
    };
    let busy = under_way(&st, KIND).await;
    let is_busy = |uid: &str| busy.iter().any(|j| series_of(j) == Some(uid));
    if ask.series.as_deref().is_some_and(is_busy) {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "This series is being measured already",
        ));
    }
    let archive = st.archive()?;
    let (names, which, only) = (structures.clone(), ask.outlines.clone(), ask.series.clone());
    let (chosen, mut left_out) = blocking_api(move || {
        let (mut out, mut left) = (Vec::new(), 0);
        for study in studies {
            let all = archive
                .series(&study)
                .map_err(crate::dicomweb::archive_error)?;
            for s in all {
                let uid = &s.series_instance_uid;
                if only.as_ref().is_some_and(|o| o != uid) || s.modality != "CT" {
                    continue;
                }
                // What stands in the way, where one series was asked for.
                let why = fits(&archive, &study, uid, &names, which.as_deref()).err();
                match why {
                    None => out.push(s),
                    Some(why) if only.is_some() => return Err(ApiError::bad(why)),
                    Some(_) => left += 1,
                }
            }
        }
        if only.is_some() && out.is_empty() {
            return Err(ApiError::bad("This is not a CT series of that study"));
        }
        Ok((out, left))
    })
    .await?;
    let mut jobs = Vec::new();
    for s in chosen {
        if is_busy(&s.series_instance_uid) {
            left_out += 1;
            continue;
        }
        let task = Task {
            study: s.study_instance_uid,
            series: s.series_instance_uid,
            structures: structures.clone(),
            outlines: ask.outlines.clone(),
            settings: settings.clone(),
            step: None,
        };
        let job = submit(&st, &c.user, &p, &s.series_description, task).await;
        jobs.push(job.status());
    }
    Ok(Json(Started { jobs, left_out }))
}

/// Whether one of the structures can be measured on a series, or why none.
fn fits(
    archive: &Archive,
    study: &str,
    uid: &str,
    names: &[String],
    which: Option<&str>,
) -> Result<(), String> {
    let scan = find(archive, study, uid)?.read()?;
    let all = outlines_on(archive.as_ref(), study, &scan)?;
    let mut why = String::new();
    for name in names {
        match choose(&all, which, name) {
            Ok(_) => return Ok(()),
            Err(e) => why = e,
        }
    }
    Err(why)
}

#[utoipa::path(
    get,
    path = "/api/v1/projects/{p}/features/{study}/{series}",
    tag = "dicom",
    summary = "What can be measured on a CT series, and what was",
    description = "`outlines`: each file of outlines on the series with its structures; `measured`: the features by structure, with their units; `job`: a run under way; `allowed`: whether you may start one.",
    params(("p" = String, Path, description = "Project id"), ("study" = String, Path, description = "Study Instance UID"), ("series" = String, Path, description = "Series Instance UID of the CT")),
    responses((status = 200, body = serde_json::Value), (status = 401, description = "Not signed in", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn of_series(
    State(st): St,
    c: Caller,
    UrlPath((p, study, series)): UrlPath<(String, String, String)>,
) -> ApiResult<Json<Value>> {
    held(&st, &c, &p, &study).await?;
    let (_, access, h) = st.visible(&c.user, &p).await?;
    let at = FIRST.iter().position(|c| *c == SERIES).unwrap_or(1);
    let mut measured = Vec::new();
    for t in h.store.list_clinical(&p_id(&h)).await? {
        let Some(m) = &t.measured else { continue };
        if t.headers.get(at).is_none_or(|x| x != SERIES) {
            continue;
        }
        let Some(r) = t.rows.iter().find(|r| r.values[at] == series) else {
            continue;
        };
        let columns = t.headers.iter().zip(&r.values);
        let features: Vec<Value> = columns
            .skip(FIRST.len())
            .map(|(name, v)| {
                json!({ "name": name, "value": v.parse::<f64>().ok(), "unit": m.units.get(name) })
            })
            .collect();
        let about: serde_json::Map<String, Value> = FIRST[2..]
            .iter()
            .zip(&r.values[2..])
            .map(|(k, v)| ((*k).to_owned(), v.as_str().into()))
            .collect();
        measured
            .push(json!({ "table": t.id, "name": t.name, "about": about, "features": features }));
    }
    let busy = under_way(&st, KIND).await;
    let job = busy.iter().find(|j| series_of(j) == Some(&series));
    let job = job.map(|j| j.status());
    let archive = st.archive()?;
    let outlines = blocking_api(move || {
        let scan = find(&archive, &study, &series)
            .map_err(ApiError::not_found)?
            .read()
            .map_err(ApiError::bad)?;
        let all = outlines_on(archive.as_ref(), &study, &scan).map_err(ApiError::internal)?;
        let list = all.iter().map(|o| {
            let s = o.placed.structures();
            let names = seg::told_apart(s);
            json!({ "outlines": o.sop, "title": o.title, "by_patina": o.placed.by_patina(),
                "outlined_by": s.first().map(Structure::drawn_by), "structures": names })
        });
        Ok(list.collect::<Vec<_>>())
    })
    .await?;
    let may = allowed(&st, &c).is_ok() && access.allows(Action::Organise);
    Ok(Json(
        json!({ "allowed": may, "job": job, "outlines": outlines, "measured": measured }),
    ))
}

pub(crate) fn routes() -> Router<Arc<Server>> {
    Router::new()
        .route("/api/v1/projects/{p}/features", post(start))
        .route(
            "/api/v1/projects/{p}/features/{study}/{series}",
            get(of_series),
        )
}
