//! The OpenAPI description of the server's API, and the reference page.
//!
//! The handlers carry `#[utoipa::path]` attributes; [`ApiDoc`] gathers them
//! into one OpenAPI 3.1 document, served at `/api/v1/openapi.json` and
//! checked into the repository as `docs/openapi.json` (a test keeps the two
//! the same). `/api/docs` shows it with [Scalar](https://scalar.com), which
//! the server carries itself (`assets/scalar`), so the page needs no CDN.
//!
//! Every `/api/v1` route is described except the single sign-on redirects
//! and OAuth endpoints (`/api/v1/auth/oidc/..`, `/auth/token`,
//! `/auth/device`); a test checks that list.

use std::sync::Arc;

use axum::{
    Router,
    http::{HeaderValue, header},
    response::{IntoResponse, Response},
    routing::get,
};
use utoipa::{
    Modify, OpenApi,
    openapi::security::{ApiKey, ApiKeyValue, HttpAuthScheme, HttpBuilder, SecurityScheme},
};

use crate::server::Server;

/// The Scalar version in `assets/scalar`.
pub const SCALAR_VERSION: &str = "1.88.1";

#[derive(OpenApi)]
#[openapi(
    info(
        title = "Patina server API",
        description = "The HTTP API of the Patina server. Every client (the desktop app, \
            the browser build, `patina-remote`, remote MCP) uses it.\n\n\
            Sign in with `POST /api/v1/auth/login` for a token and send it as \
            `Authorization: Bearer <token>`. The browser build uses a session cookie \
            instead (`POST /api/v1/auth/session`); with the cookie, requests that change \
            something must also send the `x-patina-csrf` header.\n\n\
            Errors are JSON: `{\"error\": \"forbidden\", \"message\": \"...\"}`.",
        license(name = "MIT", identifier = "MIT"),
    ),
    modifiers(&Security),
    security(("token" = []), ("session" = [])),
    paths(
        crate::server::server_info,
        crate::server::login,
        crate::server::guest_login,
        crate::server::logout,
        crate::server::session_login,
        crate::server::session_logout,
        crate::server::new_sign_in_link,
        crate::server::stop_server,
        crate::viewers::list,
        crate::viewers::connect,
        crate::viewers::get_one,
        crate::viewers::call,
        crate::viewers::open,
        crate::viewers::start,
        crate::server::me,
        crate::server::get_terms,
        crate::server::accept_terms,
        crate::home::home,
        crate::workflows::my_work,
        crate::workflows::list_templates,
        crate::workflows::get_template,
        crate::workflows::check_template,
        crate::server::list_users,
        crate::server::create_user,
        crate::server::update_user,
        crate::server::list_groups,
        crate::server::create_group,
        crate::server::update_group,
        crate::server::group_members,
        crate::server::set_member,
        crate::server::remove_member,
        crate::shares::people,
        crate::server::list_projects,
        crate::server::create_project,
        crate::server::get_project,
        crate::server::update_project,
        crate::server::delete_project,
        crate::server::get_access,
        crate::shares::list,
        crate::shares::set,
        crate::shares::remove,
        crate::shares::ask,
        crate::server::list_slides,
        crate::server::add_slide,
        crate::server::get_slide,
        crate::home::opened,
        crate::news::news,
        crate::news::left,
        crate::reading::state,
        crate::reading::set,
        crate::reading::finish,
        crate::analysis::list_jobs,
        crate::analysis::get_job,
        crate::analysis::cancel_job,
        crate::analysis::list_detectors,
        crate::analysis::list_models,
        crate::analysis::download_models,
        crate::analysis::start_analysis,
        crate::analysis::estimate_analysis,
        crate::analysis::detections_summary,
        crate::anatomy::start,
        crate::anatomy::list,
        crate::anatomy::volumes,
        crate::anatomy::remove,
        crate::features::start,
        crate::features::of_series,
        crate::worker::list_workers,
        crate::worker::claim,
        crate::worker::claimed,
        crate::worker::report,
        crate::worker::detections,
        crate::worker::fail,
        crate::parts::keep_piece,
        crate::parts::read_piece,
        crate::parts::part_done,
        crate::parts::joined,
        crate::steps::slide_result,
        crate::steps::slide_cells,
        crate::steps::start_run,
        crate::steps::get_run,
        crate::steps::cancel_run,
        crate::governance::data_tags,
        crate::governance::set_data_tags,
        crate::governance::movements,
        crate::governance::worker_move,
        crate::phi::check,
        crate::phi::triage,
        crate::phi::certificate,
        crate::catalog::search,
        crate::catalog::show,
        crate::catalog::slides,
        crate::catalog::croissant,
        crate::catalog::channels,
        crate::catalog::check_mapping,
        crate::catalog::plan,
        crate::catalog::copies,
        crate::catalog::outlines,
        crate::catalog::keep,
        crate::catalog::pause_copy,
        crate::catalog::delete_copy,
        crate::catalog::load,
        crate::review::get_status,
        crate::review::start,
        crate::review::decide,
        crate::review::export,
        crate::review::candidates,
        crate::review::get_sheet,
        crate::review::get_values,
        crate::review::answer,
        crate::review::sign_off,
        crate::review::suggest,
        crate::review::triage,
        crate::regions::slide_region,
        crate::regions::slide_views,
        crate::review::sign_off_clean,
        crate::review::approve_case,
        crate::review::second_check,
        crate::review::withdraw,
        crate::review::make_copy,
        crate::workflows::list,
        crate::workflows::create,
        crate::workflows::get_one,
        crate::workflows::change,
        crate::workflows::delete,
        crate::workflows::assign,
        crate::workflows::run,
        crate::workflows::lock,
        crate::workflows::answer,
        crate::workflows::person_steps,
        crate::workflows::distribute,
        crate::figures::list,
        crate::figures::create,
        crate::figures::get_one,
        crate::figures::set,
        crate::figures::delete,
        crate::figures::add_panel,
        crate::figures::edit_panel,
        crate::figures::remove_panel,
        crate::figures::preview,
        crate::figures::export,
        crate::findings::list,
        crate::findings::create,
        crate::findings::change,
        crate::findings::delete,
        crate::carry::start,
        crate::server::audit_log,
        crate::access_log::list,
        crate::access_log::verify,
        crate::agents::list,
        crate::agents::add,
        crate::agents::add_token,
        crate::agents::end,
        crate::studies::list,
        crate::studies::create,
        crate::studies::get_study,
        crate::studies::update,
        crate::studies::delete,
        crate::studies::open,
        crate::studies::lock,
        crate::studies::worklist,
        crate::studies::get_read,
        crate::studies::save_read,
        crate::studies::ai_output,
        crate::studies::set_reference,
        crate::studies::put_ai_read,
        crate::studies::ai_from_detections,
        crate::studies::get_progress,
        crate::studies::get_results,
        crate::studies::export,
        crate::studies::case_info,
        crate::studies::case_tile,
        crate::studies::case_associated,
        crate::personal::get_account,
        crate::personal::connect,
        crate::personal::disconnect,
        crate::server::all_slides,
        crate::server::query_slides,
        crate::server::remove_slides,
        crate::server::register_slides,
        crate::server::list_phi,
        crate::server::set_phi,
        crate::server::update_slide,
        crate::server::slide_info,
        crate::server::slide_tile,
        crate::server::slide_associated,
        crate::server::image_info,
        crate::server::image_stats,
        crate::server::image_tile,
        crate::server::image_associated,
        crate::server::load_display,
        crate::server::get_thumbnail,
        crate::server::set_thumbnail,
        crate::server::get_detections,
        crate::server::set_detections,
        crate::server::get_notes,
        crate::server::get_notes_rev,
        crate::server::change_notes,
        crate::server::wait_notes,
        crate::here::connect,
        crate::server::delete_detections,
        crate::server::list_predictions,
        crate::server::get_prediction,
        crate::server::set_prediction,
        crate::server::delete_prediction,
        crate::server::load_annotations,
        crate::server::save_annotations,
        crate::server::annotation_revisions,
        crate::server::annotations_at,
        crate::server::list_datasets,
        crate::server::create_dataset,
        crate::server::update_dataset,
        crate::server::delete_dataset,
        crate::server::link_slides,
        crate::server::unlink_slides,
        crate::server::list_tags,
        crate::server::tag_slides,
        crate::server::update_tag,
        crate::server::delete_tag,
        crate::server::set_metadata,
        crate::server::remove_metadata,
        crate::server::replace_metadata_source,
        crate::server::list_clinical,
        crate::server::save_clinical,
        crate::server::delete_clinical,
        crate::scans::list,
        crate::scans::save,
        crate::scans::delete,
        crate::clinical::fields,
        crate::clinical::overview,
        crate::clinical::find,
        crate::clinical::find_across,
        crate::clinical::summary,
        crate::clinical::summary_across,
        crate::slide_cells::start,
        crate::clinical::export,
        crate::clinical::export_across,
        crate::clinical::patient,
        crate::clinical::import,
        crate::clinical::add_published,
        crate::server::save_display,
        crate::server::list_trash,
        crate::server::restore,
        crate::server::relink,
        crate::server::list_files,
        crate::dicomweb::stow,
        crate::dicomweb::stow_study,
        crate::dicomweb::get_study,
        crate::dicomweb::get_series,
        crate::dicomweb::get_instance,
        crate::dicomweb::study_metadata,
        crate::dicomweb::series_metadata,
        crate::dicomweb::instance_metadata,
        crate::dicomweb::delete_study,
        crate::frames::get_frames,
        crate::frames::rendered_instance,
        crate::frames::rendered_frame,
        crate::frames::get_bulk,
        crate::qido::search_studies,
        crate::qido::search_all_series,
        crate::qido::search_study_series,
        crate::qido::search_all_instances,
        crate::qido::search_study_instances,
        crate::qido::search_series_instances,
        crate::idc::search_studies,
        crate::idc::study_series,
        crate::idc::import,
    ),
    tags(
        (name = "server", description = "About this server"),
        (name = "auth", description = "Signing in and out"),
        (name = "home", description = "What to do next"),
        (name = "work", description = "Your review and workflow tasks"),
        (name = "users", description = "Accounts (administrators)"),
        (name = "groups", description = "Groups and their members"),
        (name = "projects", description = "Projects and their access"),
        (name = "slides", description = "Slides in a project"),
        (name = "pixels", description = "Slide images: info, tiles and associated images"),
        (name = "annotations", description = "Annotations and detections"),
        (name = "datasets", description = "Datasets: groups of slides in a project"),
        (name = "tags", description = "Tags on slides"),
        (name = "metadata", description = "Key-values on slides"),
        (name = "scans", description = "Scans of public studies"),
        (name = "clinical", description = "Tables of patients and samples"),
        (name = "phi", description = "Protected health information status"),
        (name = "agents", description = "AI connections approved for patient data (administrators)"),
        (name = "files", description = "The server's slide folders"),
        (name = "catalog", description = "Public datasets: search, slides, and loading into a project"),
        (name = "jobs", description = "Analysis: detectors, models and jobs"),
        (name = "review", description = "PHI review queue and decision sheets"),
        (name = "studies", description = "Reader studies"),
        (name = "figures", description = "Multipanel figures from project slides"),
        (name = "findings", description = "Findings with a mark on each of a patient's scans and slides"),
        (name = "dicom", description = "Radiology studies over DICOMweb: store (STOW-RS), search (QIDO-RS) and retrieve (WADO-RS: files, metadata, frames, rendered)"),
        (name = "audit", description = "The audit log"),
        (name = "viewers", description = "The viewer relay: your open windows, driven by your agents"),
    )
)]
pub struct ApiDoc;

