//! Single sign-on: the broker endpoints, device sign-in, and the whole
//! flow against a real Keycloak.
//!
//! The Keycloak tests run when `PATINA_TEST_KEYCLOAK` is set to a Keycloak
//! base URL (such as `http://127.0.0.1:8180`) that has imported
//! `tests/keycloak/patina-realm.json`; CI starts one in a container on
//! Linux. Without it they print a note and pass.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use patina_core::{GroupRole, PermissionLevel};
use patina_remote::ConnectOptions;
use patina_remote::sso::{BrowserSignIn, DeviceSignIn};
use patina_server::oidc::{AuthConfig, MapRule, ProviderConfig};
use patina_server::{Config, Server, auth};
use serde_json::Value;

const PASSWORD: &str = "a long password";

fn start(cfg: Config) -> patina_server::Background {
    patina_server::spawn(Arc::new(Server::new(cfg).unwrap())).unwrap()
}

fn config(data: &Path, auth: AuthConfig) -> Config {
    Config {
        data_dir: data.to_path_buf(),
        name: "SSO test".into(),
        auth,
        ..Config::default()
    }
}

/// A browser enough for these tests: follows redirects, keeps cookies
/// (by host, ignoring paths), and can post a form.
struct Browser {
    agent: ureq::Agent,
    cookies: HashMap<String, HashMap<String, String>>,
}

struct Page {
    url: String,
    status: u16,
    body: String,
}

impl Browser {
    fn new() -> Self {
        Self {
            agent: ureq::Agent::config_builder()
                .http_status_as_error(false)
                .max_redirects(0)
                .build()
                .into(),
            cookies: HashMap::new(),
        }
    }

    fn host(url: &str) -> String {
        url.split('/').nth(2).unwrap_or_default().to_owned()
    }

    fn cookie_header(&self, url: &str) -> Option<String> {
        let c = self.cookies.get(&Self::host(url))?;
        (!c.is_empty()).then(|| {
            c.iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join("; ")
        })
    }

    fn cookie(&self, url: &str, name: &str) -> Option<String> {
        self.cookies.get(&Self::host(url))?.get(name).cloned()
    }

    fn keep(&mut self, url: &str, r: &ureq::http::Response<ureq::Body>) {
        let jar = self.cookies.entry(Self::host(url)).or_default();
        for v in r.headers().get_all("set-cookie") {
            let v = v.to_str().unwrap_or_default();
            let first = v.split(';').next().unwrap_or_default();
            let Some((k, val)) = first.split_once('=') else {
                continue;
            };
            let gone = val.is_empty() || v.to_ascii_lowercase().contains("max-age=0");
            if gone {
                jar.remove(k.trim());
            } else {
                jar.insert(k.trim().to_owned(), val.to_owned());
            }
        }
    }

    fn resolve(base: &str, loc: &str) -> String {
        if loc.contains("://") {
            loc.to_owned()
        } else {
            let origin: String = base.split('/').take(3).collect::<Vec<_>>().join("/");
            format!("{origin}{loc}")
        }
    }

    /// GET `url` and follow redirects.
    fn get(&mut self, url: &str) -> Page {
        self.follow(url, None)
    }

    fn follow(&mut self, url: &str, mut form: Option<Vec<(String, String)>>) -> Page {
        let mut url = url.to_owned();
        for _ in 0..20 {
            let cookie = self.cookie_header(&url);
            let mut r = match form.take() {
                Some(f) => {
                    let mut req = self.agent.post(&url);
                    if let Some(c) = &cookie {
                        req = req.header("Cookie", c);
                    }
                    req.send_form(f.iter().map(|(k, v)| (k.as_str(), v.as_str())))
                }
                None => {
                    let mut req = self.agent.get(&url);
                    if let Some(c) = &cookie {
                        req = req.header("Cookie", c);
                    }
                    req.call()
                }
            }
            .unwrap_or_else(|e| panic!("{url}: {e}"));
            self.keep(&url, &r);
            let status = r.status().as_u16();
            if (300..400).contains(&status) {
                let loc = r.headers()["location"].to_str().unwrap().to_owned();
                url = Self::resolve(&url, &loc);
                continue;
            }
            let body = r.body_mut().read_to_string().unwrap_or_default();
            return Page { url, status, body };
        }
        panic!("too many redirects");
    }

