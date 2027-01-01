//! Patient and sample data for agents: what a project has and lacks, adding
//! published tables and tables an agent found, and finding patients.
//!
//! The same rules as on the desktop ([`patina_catalog::clinical`]). A column
//! that may identify a person is always left out here: only a person can
//! keep one, in the app.

use std::collections::BTreeSet;

use axum::Json;
use axum::extract::{Path as UrlPath, State};
use axum::http::header;
use axum::response::IntoResponse;
use patina_catalog::clinical::{self as published, Tools};
use patina_core::Action;
use patina_core::clinical::{self, Column, Field, Origin, Patient, Place, Reach, Table};
use patina_core::clinical_import::Wish;
use patina_core::clinical_stats::{self, Ask, Imageless, Published, Summary, Who};
use patina_core::measured::{self, Measures, Numbers};
use patina_core::project::KvCondition;
use patina_core::slide_cells::follow_cases;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::access_log;
use crate::db::User;
use crate::dicomweb::blocking_api;
use crate::error::{ApiError, ApiResult, ErrorBody};
use crate::scans::images_of;
use crate::server::{Caller, Handle, Server, St, p_id};

const TOOLS: Tools = Tools {
    add_published: "add_published_patient_data",
    import: "import_patient_data",
};

/// Patients in one answer, unless more are asked for.
const PATIENTS: usize = 50;

/// The fields that can be compared between studies.
#[utoipa::path(
    get,
    path = "/api/v1/patient-fields",
    tag = "clinical",
    summary = "The shared fields of patients and samples, with their units, values and codes",
    responses((status = 200, body = Vec<Object>), (status = 401, description = "Not signed in", body = ErrorBody))
)]
pub(crate) async fn fields(_c: Caller) -> Json<&'static [Field]> {
    Json(clinical::fields())
}

