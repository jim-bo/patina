//! The server's own pages: the landing page, the HTML sign-in form and
//! sign-out, the theme folder, and the browser build at `/app/`.

use std::sync::Arc;

use patina_server::site::{SignInSite, SiteConfig, SiteLink};
use patina_server::{Config, Server, auth};

const PASSWORD: &str = "a good password";

struct T {
    url: String,
    server: Arc<Server>,
    _dir: tempfile::TempDir,
    _rt: tokio::runtime::Runtime,
}

fn start(cfg: impl FnOnce(&std::path::Path) -> Config) -> T {
    let dir = tempfile::tempdir().unwrap();
    let server = Arc::new(Server::new(cfg(dir.path())).unwrap());
    let hash = auth::hash_password(PASSWORD).unwrap();
    patina_server::wait(
        server
            .db
            .create_user("alice", "Alice Example", Some(&hash), false),
    )
    .unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let listener = rt
        .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
        .unwrap();
    let addr = listener.local_addr().unwrap();
    let app = patina_server::app(server.clone());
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
        server,
        _dir: dir,
        _rt: rt,
    }
}

fn plain(d: &std::path::Path) -> Config {
    Config {
        data_dir: d.join("data"),
        name: "Test".into(),
        ..Config::default()
    }
}

/// A browser build with an index page, next to the data folder.
fn with_web(d: &std::path::Path) -> Config {
    let web = d.join("web");
    std::fs::create_dir_all(&web).unwrap();
    std::fs::write(
        web.join("index.html"),
        "<!doctype html><html><head><title>Patina</title><link rel=\"icon\" href=\"/theme/favicon.svg\"></head><body><main>viewer</main></body></html>",
    )
    .unwrap();
    std::fs::write(web.join("app.wasm"), b"\0asm").unwrap();
    Config {
        web_dir: Some(web),
        ..plain(d)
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

    fn cookies(&self) -> Vec<&str> {
        self.headers
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case("set-cookie"))
            .map(|(_, v)| v.as_str())
            .collect()
    }

    /// The `name=value` of the Set-Cookie for `name`.
    fn cookie(&self, name: &str) -> Option<String> {
        self.cookies()
            .into_iter()
            .find(|c| c.starts_with(&format!("{name}=")))
            .map(|c| c.split(';').next().unwrap().to_owned())
    }

    /// The hidden form token in the page.
    fn csrf(&self) -> String {
        let at = self
            .body
            .find("name=\"csrf\" value=\"")
            .expect("a form token")
            + 19;
        self.body[at..].split('"').next().unwrap().to_owned()
    }
}

fn send(method: &str, url: &str, headers: &[(&str, &str)], form: Option<&str>) -> Reply {
    let a: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(0)
        .build()
        .into();
    let mut req = ureq::http::Request::builder().method(method).uri(url);
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    let resp = match form {
        Some(f) => a.run(
            req.header("content-type", "application/x-www-form-urlencoded")
                .body(f.to_owned())
                .unwrap(),
        ),
        None => a.run(req.body(()).unwrap()),
    };
    let mut resp = resp.unwrap();
    let headers = resp
        .headers()
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_str().unwrap_or("").to_owned()))
        .collect();
    Reply {
        status: resp.status().as_u16(),
        headers,
        body: resp.body_mut().read_to_string().unwrap_or_default(),
    }
}

fn get(url: &str, cookie: Option<&str>) -> Reply {
    match cookie {
        Some(c) => send("GET", url, &[("cookie", c)], None),
        None => send("GET", url, &[], None),
    }
}

