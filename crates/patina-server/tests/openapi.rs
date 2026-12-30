//! The OpenAPI document: it matches `docs/openapi.json`, every path in it
//! is a real route, and the reference page and its script are served.

use std::sync::Arc;

use patina_server::{Config, Server};

struct T {
    url: String,
    _dir: tempfile::TempDir,
    _rt: tokio::runtime::Runtime,
}

fn start() -> T {
    let dir = tempfile::tempdir().unwrap();
    let server = Arc::new(
        Server::new(Config {
            data_dir: dir.path().join("data"),
            name: "Test".into(),
            ..Config::default()
        })
        .unwrap(),
    );
    let rt = tokio::runtime::Runtime::new().unwrap();
    let listener = rt
        .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
        .unwrap();
    let addr = listener.local_addr().unwrap();
    let app = patina_server::app(server);
    rt.spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await
        .unwrap()
    });
    T {
        url: format!("http://{addr}"),
        _dir: dir,
        _rt: rt,
    }
}

struct Reply {
    status: u16,
    headers: Vec<(String, String)>,
    body: String,
}

impl Reply {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

fn send(method: &str, url: &str, headers: &[(&str, &str)], read: bool) -> Reply {
    let a: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(0)
        .build()
        .into();
    let mut req = ureq::http::Request::builder().method(method).uri(url);
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    let mut resp = a.run(req.body(()).unwrap()).unwrap();
    let headers = resp
        .headers()
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_str().unwrap_or("").to_owned()))
        .collect();
    let body = if read {
        resp.body_mut()
            .with_config()
            .limit(64 << 20)
            .read_to_string()
            .unwrap_or_default()
    } else {
        String::new()
    };
    Reply {
        status: resp.status().as_u16(),
        headers,
        body,
    }
}

fn repo_file() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/openapi.json")
}

/// `docs/openapi.json` is what the server serves. Regenerate it with
/// `PATINA_UPDATE_DOCS=1 cargo test -p patina-server --test all openapi::`.
#[test]
fn checked_in_document_is_current() {
    let now = patina_server::openapi::spec_json();
    let path = repo_file();
    if std::env::var_os("PATINA_UPDATE_DOCS").is_some() {
        std::fs::write(&path, &now).unwrap();
        return;
    }
    let old = std::fs::read_to_string(&path).unwrap_or_default();
    // The version moves with every release; compare the rest.
    let strip = |s: &str| -> serde_json::Value {
        let mut v: serde_json::Value = serde_json::from_str(s).unwrap_or_default();
        if let Some(info) = v.get_mut("info") {
            info["version"] = "".into();
        }
        v
    };
    assert!(
        strip(&old) == strip(&now),
        "docs/openapi.json is out of date: run \
         PATINA_UPDATE_DOCS=1 cargo test -p patina-server --test all openapi::"
    );
}

/// Every documented path and method reaches a handler: the reply is not
/// the router's own empty 404 or a 405.
#[test]
fn documented_paths_are_routes() {
    let t = start();
    let r = send("GET", &format!("{}/api/v1/openapi.json", t.url), &[], true);
    assert_eq!(r.status, 200);
    assert!(
        r.header("content-type")
            .unwrap()
            .starts_with("application/json")
    );
    let spec: serde_json::Value = serde_json::from_str(&r.body).unwrap();
    assert!(spec["openapi"].as_str().unwrap().starts_with("3.1"));
    assert_eq!(spec["info"]["version"], env!("CARGO_PKG_VERSION"));
    let paths = spec["paths"].as_object().unwrap();
    assert!(paths.len() >= 20, "{} paths", paths.len());
    let mut checked = 0;
    for (path, item) in paths {
        // Fill in path parameters; numbers work for ids and names alike.
        let mut url = String::new();
        for part in path.split('/') {
            if part.starts_with('{') {
                url.push_str("/1");
            } else if !part.is_empty() {
                url.push('/');
                url.push_str(part);
            }
        }
        for method in item.as_object().unwrap().keys() {
            let m = method.to_uppercase();
            if !["GET", "POST", "PUT", "PATCH", "DELETE"].contains(&m.as_str()) {
                continue;
            }
            let r = send(&m, &format!("{}{url}", t.url), &[], true);
            assert_ne!(r.status, 405, "{m} {path}");
            assert!(
                !(r.status == 404 && r.body.is_empty()),
                "{m} {path} is not a route"
            );
            checked += 1;
        }
    }
    assert!(checked >= 30, "{checked} operations");
}