    fn post(&mut self, url: &str, form: &[(&str, &str)]) -> Page {
        let f = form
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        self.follow(url, Some(f))
    }

    /// If `page` is Keycloak's login form, sign in as `user`.
    fn keycloak_login(&mut self, page: Page, user: &str, password: &str) -> Page {
        let Some(at) = page.body.find("id=\"kc-form-login\"") else {
            return page;
        };
        let rest = &page.body[at..];
        let a = rest.find("action=\"").expect("form action") + 8;
        let action = rest[a..a + rest[a..].find('"').unwrap()].replace("&amp;", "&");
        let action = Self::resolve(&page.url, &action);
        self.post(
            &action,
            &[
                ("username", user),
                ("password", password),
                ("credentialId", ""),
            ],
        )
    }
}

// ---- without an identity provider ----

#[test]
fn server_lists_no_providers_by_default() {
    let d = tempfile::tempdir().unwrap();
    let t = start(config(d.path(), AuthConfig::default()));
    let info = patina_remote::server_info(&t.url, &ConnectOptions::default()).unwrap();
    assert_eq!(info.sign_in, ["password"]);
    assert!(info.providers.is_empty());
}

#[test]
fn bad_provider_config_stops_the_server() {
    let d = tempfile::tempdir().unwrap();
    let mut p = provider("kc", "http://127.0.0.1:9/realms/x");
    p.client_secret = None;
    let r = Server::new(config(
        d.path(),
        AuthConfig {
            oidc: vec![p],
            ..Default::default()
        },
    ));
    assert!(r.is_err());
}

#[test]
fn broker_refuses_bad_requests() {
    let d = tempfile::tempdir().unwrap();
    // The issuer is never reached: every request below is refused first.
    let t = start(config(
        d.path(),
        AuthConfig {
            oidc: vec![provider("kc", "http://127.0.0.1:9/realms/x")],
            ..Default::default()
        },
    ));
    let info = patina_remote::server_info(&t.url, &ConnectOptions::default()).unwrap();
    assert_eq!(info.sign_in, ["password", "oidc"]);
    assert_eq!(info.providers[0].id, "kc");
    let mut b = Browser::new();
    let auth = format!("{}/api/v1/auth/oidc/kc/authorize", t.url);
    // Unknown provider.
    assert_eq!(
        b.get(&format!("{}/api/v1/auth/oidc/nope/authorize", t.url))
            .status,
        404
    );
    // Not a loopback redirect, or no PKCE.
    for q in [
        "redirect_uri=http://evil.example:8000/cb&code_challenge=E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM&code_challenge_method=S256&state=s",
        "redirect_uri=http://localhost:8000/cb&code_challenge=E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM&code_challenge_method=S256&state=s",
        "redirect_uri=http://127.0.0.1:8000/cb&state=s",
        "redirect_uri=http://127.0.0.1:8000/cb&code_challenge=abc&code_challenge_method=plain&state=s",
    ] {
        let p = b.get(&format!(
            "{auth}?{}",
            q.replace(':', "%3A").replace('/', "%2F")
        ));
        assert_eq!(p.status, 400, "{q}: {}", p.body);
    }
    // A device code that was never issued.
    assert_eq!(b.get(&format!("{auth}?device=BCDF-GHJK")).status, 400);
    // The identity provider is down: a clear error, not a hang.
    let p = b.get(&auth);
    assert_eq!(p.status, 502, "{}", p.body);
    assert!(p.body.contains("could not reach kc"), "{}", p.body);
    // A callback with no matching sign-in.
    let p = b.get(&format!(
        "{}/api/v1/auth/oidc/callback?code=x&state=y",
        t.url
    ));
    assert_eq!(p.status, 400);
    // The token endpoint.
    let p = b.post(
        &format!("{}/api/v1/auth/token", t.url),
        &[
            ("grant_type", "authorization_code"),
            ("code", "nope"),
            ("code_verifier", "x"),
            ("redirect_uri", "http://127.0.0.1:1/"),
        ],
    );
    assert_eq!(p.status, 400);
    assert!(p.body.contains("invalid_grant"));
    let p = b.post(
        &format!("{}/api/v1/auth/token", t.url),
        &[("grant_type", "password")],
    );
    assert!(p.body.contains("unsupported_grant_type"));
}