fn enc(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

#[test]
fn landing_page_signs_in_with_a_password_form() {
    let t = start(with_web);
    let home = get(&format!("{}/", t.url), None);
    assert_eq!(home.status, 200);
    assert!(home.body.contains("autocomplete=\"current-password\""));
    assert!(
        home.body
            .contains("<form method=\"post\" action=\"/sign-in\">")
    );
    let csp = home.header("content-security-policy").unwrap();
    assert!(csp.contains("script-src 'self'") && csp.contains("frame-ancestors 'none'"));
    assert_eq!(home.header("x-frame-options"), Some("DENY"));
    let form = home.cookie("patina_form").expect("a form cookie");
    assert!(
        home.cookies()
            .iter()
            .any(|c| c.contains("HttpOnly") && c.contains("SameSite=Strict"))
    );
    let csrf = home.csrf();
    let url = format!("{}/sign-in", t.url);

    // Without the cookie's token (another site's form), nothing happens.
    let forged = send(
        "POST",
        &url,
        &[],
        Some(&format!(
            "login=alice&password={}&csrf={csrf}",
            enc(PASSWORD)
        )),
    );
    assert_eq!(forged.status, 403);
    assert!(forged.cookie("patina_session").is_none());
    // The right token from another origin is refused too.
    let other = send(
        "POST",
        &url,
        &[("cookie", &form), ("origin", "https://evil.example")],
        Some(&format!(
            "login=alice&password={}&csrf={csrf}",
            enc(PASSWORD)
        )),
    );
    assert_eq!(other.status, 403);

    // A wrong password shows the form again, with the login kept.
    let wrong = send(
        "POST",
        &url,
        &[("cookie", &form)],
        Some(&format!("login=alice&password=nope&csrf={csrf}")),
    );
    assert_eq!(wrong.status, 401);
    assert!(wrong.body.contains("Wrong login or password."));
    assert!(wrong.body.contains("value=\"alice\""));

    // The right one sets the session cookie and goes where it was asked,
    // but only on this server.
    let next = "/app/#project=p1&slide=s1";
    let ok = send(
        "POST",
        &url,
        &[("cookie", &form)],
        Some(&format!(
            "login=alice&password={}&csrf={csrf}&next={}",
            enc(PASSWORD),
            enc(next)
        )),
    );
    assert_eq!(ok.status, 303, "{}", ok.body);
    assert_eq!(ok.header("location"), Some(next));
    let session = ok.cookie("patina_session").expect("a session cookie");
    let api = get(&format!("{}/api/v1/me", t.url), Some(&session));
    assert_eq!(api.status, 200);
    assert!(api.body.contains("\"alice\""));
    let away = send(
        "POST",
        &url,
        &[("cookie", &form)],
        Some(&format!(
            "login=alice&password={}&csrf={csrf}&next={}",
            enc(PASSWORD),
            enc("//evil.example/")
        )),
    );
    assert_eq!(away.header("location"), Some("/"));

    // Signed in, the front page and the sign-in page go straight on.
    let both = format!("{form}; {session}");
    let r = get(&format!("{}/", t.url), Some(&both));
    assert_eq!((r.status, r.header("location")), (303, Some("/home")));
    let r = get(&format!("{}/sign-in?next=%2Fapp%2F", t.url), Some(&both));
    assert_eq!(r.header("location"), Some("/app/"));

    // The viewer's page keeps the site's header, with who is signed in
    // and a sign-out form that works.
    let app = get(&format!("{}/app/", t.url), Some(&both));
    assert!(
        app.body.contains("<header class=\"top app\">"),
        "{}",
        app.body
    );
    assert!(app.body.contains("/theme/app-frame.css"));
    assert!(app.body.contains("action=\"/sign-out\""));
    assert!(app.body.contains(&format!("value=\"{csrf}\"")));
    assert!(app.body.find("<header").unwrap() < app.body.find("<main>viewer").unwrap());
    assert_eq!(app.header("cache-control"), Some("no-store"));

    // Signing out ends the session.
    let out = send(
        "POST",
        &format!("{}/sign-out", t.url),
        &[("cookie", &both)],
        Some(&format!("csrf={csrf}")),
    );
    assert_eq!((out.status, out.header("location")), (303, Some("/")));
    assert!(
        out.cookies()
            .iter()
            .any(|c| c.starts_with("patina_session=;"))
    );
    assert_eq!(
        get(&format!("{}/api/v1/me", t.url), Some(&session)).status,
        401
    );
    let audit = patina_server::wait(t.server.db.audit_log(None, None, 50)).unwrap();
    let actions: Vec<&str> = audit.iter().map(|e| e.action.as_str()).collect();
    assert!(actions.contains(&"login") && actions.contains(&"logout"));
}

#[test]
fn the_browser_build_is_at_app() {
    let t = start(with_web);
    let r = get(&format!("{}/app", t.url), None);
    assert_eq!((r.status, r.header("location")), (303, Some("/app/")));
    let r = get(&format!("{}/app/", t.url), None);
    assert_eq!(r.status, 200);
    assert!(r.body.contains("<main>viewer</main>"));
    let r = get(&format!("{}/app/app.wasm", t.url), None);
    assert_eq!(r.header("content-type"), Some("application/wasm"));
    // The build is no longer at the root.
    assert_eq!(get(&format!("{}/app.wasm", t.url), None).status, 404);
}

#[test]
fn settings_and_a_theme_folder_brand_the_pages() {
    let theme = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(theme.path().join("templates")).unwrap();
    std::fs::write(
        theme.path().join("landing.md"),
        "Welcome to **the lab**.\n\n<b>raw</b>",
    )
    .unwrap();
    std::fs::write(theme.path().join("custom.css"), "body { color: red; }").unwrap();
    std::fs::write(theme.path().join("logo.png"), b"\x89PNG").unwrap();
    std::fs::write(
        theme.path().join("templates/sign-in.html"),
        "{% extends \"base.html\" %}{% block main %}<p id=custom>Custom sign-in for {{ site.name }}</p>{% endblock %}",
    )
    .unwrap();
    let dir = theme.path().to_path_buf();
    let t = start(move |d| Config {
        site: SiteConfig {
            name: Some("Example Pathology".into()),
            tagline: Some("Slides for the lab".into()),
            theme_dir: Some(dir),
            accent: Some("#8a4b2a".into()),
            notice: Some("Research use only.".into()),
            logo: "logo.png".into(),
            links: vec![SiteLink {
                label: "Help desk".into(),
                url: "https://help.example.org".into(),
            }],
            sign_in: SignInSite {
                title: "Welcome back".into(),
                ..Default::default()
            },
            ..Default::default()
        },
        ..with_web(d)
    });
    let home = get(&format!("{}/", t.url), None);
    let b = &home.body;
    assert!(b.contains("<title>Example Pathology</title>"));
    assert!(b.contains("<h1>Slides for the lab</h1>"));
    assert!(b.contains("<strong>the lab</strong>"));
    assert!(
        b.contains("&lt;b&gt;raw&lt;/b&gt;"),
        "HTML in landing.md is shown as text"
    );
    assert!(b.contains("Research use only."));
    // (MiniJinja escapes `/` in attributes as `&#x2f;`, which browsers read back.)
    assert!(b.contains("help.example.org") && b.contains(">Help desk</a>"));
    assert!(b.contains("/theme/custom.css"));
    assert!(b.contains("/theme/logo.png"));
    assert!(b.contains("Welcome back"));
    let css = get(&format!("{}/theme/vars.css", t.url), None);
    assert!(css.body.contains("--accent: #8a4b2a"));
    assert_eq!(
        get(&format!("{}/theme/custom.css", t.url), None).body,
        "body { color: red; }"
    );
    assert_eq!(
        get(&format!("{}/theme/logo.png", t.url), None).header("content-type"),
        Some("image/png")
    );
    // Built-in files still come through, and nothing outside the folder.
    assert_eq!(
        get(&format!("{}/theme/patina.css", t.url), None).status,
        200
    );
    assert_eq!(
        get(&format!("{}/theme/templates/sign-in.html", t.url), None).status,
        404
    );
    assert_eq!(
        get(&format!("{}/theme/%2e%2e/secret.css", t.url), None).status,
        404
    );
    // So is the viewer: its title, the logo, the notice, the accent.
    let app = get(&format!("{}/app/", t.url), None);
    let b = &app.body;
    assert!(b.contains("<title>Example Pathology</title>"), "{b}");
    assert!(b.contains("/theme/logo.png") && b.contains("Research use only."));
    assert!(b.contains("/theme/vars.css") && b.contains("/theme/custom.css"));
    assert!(!b.contains("/sign-out"), "nobody to sign out");
    // The device sign-in page is in the same frame.
    let dev = get(&format!("{}/device", t.url), None);
    assert!(dev.body.contains("Example Pathology"), "{}", dev.body);
    assert!(dev.body.contains("Research use only."));
    assert!(dev.body.contains("/theme/logo.png"));
    // A template in the theme folder replaces the built-in one.
    let s = get(&format!("{}/sign-in", t.url), None);
    assert!(
        s.body
            .contains("<p id=custom>Custom sign-in for Example Pathology</p>")
    );
}

#[test]
fn sign_in_methods_follow_the_settings() {
    // Passwords off and no providers: nothing to sign in with, but admins
    // can still ask for the password form.
    let t = start(|d| Config {
        auth: patina_server::oidc::AuthConfig {
            disable_passwords: true,
            ..Default::default()
        },
        site: SiteConfig {
            landing: false,
            ..Default::default()
        },
        ..plain(d)
    });
    let r = get(&format!("{}/", t.url), None);
    assert_eq!((r.status, r.header("location")), (303, Some("/sign-in")));
    let r = get(&format!("{}/sign-in", t.url), None);
    assert!(!r.body.contains("type=\"password\""));
    assert!(r.body.contains("no way to sign in from a browser"));
    let r = get(&format!("{}/sign-in?password", t.url), None);
    assert!(r.body.contains("type=\"password\""));
}

#[test]
fn an_unknown_method_in_the_order_is_refused_at_start() {
    let dir = tempfile::tempdir().unwrap();
    let r = Server::new(Config {
        site: SiteConfig {
            sign_in: SignInSite {
                order: vec!["hospital".into()],
                ..Default::default()
            },
            ..Default::default()
        },
        ..plain(dir.path())
    });
    assert!(r.is_err());
}

#[test]
fn patina_serve_signs_in_with_a_link() {
    let t = start(|d| Config {
        single_user: Some("me".into()),
        ..with_web(d)
    });
    let r = get(&format!("{}/", t.url), None);
    assert_eq!(r.status, 200);
    assert!(r.body.contains("Run <code>patina serve</code> again"));
    assert!(!r.body.contains("type=\"password\""));
    // The page script forwards an old `/#sign-in=` link to the viewer.
    let js = get(&format!("{}/theme/site.js", t.url), None);
    assert!(
        js.body
            .contains("location.replace(\"/app/\" + location.hash)")
    );
}

#[test]
fn the_documentation_is_at_docs() {
    let t = start(|d| {
        let docs = d.join("book");
        std::fs::create_dir_all(docs.join("reference")).unwrap();
        std::fs::write(docs.join("index.html"), "<title>Patina docs</title>").unwrap();
        std::fs::write(
            docs.join("reference/index.html"),
            "<title>Reference</title>",
        )
        .unwrap();
        Config {
            docs_dir: Some(docs),
            ..plain(d)
        }
    });
    let r = get(&format!("{}/docs", t.url), None);
    assert_eq!((r.status, r.header("location")), (303, Some("/docs/")));
    assert!(
        get(&format!("{}/docs/", t.url), None)
            .body
            .contains("Patina docs")
    );
    assert!(
        get(&format!("{}/docs/reference/", t.url), None)
            .body
            .contains("Reference")
    );
    // The pages link to it when [site] docs is not set.
    let home = get(&format!("{}/", t.url), None);
    assert!(home.body.contains(">Documentation</a>"));
    assert!(home.body.contains("&#x2f;docs&#x2f;") || home.body.contains("/docs/"));
}

/// Sign `login` in with the HTML form; returns the cookies to send.
fn sign_in(t: &T, login: &str) -> String {
    let page = get(&format!("{}/sign-in", t.url), None);
    let form = page.cookie("patina_form").unwrap();
    let ok = send(
        "POST",
        &format!("{}/sign-in", t.url),
        &[("cookie", &form)],
        Some(&format!(
            "login={login}&password={}&csrf={}",
            enc(PASSWORD),
            page.csrf()
        )),
    );
    assert_eq!(ok.status, 303, "{}", ok.body);
    format!("{form}; {}", ok.cookie("patina_session").unwrap())
}

#[test]
fn home_shows_what_to_do_next() {
    use patina_core::project::{NewSlide, ProjectStore};
    use patina_core::{GroupRole, PermissionLevel};
    use patina_remote::{ConnectOptions, ServerStore};
    let t = start(with_web);
    let db = &t.server.db;
    let hash = auth::hash_password(PASSWORD).unwrap();
    let bob = patina_server::wait(db.create_user("bob", "Bob", Some(&hash), false)).unwrap();
    let g = patina_server::wait(db.create_group("lab", "", PermissionLevel::ReadOnly)).unwrap();
    let alice = patina_server::wait(db.user_by_login("alice")).unwrap();
    patina_server::wait(db.set_member(g.id, alice.id, GroupRole::Member)).unwrap();
    let a = ServerStore::login(&t.url, "alice", PASSWORD, &ConnectOptions::default()).unwrap();
    let p = a.create_project("Biopsies", "Liver", Some("lab")).unwrap();
    let mut slides = Vec::new();
    for (name, uri) in [
        ("Case 1 H&E", "patina:demo"),
        ("Case 2 H&E", "patina:demo-multiplex"),
    ] {
        slides.push(
            pollster::block_on(a.add_slide(
                &p.info.id,
                NewSlide {
                    name: name.into(),
                    uri: uri.into(),
                    ..Default::default()
                },
            ))
            .unwrap(),
        );
    }

    // Nothing opened yet: projects and help, no "Continue".
    let h = a.home().unwrap();
    assert!(h.continue_with.is_none());
    assert_eq!(h.projects.len(), 1);
    assert_eq!(
        (h.projects[0].slides, h.projects[0].group.as_str()),
        (2, "lab")
    );
    assert!(h.help.mcp.ends_with("/mcp") && h.help.mcp.starts_with("http://"));
    assert!(h.admin.is_none());

    // The viewer reports opens; the newest is "Continue", the rest recent.
    pollster::block_on(a.slide_opened(&p.info.id, &slides[0])).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(1100));
    pollster::block_on(a.slide_opened(&p.info.id, &slides[1])).unwrap();
    let h = a.home().unwrap();
    let c = h.continue_with.as_ref().expect("continue");
    assert_eq!(
        (c.slide.as_str(), c.slide_name.as_str()),
        (slides[1].as_str(), "Case 2 H&E")
    );
    assert_eq!(h.recent.len(), 1);
    assert_eq!(h.recent[0].slide_name, "Case 1 H&E");
    assert!(h.projects[0].last_opened.is_some());
    // A slide that is not there, or a project bob can't see, is refused.
    assert!(pollster::block_on(a.slide_opened(&p.info.id, &"nope".to_owned())).is_err());
    let b = ServerStore::login(&t.url, "bob", PASSWORD, &ConnectOptions::default()).unwrap();
    assert!(pollster::block_on(b.slide_opened(&p.info.id, &slides[0])).is_err());
    let hb = b.home().unwrap();
    assert!(hb.projects.is_empty() && hb.continue_with.is_none());
    assert_eq!(
        patina_server::wait(db.recent_opens(bob.id)).unwrap().len(),
        0
    );

    // The page: signed in, / goes to /home, which links back into the viewer.
    let cookies = sign_in(&t, "alice");
    let r = get(&format!("{}/", t.url), Some(&cookies));
    assert_eq!((r.status, r.header("location")), (303, Some("/home")));
    let page = get(&format!("{}/home", t.url), Some(&cookies));
    assert_eq!(page.status, 200, "{}", page.body);
    let b = &page.body;
    assert!(b.contains("Welcome back, Alice Example"), "{b}");
    assert!(b.contains(">Continue</h2>") && b.contains("Case 2 H&amp;E"));
    assert!(
        b.contains(&format!("#project={}&slide={}", p.info.id, slides[1])),
        "{b}"
    );
    assert!(b.contains("Biopsies") && b.contains("Recent slides"));
    assert!(b.contains(&format!("/home/thumbnails/{}/{}", p.info.id, slides[1])));
    assert!(page.header("content-security-policy").is_some());
    // The server makes a cover the app has not made; strangers get nothing.
    let th = get(
        &format!("{}/home/thumbnails/{}/{}", t.url, p.info.id, slides[1]),
        Some(&cookies),
    );
    assert_eq!(th.header("content-type"), Some("image/png"));
    let bobs = sign_in(&t, "bob");
    let th = get(
        &format!("{}/home/thumbnails/{}/{}", t.url, p.info.id, slides[1]),
        Some(&bobs),
    );
    assert_eq!(th.status, 404);
    // Signed out, /home asks to sign in and comes back.
    let r = get(&format!("{}/home", t.url), None);
    assert_eq!(r.header("location"), Some("/sign-in?next=%2Fhome"));
    // The viewer's strip links home.
    assert!(
        get(&format!("{}/app/", t.url), Some(&cookies))
            .body
            .contains("href=\"/home\"")
    );
}