/// The project's tables without their rows, and the studies that have none.
#[utoipa::path(
    get,
    path = "/api/v1/projects/{p}/patient-data",
    tag = "clinical",
    summary = "What patient data a project has, and which studies lack it",
    description = "`measured`: the numbers Patina measured on the scans and slides, each with the `field` that a summary, a search or an export asks for it by. `outlined`: the classes of the annotations on the slides, in which cells can be counted (`/patient-data/cells`).",
    params(("p" = String, Path, description = "Project id")),
    responses((status = 200, body = Object), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn overview(
    State(st): St,
    c: Caller,
    UrlPath(p): UrlPath<String>,
) -> ApiResult<Json<Value>> {
    let (_, access, h) = st.visible(&c.user, &p).await?;
    let mut tables = h.store.list_clinical(&p_id(&h)).await?;
    let mut slides = images_of(&st, &h, &p).await?;
    // Says whether cells have changed since they were counted.
    follow_cases(&mut tables, &slides);
    st.uncounted(&c.user, &access, &p, &mut slides).await?;
    let outlined = slides.iter().flat_map(|s| s.annotation_counts.keys());
    let outlined: BTreeSet<&String> = outlined.filter(|k| !k.is_empty()).collect();
    let about: Vec<Value> = tables
        .iter()
        .map(|t| {
            let mut v = serde_json::to_value(t).unwrap_or_default();
            v["rows"] = t.rows.len().into();
            v
        })
        .collect();
    let missing = published::missing(&slides, &tables, &st.catalog_entries(), &TOOLS);
    Ok(Json(json!({
        "tables": about,
        "missing": missing,
        "measured": measured::numbers(&tables),
        "outlined": outlined,
    })))
}

/// Which patients to find.
#[derive(Deserialize, Serialize, Default, utoipa::ToSchema)]
pub(crate) struct Find {
    /// Filters on shared fields, as charts use them, and part of a name.
    #[serde(flatten)]
    who: Who,
    /// Conditions on shared fields (`key`, `op`, `value`); all must hold.
    #[serde(default, rename = "where")]
    #[schema(value_type = Vec<Object>)]
    conditions: Vec<KvCondition>,
    #[serde(flatten)]
    measures: Measures,
    /// How many to return (default 50).
    limit: Option<usize>,
    #[serde(default)]
    offset: usize,
    /// A shared field or measured number to sort by; the patients' names when
    /// left out.
    #[serde(default)]
    sort: String,
    /// Largest or last first.
    #[serde(default)]
    down: bool,
}

#[utoipa::path(
    post,
    path = "/api/v1/projects/{p}/patient-data/find",
    tag = "clinical",
    summary = "Find patients by the shared fields",
    description = "With `filters`, `fitting` has for each patient shown the ids of the slides to look at: where a field is stated for samples, those of the samples that fit. `slides` has all of the patient's.",
    params(("p" = String, Path, description = "Project id")),
    request_body = Find,
    responses((status = 200, body = Object), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn find(
    State(st): St,
    c: Caller,
    UrlPath(p): UrlPath<String>,
    Json(b): Json<Find>,
) -> ApiResult<Json<Value>> {
    clinical::check_conditions(&b.conditions).map_err(ApiError::bad)?;
    b.who.check().map_err(ApiError::bad)?;
    let (_, _, h) = st.visible(&c.user, &p).await?;
    let mut tables = h.store.list_clinical(&p_id(&h)).await?;
    let slides = images_of(&st, &h, &p).await?;
    follow_cases(&mut tables, &slides);
    let mut all = clinical::patients(&tables, &slides);
    measured::attach(&mut all, &tables, &b.measures, &b.who, &[&b.sort]);
    let none = clinical_stats::imageless(&tables, &slides, &b.who.text);
    Ok(Json(answer(all, &b, none)))
}

/// The patients as a file.
fn csv(all: Vec<Patient>, b: &Find) -> impl IntoResponse + use<> {
    let found: Vec<_> = clinical_stats::find(all, &b.who, &b.sort, b.down)
        .into_iter()
        .filter(|p| p.matches(&b.conditions))
        .collect();
    let how = [
        (header::CONTENT_TYPE, "text/csv; charset=utf-8"),
        (
            header::CONTENT_DISPOSITION,
            "attachment; filename=\"patients.csv\"",
        ),
    ];
    (how, measured::csv(&found, &b.measures))
}

#[utoipa::path(
    post,
    path = "/api/v1/projects/{p}/patient-data/export",
    tag = "clinical",
    summary = "Save the patients who fit as a table (CSV)",
    description = "Asked like a search; `limit` and `offset` are ignored. A column for each shared field that anyone has a value for, and for each number in `measured`. A row for each patient or, with measured numbers, for each scan or slide they were measured on.",
    params(("p" = String, Path, description = "Project id")),
    request_body = Find,
    responses((status = 200, body = String, content_type = "text/csv"), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn export(
    State(st): St,
    c: Caller,
    UrlPath(p): UrlPath<String>,
    Json(b): Json<Find>,
) -> ApiResult<impl IntoResponse> {
    clinical::check_conditions(&b.conditions).map_err(ApiError::bad)?;
    b.who.check().map_err(ApiError::bad)?;
    let (_, _, h) = st.visible(&c.user, &p).await?;
    let mut tables = h.store.list_clinical(&p_id(&h)).await?;
    let slides = images_of(&st, &h, &p).await?;
    follow_cases(&mut tables, &slides);
    let mut all = clinical::patients(&tables, &slides);
    measured::attach(&mut all, &tables, &b.measures, &b.who, &[&b.sort]);
    Ok(csv(all, &b))
}

#[utoipa::path(
    post,
    path = "/api/v1/patient-data/export",
    tag = "clinical",
    summary = "Save the patients of all the projects you may see as a table (CSV)",
    description = "As for one project, with the projects each patient is in.",
    request_body = Find,
    responses((status = 200, body = String, content_type = "text/csv"), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody))
)]
pub(crate) async fn export_across(
    State(st): St,
    c: Caller,
    seen: access_log::Projects,
    Json(b): Json<Find>,
) -> ApiResult<impl IntoResponse> {
    clinical::check_conditions(&b.conditions).map_err(ApiError::bad)?;
    b.who.check().map_err(ApiError::bad)?;
    let (all, _) = everyone(&st, &c.user, &seen, (&b.measures, &b.who, &[&b.sort])).await?;
    Ok(csv(all, &b))
}

fn answer(all: Vec<Patient>, b: &Find, none: Option<Imageless>) -> Value {
    let of = all.len();
    let found: Vec<_> = clinical_stats::find(all, &b.who, &b.sort, b.down)
        .into_iter()
        .filter(|p| p.matches(&b.conditions))
        .collect();
    let shown: Vec<_> = found
        .iter()
        .skip(b.offset)
        .take(b.limit.unwrap_or(PATIENTS))
        .collect();
    let mut out = json!({ "patients": of, "found": found.len(), "shown": shown });
    if !b.who.filters.is_empty() {
        out["fitting"] = clinical_stats::fitting(&shown, &b.who);
    }
    if let Some(none) = none {
        out["imageless"] = json!(none);
    }
    out
}