fn add_user(server: &Server, login: &str) {
    let hash = auth::hash_password(PASSWORD).unwrap();
    patina_server::wait(server.db.create_user(login, login, Some(&hash), false)).unwrap();
}

#[test]
fn device_sign_in_with_a_password() {
    let d = tempfile::tempdir().unwrap();
    let t = start(config(d.path(), AuthConfig::default()));
    add_user(&t.server, "dana");
    let opts = ConnectOptions::default();

    let mut dev = DeviceSignIn::start(&t.url, "agent on build box", &opts).unwrap();
    assert_eq!(dev.user_code.len(), 9);
    assert!(dev.verification_uri.ends_with("/device"));
    assert!(dev.poll().unwrap().is_none(), "nobody has approved yet");

    let mut b = Browser::new();
    let p = b.get(&dev.verification_uri);
    assert!(p.body.contains("Code shown by the tool"));
    // Typed in lower case with a space: still found. The page names the tool.
    let p = b.get(&format!(
        "{}?code={}",
        dev.verification_uri,
        dev.user_code.to_lowercase().replace('-', "+")
    ));
    assert!(p.body.contains("agent on build box"), "{}", p.body);
    assert!(p.body.contains("127.0.0.1"));
    // A wrong password does not approve.
    let p = b.post(
        &dev.verification_uri,
        &[
            ("user_code", &dev.user_code),
            ("action", "approve"),
            ("login", "dana"),
            ("password", "wrong password"),
        ],
    );
    assert_eq!(p.status, 401);
    std::thread::sleep(dev.interval());
    assert!(dev.poll().unwrap().is_none());
    let p = b.post(
        &dev.verification_uri,
        &[
            ("user_code", &dev.user_code),
            ("action", "approve"),
            ("login", "dana"),
            ("password", PASSWORD),
        ],
    );
    assert!(p.body.contains("signed in as <b>dana</b>"), "{}", p.body);
    std::thread::sleep(dev.interval());
    let store = dev.poll().unwrap().expect("approved");
    assert_eq!(store.login_name(), "dana");
    // The code works once.
    std::thread::sleep(Duration::from_secs(5));
    assert!(dev.poll().is_err());

    let log = patina_server::wait(t.server.db.audit_log(None, None, 100)).unwrap();
    assert!(
        log.iter()
            .any(|e| e.action == "device_approve" && e.actor == "dana")
    );
}

#[test]
fn device_sign_in_can_be_refused_and_polls_are_paced() {
    let d = tempfile::tempdir().unwrap();
    let t = start(config(d.path(), AuthConfig::default()));
    let mut dev = DeviceSignIn::start(&t.url, "", &ConnectOptions::default()).unwrap();
    assert!(dev.poll().unwrap().is_none());
    // Polling again at once is told to slow down, which pauses longer.
    let before = dev.interval();
    assert!(dev.poll().unwrap().is_none());
    assert!(dev.interval() > before);
    let mut b = Browser::new();
    let p = b.post(
        &dev.verification_uri,
        &[("user_code", &dev.user_code), ("action", "deny")],
    );
    assert!(p.body.contains("will not be signed in"));
    std::thread::sleep(dev.interval());
    let e = dev.poll().err().unwrap();
    assert!(e.to_string().contains("refused"), "{e}");
}