#[test]
fn home_says_which_slide_each_run_was_for() {
    use patina_core::PermissionLevel;
    use patina_core::project::{NewSlide, ProjectStore};
    use patina_remote::{ConnectOptions, ServerStore};
    let t = start(with_web);
    let db = &t.server.db;
    let g = patina_server::wait(db.create_group("lab", "", PermissionLevel::ReadOnly)).unwrap();
    let alice = patina_server::wait(db.user_by_login("alice")).unwrap();
    patina_server::wait(db.set_member(g.id, alice.id, patina_core::GroupRole::Member)).unwrap();
    let a = ServerStore::login(&t.url, "alice", PASSWORD, &ConnectOptions::default()).unwrap();
    let p = a
        .create_project("Biopsies", "", Some("lab"))
        .unwrap()
        .info
        .id;
    let add = |name: &str, uri: &str| {
        pollster::block_on(a.add_slide(
            &p,
            NewSlide {
                name: name.into(),
                uri: uri.into(),
                ..Default::default()
            },
        ))
        .unwrap()
    };
    let slides = [
        add("Case 1 H&E", "patina:demo"),
        add("Case 2 H&E", "patina:synthetic?size=2000x2000"),
    ];
    // The same model on two slides.
    for s in &slides {
        a.start_analysis(
            &p,
            s,
            serde_json::json!({ "detector": "nuclei-threshold", "rect": [0, 0, 640, 640] }),
        )
        .unwrap();
    }
    let jobs = a.home().unwrap().jobs;
    let names: Vec<_> = jobs.iter().map(|j| j.slide_name.as_deref()).collect();
    assert!(
        names.contains(&Some("Case 1 H&E")) && names.contains(&Some("Case 2 H&E")),
        "{names:?}"
    );
    let cookies = sign_in(&t, "alice");
    let page = get(&format!("{}/home", t.url), Some(&cookies)).body;
    let runs = page.split(">Analysis</h3>").nth(1).expect("the runs");
    let runs = runs.split("</ul>").next().unwrap();
    for (s, name) in slides.iter().zip(["Case 1 H&amp;E", "Case 2 H&amp;E"]) {
        assert!(
            runs.contains(&format!("#project={p}&slide={s}\">{name}</a>")),
            "{runs}"
        );
    }
    // A slide that is gone leaves its run, with nowhere to go.
    pollster::block_on(a.remove_slides(&p, &slides[..1])).unwrap();
    let page = get(&format!("{}/home", t.url), Some(&cookies)).body;
    let runs = page.split(">Analysis</h3>").nth(1).unwrap();
    let runs = runs.split("</ul>").next().unwrap();
    assert!(
        !runs.contains("Case 1") && runs.contains("Case 2"),
        "{runs}"
    );
}