/// The projects a search across all of them covered.
#[derive(Serialize, utoipa::ToSchema)]
pub(crate) struct Covered {
    /// Those with patient data.
    read: Vec<Place>,
    /// How many more you may see that have none.
    without: usize,
    /// The ids of those that could not be read, whose patients are missing
    /// here.
    failed: Vec<String>,
    /// The numbers measured on their scans and slides.
    measured: Vec<Numbers>,
    /// Their patients without an image.
    #[serde(skip)]
    imageless: Option<Imageless>,
}

/// The patients of every project the person may see that has patient data.
async fn everyone(
    st: &Server,
    user: &User,
    seen: &access_log::Projects,
    (measures, who, also): (&Measures, &Who, &[&str]),
) -> ApiResult<(Vec<Patient>, Covered)> {
    let mut all = Vec::new();
    let mut covered = Covered {
        read: Vec::new(),
        without: 0,
        failed: Vec::new(),
        measured: Vec::new(),
        imageless: None,
    };
    let mut tables_of_all = Vec::new();
    // Not `visible`: a search is no use of a project, which would keep one
    // that is due to be deleted.
    for row in st.db.projects().await? {
        if !st.access(user, &row).await?.allows(Action::View) {
            continue;
        }
        let read = async {
            let h = st.handle(&row, &user.login).await?;
            let info = h.store.list_projects().await?.into_iter().next();
            let mut tables = h.store.list_clinical(&p_id(&h)).await?;
            let people = if tables.is_empty() {
                None
            } else {
                let slides = images_of(st, &h, &row.uuid).await?;
                follow_cases(&mut tables, &slides);
                let mut people = clinical::patients(&tables, &slides);
                measured::attach(&mut people, &tables, measures, who, also);
                let none = clinical_stats::imageless(&tables, &slides, &who.text);
                Some((people, tables, none))
            };
            Ok::<_, ApiError>((info.map(|i| i.name).unwrap_or_default(), people))
        };
        match read.await {
            Ok((_, None)) => covered.without += 1,
            Ok((name, Some((people, tables, none)))) => {
                covered.imageless = match (covered.imageless.take(), none) {
                    (Some(a), Some(b)) => Some(a.and(b)),
                    (a, b) => a.or(b),
                };
                let place = Place {
                    id: row.uuid.clone(),
                    name,
                };
                covered.read.push(place.clone());
                all.push((place, people));
                tables_of_all.extend(tables.into_iter().filter(|t| t.measured.is_some()));
            }
            Err(e) => {
                log::warn!("patients of project {}: {e:?}", row.uuid);
                covered.failed.push(row.uuid);
            }
        }
    }
    covered.measured = measured::numbers(&tables_of_all);
    seen.set(covered.read.iter().map(|p| p.id.clone()).collect());
    Ok((clinical::across(all, false), covered))
}

#[utoipa::path(
    post,
    path = "/api/v1/patient-data/find",
    tag = "clinical",
    summary = "Find patients in all the projects you may see",
    description = "As in one project, with the projects each patient is in. A public study's patient is counted once, however many projects have them; patients of no public study are never joined, because two projects can use one name for two people. `projects` says which projects were read.",
    request_body = Find,
    responses((status = 200, body = Object), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody))
)]
pub(crate) async fn find_across(
    State(st): St,
    c: Caller,
    seen: access_log::Projects,
    Json(b): Json<Find>,
) -> ApiResult<Json<Value>> {
    clinical::check_conditions(&b.conditions).map_err(ApiError::bad)?;
    b.who.check().map_err(ApiError::bad)?;
    let (all, mut covered) =
        everyone(&st, &c.user, &seen, (&b.measures, &b.who, &[&b.sort])).await?;
    let mut out = answer(all, &b, covered.imageless.take());
    out["projects"] = json!(covered);
    Ok(Json(out))
}

/// A summary of patients, and where they are.
#[derive(Serialize, utoipa::ToSchema)]
pub(crate) struct SummaryAcross {
    #[serde(flatten)]
    summary: Summary,
    projects: Covered,
}

#[utoipa::path(
    post,
    path = "/api/v1/patient-data/summary",
    tag = "clinical",
    summary = "Count the patients of all the projects you may see, and estimate survival",
    description = "As in one project. `study` can be charted, filtered and split by like a shared field.",
    request_body = Summarise,
    responses((status = 200, body = SummaryAcross), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody))
)]
pub(crate) async fn summary_across(
    State(st): St,
    c: Caller,
    seen: access_log::Projects,
    Json(b): Json<Summarise>,
) -> ApiResult<Json<SummaryAcross>> {
    b.who.check().map_err(ApiError::bad)?;
    b.ask.check().map_err(ApiError::bad)?;
    let also = [&*b.ask.by, &*b.ask.x, &*b.ask.y];
    let (all, mut projects) =
        everyone(&st, &c.user, &seen, (&b.ask.measures, &b.who, &also)).await?;
    let mut summary = clinical_stats::summary(&all, &b.who, &b.ask);
    summary.imageless = projects.imageless.take();
    Ok(Json(SummaryAcross { summary, projects }))
}