#[test]
fn passwords_can_be_turned_off_except_for_admins() {
    let d = tempfile::tempdir().unwrap();
    let t = start(config(
        d.path(),
        AuthConfig {
            disable_passwords: true,
            oidc: vec![provider("kc", "http://127.0.0.1:9/realms/x")],
            ..Default::default()
        },
    ));
    add_user(&t.server, "erin");
    let hash = auth::hash_password(PASSWORD).unwrap();
    patina_server::wait(t.server.db.create_user("root", "Root", Some(&hash), true)).unwrap();
    let opts = ConnectOptions::default();
    let info = patina_remote::server_info(&t.url, &opts).unwrap();
    assert_eq!(info.sign_in, ["oidc"]);
    let e = patina_remote::ServerStore::login(&t.url, "erin", PASSWORD, &opts)
        .err()
        .unwrap();
    assert!(e.to_string().contains("single sign-on"), "{e}");
    // The break-glass administrator still can.
    patina_remote::ServerStore::login(&t.url, "root", PASSWORD, &opts).unwrap();
}

// ---- against Keycloak ----

fn keycloak() -> Option<String> {
    let url = std::env::var("PATINA_TEST_KEYCLOAK").ok()?;
    Some(url.trim_end_matches('/').to_owned())
}

macro_rules! need_keycloak {
    () => {
        match keycloak() {
            Some(k) => k,
            None => {
                eprintln!("PATINA_TEST_KEYCLOAK is not set: skipping the Keycloak test");
                return;
            }
        }
    };
}

fn provider(id: &str, issuer: &str) -> ProviderConfig {
    ProviderConfig {
        id: id.into(),
        label: "Sign in with Keycloak".into(),
        issuer: issuer.into(),
        client_id: "patina-server".into(),
        client_secret: Some("patina-test-secret".into()),
        client_secret_file: None,
        scopes: vec!["openid".into(), "profile".into(), "email".into()],
        username_claim: "preferred_username".into(),
        name_claim: "name".into(),
        groups_claim: "groups".into(),
        allow_signup: true,
        required_groups: Vec::new(),
        allowed_emails: Vec::new(),
        allowed_emails_help: String::new(),
        admins: Vec::new(),
        one_account_per_email: false,
        signed_out_url: String::new(),
        sync_on_login: true,
        ca_file: None,
        map: Vec::new(),
    }
}

fn rule(claim: &str, group: &str, role: &str) -> MapRule {
    MapRule {
        claim: Some(claim.into()),
        group: Some(group.into()),
        role: Some(role.into()),
        ..Default::default()
    }
}

/// The Keycloak provider with the mapping the tests expect.
fn mapped(kc: &str) -> ProviderConfig {
    let mut p = provider("kc", &format!("{kc}/realms/patina"));
    p.map = vec![
        rule("pathology-readers", "pathology", "member"),
        rule("pathology-leads", "pathology", "owner"),
        MapRule {
            claim_prefix: Some("study-".into()),
            group: Some("Study {suffix}".into()),
            create: true,
            level: Some("read-annotate".into()),
            ..Default::default()
        },
        MapRule {
            claim: Some("patina-admins".into()),
            admin: true,
            ..Default::default()
        },
    ];
    p
}

fn kc_server(data: &Path, providers: Vec<ProviderConfig>) -> patina_server::Background {
    let t = start(config(
        data,
        AuthConfig {
            oidc: providers,
            ..Default::default()
        },
    ));
    for g in ["pathology", "manual"] {
        if patina_server::wait(t.server.db.group_by_name(g)).is_err() {
            patina_server::wait(
                t.server
                    .db
                    .create_group(g, "", PermissionLevel::ReadAnnotate),
            )
            .unwrap();
        }
    }
    t
}

/// The desktop flow: loopback redirect with PKCE, through Keycloak's login
/// form, back to the app with a one-time code.
fn desktop_sign_in(
    url: &str,
    provider: &str,
    user: &str,
    password: &str,
) -> patina_core::Result<patina_remote::ServerStore> {
    let sign_in = BrowserSignIn::start(url, provider, &ConnectOptions::default()).unwrap();
    let open = sign_in.url.clone();
    let app = std::thread::spawn(move || sign_in.finish(Duration::from_secs(60)));
    let mut b = Browser::new();
    let page = b.get(&open);
    let page = b.keycloak_login(page, user, password);
    assert!(
        page.url.contains("/patina-sign-in"),
        "the browser should end at the app's loopback address, not {}: {}",
        page.url,
        page.body
    );
    app.join().unwrap()
}