/// Every operation has a summary and a tag, and every error reply uses the
/// shared error body, except DICOMweb's, which answers in DICOM JSON as
/// PS3.18 says.
#[test]
fn operations_are_described() {
    let spec: serde_json::Value =
        serde_json::from_str(&patina_server::openapi::spec_json()).unwrap();
    for (path, item) in spec["paths"].as_object().unwrap() {
        for (method, op) in item.as_object().unwrap() {
            assert!(op["summary"].is_string(), "{method} {path}: no summary");
            assert!(op["tags"].is_array(), "{method} {path}: no tag");
            for (status, resp) in op["responses"].as_object().unwrap() {
                if status.starts_with('4')
                    && resp["content"].get("application/dicom+json").is_none()
                {
                    let schema = &resp["content"]["application/json"]["schema"]["$ref"];
                    assert_eq!(
                        schema, "#/components/schemas/ErrorBody",
                        "{method} {path} {status}"
                    );
                }
            }
        }
    }
    let schemes = &spec["components"]["securitySchemes"];
    assert_eq!(schemes["token"]["scheme"], "bearer");
    assert_eq!(schemes["session"]["in"], "cookie");
}

#[test]
fn reference_page_needs_no_other_site() {
    let t = start();
    let r = send("GET", &format!("{}/api/docs", t.url), &[], true);
    assert_eq!(r.status, 200);
    let csp = r.header("content-security-policy").unwrap();
    assert!(csp.contains("script-src 'self'"), "{csp}");
    assert!(!csp.contains("http"), "{csp}");
    assert!(r.body.contains("/api/v1/openapi.json"));
    assert!(r.body.contains("src=\"/api/docs/scalar.js\""));
    assert!(
        !r.body.contains("https://"),
        "the page loads nothing from elsewhere"
    );

    // The script is stored gzipped (the client here unpacks it, and drops
    // the content-encoding header when it does).
    let js = send(
        "GET",
        &format!("{}/api/docs/scalar.js", t.url),
        &[("accept-encoding", "gzip")],
        true,
    );
    assert_eq!(js.status, 200);
    assert!(
        js.header("content-type")
            .unwrap()
            .starts_with("text/javascript")
    );
    assert!(js.body.len() > 1_000_000, "{} bytes", js.body.len());
}

/// Routes under `/api/v1` that the document leaves out on purpose: the
/// document itself, single sign-on browser redirects and the apps' OAuth
/// endpoints.
const NOT_DESCRIBED: &[&str] = &[
    "/api/v1/openapi.json",
    "/api/v1/auth/oidc/{provider}/authorize",
    "/api/v1/auth/oidc/callback",
    "/api/v1/auth/token",
    "/api/v1/auth/device",
];