struct Security;

impl Modify for Security {
    fn modify(&self, api: &mut utoipa::openapi::OpenApi) {
        let c = api.components.get_or_insert_with(Default::default);
        c.add_security_scheme(
            "token",
            SecurityScheme::Http(
                HttpBuilder::new()
                    .scheme(HttpAuthScheme::Bearer)
                    .description(Some(
                        "A token from `POST /api/v1/auth/login` or single sign-on",
                    ))
                    .build(),
            ),
        );
        c.add_security_scheme(
            "session",
            SecurityScheme::ApiKey(ApiKey::Cookie(ApiKeyValue::with_description(
                "patina_session",
                "The browser session cookie (`__Host-patina_session` over HTTPS)",
            ))),
        );
    }
}

/// The OpenAPI document, with this build's version.
pub fn spec() -> utoipa::openapi::OpenApi {
    let mut api = ApiDoc::openapi();
    api.info.version = env!("CARGO_PKG_VERSION").to_owned();
    api
}

/// The document as pretty JSON, ending in a newline.
pub fn spec_json() -> String {
    let mut s = spec()
        .to_pretty_json()
        .expect("the OpenAPI document is JSON");
    s.push('\n');
    s
}

const PAGE: &str = r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>API reference</title>
</head>
<body>
<script id="api-reference" data-url="/api/v1/openapi.json" data-configuration='{"withDefaultFonts":false,"showDeveloperTools":"never","hideTestRequestButton":false,"hideClientButton":true,"telemetry":false,"agent":{"disabled":true},"mcp":{"disabled":true}}'></script>
<script src="/api/docs/scalar.js"></script>
</body>
</html>
"#;