fn groups_of(store: &patina_remote::ServerStore) -> Vec<(String, GroupRole)> {
    let mut g: Vec<_> = store
        .me()
        .groups
        .iter()
        .map(|m| (m.group.name.clone(), m.role))
        .collect();
    g.sort_by(|a, b| a.0.cmp(&b.0));
    g
}

#[test]
fn keycloak_desktop_sign_in_maps_groups() {
    let kc = need_keycloak!();
    let d = tempfile::tempdir().unwrap();
    let t = kc_server(d.path(), vec![mapped(&kc)]);

    let alice = desktop_sign_in(&t.url, "kc", "alice", "alice-password").unwrap();
    assert_eq!(alice.login_name(), "alice");
    assert_eq!(alice.me().user.display_name, "Alice Reader");
    assert!(!alice.me().user.admin);
    assert_eq!(
        groups_of(&alice),
        [
            ("Study lung".to_owned(), GroupRole::Member),
            ("pathology".to_owned(), GroupRole::Member),
        ]
    );
    let lung = patina_server::wait(t.server.db.group_by_name("Study lung")).unwrap();
    assert_eq!(lung.level, PermissionLevel::ReadAnnotate);

    let bob = desktop_sign_in(&t.url, "kc", "bob", "bob-password").unwrap();
    assert!(bob.me().user.admin, "patina-admins maps to administrator");
    assert_eq!(
        groups_of(&bob),
        [("pathology".to_owned(), GroupRole::Owner)]
    );

    // Signing in again finds the same user, by issuer and subject.
    let again = desktop_sign_in(&t.url, "kc", "alice", "alice-password").unwrap();
    assert_eq!(again.me().user.id, alice.me().user.id);

    let log = patina_server::wait(t.server.db.audit_log(None, None, 200)).unwrap();
    for action in [
        "user_create",
        "group_create",
        "member_set",
        "user_admin",
        "login",
    ] {
        assert!(
            log.iter().any(|e| e.action == action),
            "no {action} in the audit log"
        );
    }
}

#[test]
fn keycloak_sync_on_login_keeps_hand_made_memberships() {
    let kc = need_keycloak!();
    let d = tempfile::tempdir().unwrap();
    {
        let t = kc_server(d.path(), vec![mapped(&kc)]);
        let alice = desktop_sign_in(&t.url, "kc", "alice", "alice-password").unwrap();
        let id = alice.me().user.id;
        // An administrator adds alice to a group by hand, and changes her
        // role in a mapped one: both are now hand-made.
        let manual = patina_server::wait(t.server.db.group_by_name("manual")).unwrap();
        patina_server::wait(t.server.db.set_member(manual.id, id, GroupRole::Member)).unwrap();
        let path = patina_server::wait(t.server.db.group_by_name("pathology")).unwrap();
        patina_server::wait(t.server.db.set_member(path.id, id, GroupRole::Owner)).unwrap();
    }
    // The site drops the study rule. Signing in again removes the
    // membership the mapping made and keeps the hand-made ones.
    let mut p = mapped(&kc);
    p.map.retain(|r| r.claim_prefix.is_none());
    let t = kc_server(d.path(), vec![p]);
    let alice = desktop_sign_in(&t.url, "kc", "alice", "alice-password").unwrap();
    assert_eq!(
        groups_of(&alice),
        [
            ("manual".to_owned(), GroupRole::Member),
            ("pathology".to_owned(), GroupRole::Owner),
        ]
    );
}