/// What to summarise.
#[derive(Deserialize, Serialize, Default, utoipa::ToSchema)]
pub(crate) struct Summarise {
    #[serde(flatten)]
    who: Who,
    #[serde(flatten)]
    ask: Ask,
}

#[utoipa::path(
    post,
    path = "/api/v1/projects/{p}/patient-data/summary",
    tag = "clinical",
    summary = "Count patients by each shared field, and estimate survival",
    description = "Every count comes twice: of all patients, and of those who fit the filters. A field's own chart leaves out the filter on that field. Survival is the Kaplan-Meier estimate and the log-rank test, not adjusted for anything.",
    params(("p" = String, Path, description = "Project id")),
    request_body = Summarise,
    responses((status = 200, body = Summary), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn summary(
    State(st): St,
    c: Caller,
    UrlPath(p): UrlPath<String>,
    Json(b): Json<Summarise>,
) -> ApiResult<Json<Summary>> {
    b.who.check().map_err(ApiError::bad)?;
    b.ask.check().map_err(ApiError::bad)?;
    let (_, _, h) = st.visible(&c.user, &p).await?;
    let mut tables = h.store.list_clinical(&p_id(&h)).await?;
    let images = images_of(&st, &h, &p).await?;
    follow_cases(&mut tables, &images);
    let mut all = clinical::patients(&tables, &images);
    let also = [&*b.ask.by, &*b.ask.x, &*b.ask.y];
    measured::attach(&mut all, &tables, &b.ask.measures, &b.who, &also);
    let mut sum = clinical_stats::summary(&all, &b.who, &b.ask);
    sum.imageless = clinical_stats::imageless(&tables, &images, &b.who.text);
    Ok(Json(sum))
}

/// Which patient.
#[derive(Deserialize, Serialize, utoipa::ToSchema)]
pub(crate) struct Which {
    id: String,
    /// The catalog dataset; empty for images that come from none.
    #[serde(default)]
    study: String,
}

/// A patient, and all that was published about them.
#[derive(Serialize, utoipa::ToSchema)]
pub(crate) struct Whole {
    patient: Patient,
    published: Vec<Published>,
}

#[utoipa::path(
    post,
    path = "/api/v1/projects/{p}/patient-data/patient",
    tag = "clinical",
    summary = "One patient, with every published value of their row in each table",
    params(("p" = String, Path, description = "Project id")),
    request_body = Which,
    responses((status = 200, body = Whole), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn patient(
    State(st): St,
    c: Caller,
    UrlPath(p): UrlPath<String>,
    Json(b): Json<Which>,
) -> ApiResult<Json<Whole>> {
    let (_, _, h) = st.visible(&c.user, &p).await?;
    let mut tables = h.store.list_clinical(&p_id(&h)).await?;
    let images = images_of(&st, &h, &p).await?;
    follow_cases(&mut tables, &images);
    let patient = clinical::patients(&tables, &images)
        .into_iter()
        .find(|x| clinical::same(&x.id) == clinical::same(&b.id) && x.study == b.study)
        .ok_or_else(|| ApiError::not_found("no such patient in this project"))?;
    let published = clinical_stats::published(&tables, &patient);
    Ok(Json(Whole { patient, published }))
}

/// A table to import.
#[derive(Deserialize, Serialize, utoipa::ToSchema)]
pub(crate) struct Import {
    /// The table as text, with one row for each patient or sample: CSV, TSV
    /// or a cBioPortal clinical file.
    text: String,
    /// What to call it. The same name again replaces it.
    name: String,
    /// The column that names the patient; by default the one with the most
    /// cases of the project.
    patient: Option<String>,
    /// The column that names the sample, in a table of samples.
    sample: Option<String>,
    /// Catalog datasets: the table is only about slides loaded from these.
    #[serde(default)]
    study: Vec<String>,
    /// Which columns give a shared field.
    #[schema(value_type = Option<Vec<Object>>)]
    columns: Option<Vec<Column>>,
    /// Where it was published, on what terms, and what to cite.
    #[serde(default)]
    page: String,
    #[serde(default)]
    licence: String,
    #[serde(default)]
    citation: String,
    /// Only say what would be imported.
    #[serde(default)]
    dry_run: bool,
}

#[utoipa::path(
    post,
    path = "/api/v1/projects/{p}/patient-data/import",
    tag = "clinical",
    summary = "Import a table of patients or samples given as text",
    params(("p" = String, Path, description = "Project id")),
    request_body = Import,
    responses((status = 200, body = Object), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn import(
    State(st): St,
    c: Caller,
    UrlPath(p): UrlPath<String>,
    Json(b): Json<Import>,
) -> ApiResult<Json<Value>> {
    let name = b.name.trim().to_owned();
    if name.is_empty() {
        return Err(ApiError::bad("the table needs a name"));
    }
    let (h, _g, _) = st.writable(&c.user, &p, Action::Organise).await?;
    let slides = images_of(&st, &h, &p).await?;
    let old = h.store.list_clinical(&p_id(&h)).await?;
    let dry_run = b.dry_run;
    let (out, table) = blocking_api(move || {
        let csv = published::read(b.text.as_bytes(), "").map_err(ApiError::bad)?;
        let wish = Wish {
            patient: b.patient,
            sample: b.sample,
            columns: b.columns,
            keep: Vec::new(),
            reach: Reach { catalog: b.study },
            published: false,
        };
        let origin = Origin {
            from: name.clone(),
            page: b.page,
            licence: b.licence,
            citation: b.citation,
        };
        let id = format!("file:{name}");
        published::import(&csv, &slides, &old, (&id, &name), wish, origin).map_err(ApiError::bad)
    })
    .await?;
    if !dry_run {
        let t = table.ok_or_else(|| {
            ApiError::bad("no patient of this project is in the table; nothing was imported")
        })?;
        store(&st, &c.user, &p, &h, &[t]).await?;
    }
    Ok(Json(out))
}

/// Which published tables to add.
#[derive(Deserialize, Serialize, Default, utoipa::ToSchema)]
pub(crate) struct AddPublished {
    /// Table ids; all there are for the project when left out.
    #[serde(default)]
    tables: Vec<String>,
    /// Only say what each would add.
    #[serde(default)]
    dry_run: bool,
}

#[utoipa::path(
    post,
    path = "/api/v1/projects/{p}/patient-data/published",
    tag = "clinical",
    summary = "Add the tables that the project's public studies published",
    params(("p" = String, Path, description = "Project id")),
    request_body = AddPublished,
    responses((status = 200, body = Object), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn add_published(
    State(st): St,
    c: Caller,
    UrlPath(p): UrlPath<String>,
    Json(b): Json<AddPublished>,
) -> ApiResult<Json<Value>> {
    let slides = {
        let (_, access, h) = st.visible(&c.user, &p).await?;
        access
            .check(Action::Organise)
            .map_err(ApiError::forbidden)?;
        images_of(&st, &h, &p).await?
    };
    // The project is not held while the publishers answer.
    let (out, new) =
        blocking_api(move || published::add_published(&slides, &b.tables).map_err(ApiError::bad))
            .await?;
    if !b.dry_run {
        if new.is_empty() {
            let why = out.iter().find_map(|o| o["error"].as_str());
            return Err(ApiError::bad(why.unwrap_or("nothing was added")));
        }
        let (h, _g, _) = st.writable(&c.user, &p, Action::Organise).await?;
        store(&st, &c.user, &p, &h, &new).await?;
    }
    Ok(Json(json!({ "tables": out })))
}

async fn store(st: &Server, user: &User, p: &str, h: &Handle, new: &[Table]) -> ApiResult<()> {
    for t in new {
        let stored = h.store.save_clinical(&p_id(h), t).await?;
        st.audit(
            user,
            "clinical_save",
            Some(p),
            Some(&stored.id),
            json!({ "rows": stored.rows.len(), "columns": stored.columns.len() }),
        )
        .await;
    }
    Ok(())
}

/// The studies among `study` that have no patient data in the project.
pub(crate) async fn missing_of(st: &Server, user: &User, p: &str, study: &str) -> Vec<Value> {
    let all = async {
        let (_, _, h) = st.visible(user, p).await?;
        let tables = h.store.list_clinical(&p_id(&h)).await?;
        let slides = images_of(st, &h, p).await?;
        Ok::<_, ApiError>(published::missing(
            &slides,
            &tables,
            &st.catalog_entries(),
            &TOOLS,
        ))
    };
    let mut out = all.await.unwrap_or_default();
    out.retain(|m| m["study"] == study);
    out
}
