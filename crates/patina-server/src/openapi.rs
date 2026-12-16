//! The OpenAPI description of the server's API, and the reference page.
//!
//! The handlers carry `#[utoipa::path]` attributes; [`ApiDoc`] gathers them
//! into one OpenAPI 3.1 document, served at `/api/v1/openapi.json` and
//! checked into the repository as `docs/openapi.json` (a test keeps the two
//! the same). `/api/docs` shows it with [Scalar](https://scalar.com), which
//! the server carries itself (`assets/scalar`), so the page needs no CDN.
//!
//! Not every route is described yet: this first part covers signing in,
//! accounts, groups, projects, slides, jobs and the audit log.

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
        crate::server::logout,
        crate::server::session_login,
        crate::server::session_logout,
        crate::server::new_sign_in_link,
        crate::server::me,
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
        crate::server::list_projects,
        crate::server::create_project,
        crate::server::get_project,
        crate::server::update_project,
        crate::server::delete_project,
        crate::server::get_access,
        crate::server::list_slides,
        crate::server::add_slide,
        crate::server::get_slide,
        crate::home::opened,
        crate::analysis::list_jobs,
        crate::analysis::get_job,
        crate::analysis::cancel_job,
        crate::server::audit_log,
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
        (name = "jobs", description = "Analysis jobs"),
        (name = "audit", description = "The audit log"),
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