#[test]
fn keycloak_refusals() {
    let kc = need_keycloak!();
    let d = tempfile::tempdir().unwrap();
    let mut strict = provider("strict", &format!("{kc}/realms/patina"));
    strict.required_groups = vec!["pathology-leads".into()];
    let mut closed = provider("closed", &format!("{kc}/realms/patina"));
    closed.allow_signup = false;
    let mut listed = provider("listed", &format!("{kc}/realms/patina"));
    listed.allowed_emails = vec!["@hospital.org".into(), "bob@example.org".into()];
    listed.allowed_emails_help = "Write to help@example.org.".into();
    let t = kc_server(d.path(), vec![mapped(&kc), strict, closed, listed]);

    // Neither the address nor its institution is listed.
    let e = desktop_sign_in(&t.url, "listed", "alice", "alice-password")
        .err()
        .unwrap()
        .to_string();
    assert!(e.contains("alice@example.org can't sign in here"), "{e}");
    assert!(e.contains("Write to help@example.org."), "{e}");
    assert!(!patina_server::wait(t.server.db.login_exists("alice")).unwrap());
    // Listed by address.
    desktop_sign_in(&t.url, "listed", "bob", "bob-password").unwrap();

    // Not in a required group.
    let e = desktop_sign_in(&t.url, "strict", "alice", "alice-password")
        .err()
        .unwrap();
    assert!(e.to_string().contains("not in a group allowed"), "{e}");
    // In one.
    desktop_sign_in(&t.url, "strict", "bob", "bob-password").unwrap();
    // No sign-up: carol has no account yet.
    let e = desktop_sign_in(&t.url, "closed", "carol", "carol-password")
        .err()
        .unwrap();
    assert!(e.to_string().contains("no Patina account"), "{e}");
    // A user disabled in Patina cannot sign in through the provider.
    let carol = desktop_sign_in(&t.url, "kc", "carol", "carol-password").unwrap();
    patina_server::wait(t.server.db.set_disabled(carol.me().user.id, true)).unwrap();
    let e = desktop_sign_in(&t.url, "kc", "carol", "carol-password")
        .err()
        .unwrap();
    assert!(e.to_string().contains("disabled"), "{e}");
    // Groups the server does not have are skipped, not created.
    assert!(patina_server::wait(t.server.db.group_by_name("patina-admins")).is_err());
}

#[test]
fn keycloak_one_time_codes_and_binding() {
    let kc = need_keycloak!();
    let d = tempfile::tempdir().unwrap();
    let t = kc_server(d.path(), vec![mapped(&kc)]);

    // Run the desktop flow by hand to see the one-time code.
    let verifier = "a-verifier-that-is-long-enough-for-pkce-rules-0123456789";
    let challenge = patina_server::sso::s256(verifier);
    let redirect = "http://127.0.0.1:9/cb";
    let start = format!(
        "{}/api/v1/auth/oidc/kc/authorize?redirect_uri={}&code_challenge={challenge}&code_challenge_method=S256&state=st&client=test",
        t.url, "http%3A%2F%2F127.0.0.1%3A9%2Fcb"
    );
    let mut b = Browser::new();
    // Stop before the loopback address (nothing listens on port 9).
    let mut b2 = Browser::new();
    let first = b.get(&start);
    let first = b.keycloak_login_until_loopback(first, "alice", "alice-password");
    let code = first
        .split("code=")
        .nth(1)
        .unwrap()
        .split('&')
        .next()
        .unwrap()
        .to_owned();
    assert!(first.contains("state=st"));
    let token = |b: &mut Browser, verifier: &str| {
        b.post(
            &format!("{}/api/v1/auth/token", t.url),
            &[
                ("grant_type", "authorization_code"),
                ("code", &code),
                ("code_verifier", verifier),
                ("redirect_uri", redirect),
            ],
        )
    };
    // The wrong verifier spends the code; it is gone after any use.
    let p = token(&mut b2, "the-wrong-verifier-the-wrong-verifier-the-wrong");
    assert!(p.body.contains("invalid_grant"), "{}", p.body);
    let p = token(&mut b2, verifier);
    assert!(p.body.contains("invalid_grant"), "{}", p.body);

    // Login CSRF: someone else's callback link does not sign this browser in.
    let mut attacker = Browser::new();
    let p = attacker.get(&format!("{}/api/v1/auth/oidc/kc/authorize", t.url));
    let link = attacker.keycloak_login_link(p, "carol", "carol-password");
    let mut victim = Browser::new();
    let p = victim.get(&link);
    assert_eq!(p.status, 400);
    assert!(p.body.contains("another browser"), "{}", p.body);
    assert!(victim.cookie(&t.url, "patina_session").is_none());
}