/// The `/api/v1` routes the server's source registers, read from the
/// `.route(..)` calls (literal paths, or `format!` over a `let` path).
fn source_routes() -> std::collections::BTreeSet<String> {
    let mut todo = vec![std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src")];
    let mut out = std::collections::BTreeSet::new();
    while let Some(path) = todo.pop() {
        if path.is_dir() {
            todo.extend(std::fs::read_dir(path).unwrap().map(|e| e.unwrap().path()));
            continue;
        }
        let text = std::fs::read_to_string(path).unwrap();
        // `let name = "/api/v1/...";`
        let mut vars = std::collections::HashMap::new();
        for line in text.lines() {
            let l = line.trim();
            if let Some(rest) = l.strip_prefix("let ")
                && let Some((name, value)) = rest.split_once(" = \"")
                && let Some(value) = value.strip_suffix("\";")
                && value.starts_with("/api/v1")
            {
                vars.insert(name.trim().to_owned(), value.to_owned());
            }
        }
        // The first argument of each `.route(`, which may be on the next line.
        for piece in text.split(".route(").skip(1) {
            let arg = piece.trim_start();
            let path = if let Some(rest) = arg.strip_prefix('"') {
                rest.split('"').next().unwrap().to_owned()
            } else if let Some(rest) = arg.strip_prefix("&format!(\"") {
                let f = rest.split('"').next().unwrap();
                let (var, tail) = f[1..].split_once('}').unwrap();
                let Some(base) = vars.get(var) else { continue };
                format!("{base}{}", tail.replace("{{", "{").replace("}}", "}"))
            } else if let Some(var) = arg.split([',', ')']).next()
                && let Some(base) = vars.get(var.trim())
            {
                base.clone()
            } else {
                continue;
            };
            if path.starts_with("/api/v1") {
                out.insert(path);
            }
        }
    }
    out
}

/// Every `/api/v1` route is in the document, or listed in [`NOT_DESCRIBED`].
#[test]
fn every_route_is_described() {
    let spec: serde_json::Value =
        serde_json::from_str(&patina_server::openapi::spec_json()).unwrap();
    let paths = spec["paths"].as_object().unwrap();
    // Path parameter names may differ between router and document.
    let shape = |p: &str| -> String {
        p.split('/')
            .map(|s| if s.starts_with('{') { "{}" } else { s })
            .collect::<Vec<_>>()
            .join("/")
    };
    let documented: std::collections::BTreeSet<String> = paths.keys().map(|p| shape(p)).collect();
    let routes = source_routes();
    assert!(routes.len() >= 80, "found only {} routes", routes.len());
    let missing: Vec<&String> = routes
        .iter()
        .filter(|r| !documented.contains(&shape(r)) && !NOT_DESCRIBED.contains(&r.as_str()))
        .collect();
    assert!(
        missing.is_empty(),
        "not in the OpenAPI document: {missing:#?}"
    );
}

/// The names of the types in `text` that the API description describes: of
/// two with the same name, one takes the other's place there.
fn described(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let (mut asked, mut other) = (false, None);
    for line in text.lines().map(str::trim) {
        if line.starts_with("#[") && line.contains("ToSchema") {
            asked = true;
        } else if let Some((_, name)) = line.split_once("schema(as = ") {
            other = name.split(')').next().map(str::to_owned);
        }
        let mut words = line.split(|c: char| !c.is_alphanumeric() && c != '_');
        if !line.starts_with(['#', '/']) && words.any(|w| w == "struct" || w == "enum") {
            let name = other.take().or(words.next().map(str::to_owned));
            out.extend(name.filter(|_| std::mem::take(&mut asked)));
        }
    }
    out
}

#[test]
fn no_two_bodies_share_a_name() {
    fn read(dir: &std::path::Path, found: &mut Vec<(String, std::path::PathBuf)>) {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let path = e.path();
            if path.is_dir() {
                read(&path, found);
            } else if path.extension().is_some_and(|x| x == "rs") {
                let names = described(&std::fs::read_to_string(&path).unwrap());
                found.extend(names.into_iter().map(|n| (n, path.clone())));
            }
        }
    }
    let crates = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut found = Vec::new();
    for e in std::fs::read_dir(crates).unwrap().flatten() {
        let src = e.path().join("src");
        if src.is_dir() {
            read(&src, &mut found);
        }
    }
    assert!(found.len() > 200, "only {} types found", found.len());
    found.sort();
    let twice: Vec<_> = found.windows(2).filter(|w| w[0].0 == w[1].0).collect();
    assert!(
        twice.is_empty(),
        "give one of each two another name with #[schema(as = ...)]: {twice:#?}"
    );
}

#[test]
fn answering_a_phi_review_is_described_as_it_is() {
    let spec: serde_json::Value =
        serde_json::from_str(&patina_server::openapi::spec_json()).unwrap();
    let fields = |path: &str| -> Vec<String> {
        let body = &spec["paths"][path]["post"]["requestBody"]["content"]["application/json"];
        let at = body["schema"]["$ref"].as_str().unwrap();
        let of = &spec.pointer(at.trim_start_matches('#')).unwrap()["properties"];
        of.as_object().unwrap().keys().cloned().collect()
    };
    let mut review = fields("/api/v1/projects/{p}/review/answer");
    review.sort();
    assert_eq!(review, ["answer", "key", "slide"]);
    let step = fields("/api/v1/projects/{p}/workflows/{w}/answer");
    assert!(step.contains(&"answers".to_owned()), "{step:?}");
}