#[test]
fn home_sections_follow_the_settings() {
    use patina_server::site::HomeSite;
    let t = start(|d| Config {
        site: SiteConfig {
            home: HomeSite {
                sections: vec!["help".into()],
            },
            ..Default::default()
        },
        ..with_web(d)
    });
    let cookies = sign_in(&t, "alice");
    let b = get(&format!("{}/home", t.url), Some(&cookies)).body;
    assert!(
        b.contains(">Help</h2>") && !b.contains(">Projects</h2>"),
        "{b}"
    );
    // A section that does not exist stops the server at start.
    let dir = tempfile::tempdir().unwrap();
    let e = Server::new(Config {
        site: SiteConfig {
            home: HomeSite {
                sections: vec!["news".into()],
            },
            ..Default::default()
        },
        ..plain(dir.path())
    })
    .err()
    .expect("refused");
    assert!(e.to_string().contains("news"), "{e}");
}

/// A server with terms of use (`[site.terms]`) in a theme folder.
fn with_terms(d: &std::path::Path, version: &str) -> Config {
    let theme = d.join("theme");
    std::fs::create_dir_all(&theme).unwrap();
    std::fs::write(
        theme.join("terms.md"),
        "# Rules\n\nUse **{{ site.name }}** for approved work only. (v{{ terms.version }})\n",
    )
    .unwrap();
    Config {
        site: SiteConfig {
            name: Some("Lab Server".into()),
            theme_dir: Some(theme),
            terms: patina_server::site::TermsSite {
                version: Some(version.into()),
                intro: Some("Please read these before you start.".into()),
                ..Default::default()
            },
            ..Default::default()
        },
        ..plain(d)
    }
}