/// Scalar renders with inline styles, so this page allows them (and
/// nothing from other origins).
const CSP: &str = "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; \
    img-src 'self' data: blob:; font-src 'self' data:; connect-src 'self'; worker-src 'self' blob:; \
    frame-ancestors 'none'; base-uri 'none'; form-action 'self'";

static SCALAR: &[u8] = include_bytes!("../assets/scalar/standalone.js.gz");

async fn openapi_json() -> Response {
    static JSON: std::sync::LazyLock<String> = std::sync::LazyLock::new(spec_json);
    ([(header::CONTENT_TYPE, "application/json")], JSON.as_str()).into_response()
}

async fn docs_page() -> Response {
    let mut r = PAGE.into_response();
    let h = r.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(CSP),
    );
    r
}

/// The bundle is stored gzipped; nearly every client accepts that, and one
/// that does not gets it unpacked.
async fn scalar_js(headers: axum::http::HeaderMap) -> Response {
    let gzip = headers
        .get(header::ACCEPT_ENCODING)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.contains("gzip"));
    let ty = (header::CONTENT_TYPE, "text/javascript; charset=utf-8");
    let cache = (header::CACHE_CONTROL, "public, max-age=86400");
    if gzip {
        (
            [
                ty,
                cache,
                (header::CONTENT_ENCODING, "gzip"),
                (header::VARY, "accept-encoding"),
            ],
            SCALAR,
        )
            .into_response()
    } else {
        use std::io::Read;
        let mut out = Vec::new();
        match flate2::read::GzDecoder::new(SCALAR).read_to_end(&mut out) {
            Ok(_) => ([ty, cache, (header::VARY, "accept-encoding")], out).into_response(),
            Err(_) => axum::http::StatusCode::INTERNAL_SERVER_ERROR.into_response(),
        }
    }
}

/// `/api/v1/openapi.json`, `/api/docs` and the page's script. All public.
pub fn routes(_server: Arc<Server>) -> Router {
    Router::new()
        .route("/api/v1/openapi.json", get(openapi_json))
        .route("/api/docs", get(docs_page))
        .route("/api/docs/", get(docs_page))
        .route("/api/docs/scalar.js", get(scalar_js))
}