#[test]
fn keycloak_browser_and_device_sign_in() {
    let kc = need_keycloak!();
    let d = tempfile::tempdir().unwrap();
    let t = kc_server(d.path(), vec![mapped(&kc)]);

    // The browser build: ends at / with the HttpOnly session cookie, and /
    // sends someone signed in on to their Home page.
    let mut b = Browser::new();
    let p = b.get(&format!(
        "{}/api/v1/auth/oidc/kc/authorize?client=web",
        t.url
    ));
    let p = b.keycloak_login(p, "alice", "alice-password");
    assert_eq!(p.url, format!("{}/home", t.url));
    let session = b.cookie(&t.url, "patina_session").expect("session cookie");
    let me: Value = ureq::get(&format!("{}/api/v1/me", t.url))
        .header("Cookie", &format!("patina_session={session}"))
        .call()
        .unwrap()
        .body_mut()
        .read_to_string()
        .map(|s| serde_json::from_str(&s).unwrap())
        .unwrap();
    assert_eq!(me["user"]["login"], "alice");

    // From the sign-in page: back to where it started (`next`), here an
    // API path so the answer shows who is signed in. Keycloak remembers
    // alice, so there is no form this time.
    let p = b.get(&format!(
        "{}/api/v1/auth/oidc/kc/authorize?client=web&next=%2Fapi%2Fv1%2Fme",
        t.url
    ));
    assert_eq!(p.url, format!("{}/api/v1/me", t.url));
    assert!(p.body.contains("\"alice\""), "{}", p.body);

    // A headless tool: a device code, approved through Keycloak in a
    // browser (the same one, already signed in to Keycloak).
    let opts = ConnectOptions::default();
    let mut dev = DeviceSignIn::start(&t.url, "patina --headless", &opts).unwrap();
    let p = b.get(&dev.verification_uri_complete);
    assert!(p.body.contains("patina --headless"));
    let at = p
        .body
        .find("/api/v1/auth/oidc/kc/authorize?device=")
        .unwrap();
    let href = &p.body[at..at + p.body[at..].find('"').unwrap()];
    let p = b.get(&format!("{}{href}", t.url));
    let p = b.keycloak_login(p, "alice", "alice-password");
    assert!(p.body.contains("signed in as <b>alice</b>"), "{}", p.body);
    let store = dev.poll().unwrap().expect("approved");
    assert_eq!(store.login_name(), "alice");
}

impl Browser {
    /// Like [`Browser::keycloak_login`], but stop at the redirect to the
    /// app's loopback address and return it.
    fn keycloak_login_until_loopback(&mut self, page: Page, user: &str, password: &str) -> String {
        self.login_until(page, user, password, |loc| {
            loc.starts_with("http://127.0.0.1:9/")
        })
    }

    /// Sign in at Keycloak and return the Patina callback URL without
    /// following it.
    fn keycloak_login_link(&mut self, page: Page, user: &str, password: &str) -> String {
        self.login_until(page, user, password, |loc| {
            loc.contains("/api/v1/auth/oidc/callback")
        })
    }

    fn login_until(
        &mut self,
        page: Page,
        user: &str,
        password: &str,
        stop: impl Fn(&str) -> bool,
    ) -> String {
        let at = page.body.find("id=\"kc-form-login\"").expect("login form");
        let rest = &page.body[at..];
        let a = rest.find("action=\"").unwrap() + 8;
        let action = rest[a..a + rest[a..].find('"').unwrap()].replace("&amp;", "&");
        let mut url = Self::resolve(&page.url, &action);
        let mut form = Some(vec![
            ("username".to_owned(), user.to_owned()),
            ("password".to_owned(), password.to_owned()),
        ]);
        for _ in 0..20 {
            let cookie = self.cookie_header(&url);
            let r = match form.take() {
                Some(f) => {
                    let mut req = self.agent.post(&url);
                    if let Some(c) = &cookie {
                        req = req.header("Cookie", c);
                    }
                    req.send_form(f.iter().map(|(k, v)| (k.as_str(), v.as_str())))
                }
                None => {
                    let mut req = self.agent.get(&url);
                    if let Some(c) = &cookie {
                        req = req.header("Cookie", c);
                    }
                    req.call()
                }
            }
            .unwrap();
            self.keep(&url, &r);
            let loc = r.headers()["location"].to_str().unwrap().to_owned();
            let next = Self::resolve(&url, &loc);
            if stop(&next) {
                return next;
            }
            url = next;
        }
        panic!("never reached the stop address");
    }
}