/// A JSON call to the API with a bearer token.
fn api(
    method: &str,
    url: &str,
    token: &str,
    body: Option<serde_json::Value>,
) -> (u16, serde_json::Value) {
    let a: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .build()
        .into();
    let req = ureq::http::Request::builder()
        .method(method)
        .uri(url)
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/json");
    let mut resp = a
        .run(
            req.body(body.map(|b| b.to_string()).unwrap_or_default())
                .unwrap(),
        )
        .unwrap();
    let text = resp.body_mut().read_to_string().unwrap_or_default();
    (
        resp.status().as_u16(),
        serde_json::from_str(&text).unwrap_or(serde_json::Value::Null),
    )
}

fn api_login(t: &T) -> String {
    let (s, v) = api(
        "POST",
        &format!("{}/api/v1/auth/login", t.url),
        "",
        Some(serde_json::json!({ "login": "alice", "password": PASSWORD })),
    );
    assert_eq!(s, 200, "{v}");
    v["token"].as_str().unwrap().to_owned()
}

#[test]
fn terms_are_accepted_before_anything_else_through_the_api() {
    let t = start(|d| with_terms(d, "2026-12"));
    let token = api_login(&t);
    let u = &t.url;

    // The server says it has terms, and what they say (values filled in).
    let (_, info) = api("GET", &format!("{u}/api/v1/server"), &token, None);
    assert_eq!(info["terms"]["version"], "2026-12");
    let (s, terms) = api("GET", &format!("{u}/api/v1/terms"), "", None);
    assert_eq!(s, 200);
    assert!(
        terms["html"]
            .as_str()
            .unwrap()
            .contains("<strong>Lab Server</strong>")
    );
    assert!(terms["markdown"].as_str().unwrap().contains("(v2026-12)"));

    // Until they are accepted, only who-am-I and the terms work.
    let (s, err) = api("GET", &format!("{u}/api/v1/projects"), &token, None);
    assert_eq!(s, 403);
    assert_eq!(err["error"], "terms_required");
    let (s, me) = api("GET", &format!("{u}/api/v1/me"), &token, None);
    assert_eq!(s, 200);
    assert_eq!(me["terms"]["version"], "2026-12");
    assert!(me["terms"].get("accepted_at").is_none());

    // Accepting an older version is refused: the person has not seen these.
    let (s, _) = api(
        "POST",
        &format!("{u}/api/v1/terms/accept"),
        &token,
        Some(serde_json::json!({ "version": "2026-01" })),
    );
    assert_eq!(s, 409);
    let (s, _) = api(
        "POST",
        &format!("{u}/api/v1/terms/accept"),
        &token,
        Some(serde_json::json!({ "version": "2026-12" })),
    );
    assert_eq!(s, 204);
    let (s, _) = api("GET", &format!("{u}/api/v1/projects"), &token, None);
    assert_eq!(s, 200);
    let (_, me) = api("GET", &format!("{u}/api/v1/me"), &token, None);
    assert!(me["terms"]["accepted_at"].is_string());

    // It is in the audit log, once.
    let alice = patina_server::wait(t.server.db.user_by_login("alice")).unwrap();
    patina_server::wait(t.server.db.set_admin(alice.id, true, None)).unwrap();
    let (_, log) = api("GET", &format!("{u}/api/v1/audit"), &token, None);
    let accepts: Vec<_> = log
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["action"] == "terms-accept")
        .collect();
    assert_eq!(accepts.len(), 1, "{log}");
}