/// A provider that only tells its addresses, `sign_out` among them.
fn provider_addresses() -> String {
    use std::io::{BufRead, BufReader, Write};
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let at = format!("http://{}", l.local_addr().unwrap());
    let doc = serde_json::json!({
        "issuer": at, "authorization_endpoint": format!("{at}/authorize"),
        "token_endpoint": format!("{at}/token"), "jwks_uri": format!("{at}/keys"),
        "end_session_endpoint": format!("{at}/logout"),
        "response_types_supported": ["code"], "subject_types_supported": ["public"],
        "id_token_signing_alg_values_supported": ["RS256"],
    });
    std::thread::spawn(move || {
        for s in l.incoming() {
            let mut s = s.unwrap();
            let lines = BufReader::new(s.try_clone().unwrap()).lines();
            let head: Vec<String> = lines
                .map_while(Result::ok)
                .take_while(|l| !l.is_empty())
                .collect();
            let body = if head.first().is_some_and(|l| l.contains("/keys")) {
                r#"{"keys":[]}"#.to_owned()
            } else {
                doc.to_string()
            };
            let _ = write!(
                s,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    at
}

#[test]
fn signing_out_goes_on_to_the_provider() {
    let at = provider_addresses();
    let mut own = provider("own", &at);
    own.signed_out_url = "https://patina.example.org/app/".into();
    let shared = provider("shared", &at);
    let dir = tempfile::tempdir().unwrap();
    let cfg = config(
        dir.path(),
        AuthConfig {
            oidc: vec![own, shared],
            ..AuthConfig::default()
        },
    );
    let server = Arc::new(Server::new(cfg).unwrap());
    add_user(&server, "alice");
    let t = patina_server::spawn(server).unwrap();
    let url = format!("{}/api/v1/auth/session", t.url);
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .build()
        .into();
    // Sign in, then out with what a sign-in through a provider leaves.
    let out = |left: Option<&str>| {
        let r = agent
            .post(&url)
            .header("X-Patina-CSRF", "1")
            .header("Content-Type", "application/json")
            .send(serde_json::json!({ "login": "alice", "password": PASSWORD }).to_string())
            .unwrap();
        let session = r.headers()["set-cookie"].to_str().unwrap();
        let mut cookie = session.split(';').next().unwrap().to_owned();
        if let Some(l) = left {
            cookie += &format!("; patina_sso_session={l}");
        }
        let mut r = agent
            .delete(&url)
            .header("Cookie", &cookie)
            .header("X-Patina-CSRF", "1")
            .call()
            .unwrap();
        let gone = r.headers().get_all("set-cookie").iter().count();
        assert_eq!(gone, 1 + usize::from(left.is_some()), "both are cleared");
        let body = r.body_mut().read_to_string().unwrap();
        let body: Value = serde_json::from_str(&body).unwrap_or_default();
        (
            r.status().as_u16(),
            body["continue"].as_str().map(str::to_owned),
        )
    };
    let (status, to) = out(Some("own.abc-123"));
    let to = to.expect("an address to go on to");
    assert_eq!(status, 200);
    assert!(to.starts_with(&format!("{at}/logout?")), "{to}");
    for part in [
        "logout_hint=abc-123",
        "client_id=",
        "post_logout_redirect_uri=https%3A%2F%2Fpatina.example.org%2Fapp%2F",
    ] {
        assert!(to.contains(part), "{to}");
    }
    // Not for a provider that others share, a password, or a made-up one.
    for left in [Some("shared.abc-123"), None, Some("else.abc-123")] {
        assert_eq!(out(left), (204, None), "{left:?}");
    }
}