#[test]
fn the_web_asks_for_the_terms_after_sign_in() {
    let t = start(|d| Config {
        web_dir: with_web(d).web_dir,
        ..with_terms(d, "1")
    });
    let cookie = sign_in(&t, "alice");

    // Home and the viewer both send you to the terms first.
    let home = get(&format!("{}/home", t.url), Some(&cookie));
    assert_eq!(home.status, 303);
    assert_eq!(home.header("location"), Some("/terms?next=%2Fhome"));
    let app = get(&format!("{}/app/", t.url), Some(&cookie));
    assert_eq!(app.header("location"), Some("/terms?next=%2Fapp%2F"));

    let page = get(&format!("{}/terms?next=%2Fhome", t.url), Some(&cookie));
    assert_eq!(page.status, 200);
    assert!(
        page.body.contains("<strong>Lab Server</strong>"),
        "{}",
        page.body
    );
    assert!(page.body.contains("Please read these before you start."));
    assert!(page.body.contains(">Accept</button>"));

    // A post without the page's token is refused.
    let bad = send(
        "POST",
        &format!("{}/terms", t.url),
        &[("cookie", &cookie)],
        Some("csrf=wrong&version=1&next=%2Fhome"),
    );
    assert_eq!(bad.status, 403);

    let ok = send(
        "POST",
        &format!("{}/terms", t.url),
        &[("cookie", &cookie)],
        Some(&format!("csrf={}&version=1&next=%2Fhome", page.csrf())),
    );
    assert_eq!(ok.status, 303, "{}", ok.body);
    assert_eq!(ok.header("location"), Some("/home"));
    assert_eq!(get(&format!("{}/home", t.url), Some(&cookie)).status, 200);

    // Afterwards the page shows when, with no button; the footer links it.
    let again = get(&format!("{}/terms", t.url), Some(&cookie));
    assert!(again.body.contains("You accepted these terms on"));
    assert!(!again.body.contains(">Accept</button>"));
    assert!(again.body.contains("<a href=\"/terms\">Terms of use</a>"));

    // Signed out, anyone can read them.
    let public = get(&format!("{}/terms", t.url), None);
    assert_eq!(public.status, 200);
    assert!(!public.body.contains(">Accept</button>"));
}

#[test]
fn terms_need_their_file() {
    let d = tempfile::tempdir().unwrap();
    let mut cfg = with_terms(d.path(), "1");
    std::fs::remove_file(d.path().join("theme/terms.md")).unwrap();
    cfg.data_dir = d.path().join("data");
    let err = Server::new(cfg)
        .err()
        .expect("refused at start")
        .to_string();
    assert!(err.contains("terms.md"), "{err}");
}
