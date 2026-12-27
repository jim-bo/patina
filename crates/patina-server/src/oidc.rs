//! Single sign-on through OpenID Connect: provider configuration, talking
//! to the identity provider, and turning a verified ID token into a Patina
//! user with group memberships.
//!
//! The server is the only OIDC client of the identity provider (a
//! confidential client with a secret); the desktop app, the browser build
//! and headless tools get an ordinary Patina token from the server (see
//! [`crate::sso`]). Every provider is a block of configuration, not code:
//! Keycloak, Microsoft Entra ID, Google, Okta and any other issuer with a
//! discovery document go through the same path.
//!
//! Group mapping follows OMERO's LDAP options: users are created at first
//! sign-in, rules turn claim values into Patina groups and roles, and with
//! `sync_on_login` each sign-in adds and removes the memberships the
//! provider manages, leaving memberships made by hand alone.

use crate::sync::Locked;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::Engine;
use openidconnect::core::{CoreAuthenticationFlow, CoreClient, CoreJwsSigningAlgorithm};
use openidconnect::{
    AuthorizationCode, ClientId, ClientSecret, CsrfToken, HttpRequest, HttpResponse, IssuerUrl,
    LogoutHint, LogoutRequest, Nonce, PkceCodeChallenge, PkceCodeVerifier, PostLogoutRedirectUrl,
    ProviderMetadataWithLogout as Metadata, RedirectUrl, Scope, TokenResponse,
};
use patina_core::{GroupRole, PermissionLevel};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// How long a discovery document and its signing keys are trusted before
/// they are fetched again.
const METADATA_TTL: Duration = Duration::from_secs(3600);

/// The server's configuration file (`--config FILE`, or `server.toml` in
/// the data folder).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServerFile {
    #[serde(default)]
    pub server: ServerSection,
    #[serde(default)]
    pub auth: AuthConfig,
    #[serde(default)]
    pub phi: crate::phi::PhiConfig,
    /// The landing and sign-in pages (`[site]`, see [`crate::site`]).
    #[serde(default)]
    pub site: crate::site::SiteConfig,
    /// Where slides may come from (`[slides]`, see [`crate::limits`]).
    #[serde(default)]
    pub slides: crate::limits::SlidesConfig,
    /// What each person may store and ask for (`[limits]`).
    #[serde(default)]
    pub limits: crate::limits::LimitsConfig,
    /// Trying the server without an account (`[guests]`).
    #[serde(default)]
    pub guests: crate::limits::GuestsConfig,
    /// Storage locations slides may come from (`[[storage]]`, see
    /// [`patina_slide::locations`]).
    #[serde(default)]
    pub storage: Vec<patina_slide::locations::LocationConfig>,
    /// Jobs run by workers near the data (`[jobs]`, see [`crate::worker`]).
    #[serde(default)]
    pub jobs: crate::worker::JobsConfig,
    /// The DICOM archive (`[dicom]`, see [`crate::dicomweb`]).
    #[serde(default)]
    pub dicom: crate::dicomweb::DicomConfig,
    /// Who looked at what (`[access_log]`, see [`crate::access_log`]).
    #[serde(default)]
    pub access_log: crate::access_log::AccessLogConfig,
    /// What AI agents may see (`[agents]`, see [`crate::agents`]).
    #[serde(default)]
    pub agents: crate::agents::AgentsConfig,
    /// Who projects can be shared with (`[sharing]`, see [`crate::shares`]).
    #[serde(default)]
    pub sharing: crate::shares::SharingConfig,
    /// Where the records are kept (`[database]`, see [`crate::stores`]).
    #[serde(default)]
    pub database: crate::stores::DatabaseConfig,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServerSection {
    /// The address people reach the server at, such as
    /// `https://patina.example.org`. The identity provider redirects back
    /// to `<public_url>/api/v1/auth/oidc/callback`, which must be
    /// registered there. Without it the request's own host is used.
    pub public_url: Option<String>,
    /// `"cloudflare"`: requests from this computer (a `cloudflared`
    /// tunnel) carry the visitor's address in `CF-Connecting-IP`.
    /// `"worker"`: every request comes through a site in front of the
    /// server, which proves itself with `proxy_secret_file` (see
    /// [`crate::limits::ProxySecret`]).
    pub trusted_proxy: Option<String>,
    /// With `trusted_proxy = "worker"`: a file holding the secret the site
    /// in front adds to each request (its first line).
    pub proxy_secret_file: Option<PathBuf>,
    /// Refuse every change but signing in and out.
    #[serde(default)]
    pub read_only: bool,
    /// The server holds patient data: turn every protection on (see
    /// [`crate::phi_mode`]).
    #[serde(default)]
    pub phi_mode: bool,
}

impl ServerFile {
    pub fn load(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let f: Self = toml::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        // A PHI rules file that is missing or wrong stops the server
        // rather than every check failing later.
        f.phi
            .load_rules()
            .map_err(|e| format!("{}: {e}", path.display()))?;
        // So do storage settings that are wrong or name missing keys.
        f.locations()
            .map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(f)
    }

    /// The `[[storage]]` locations, checked, with their credentials read.
    pub fn locations(&self) -> Result<Vec<patina_slide::locations::Location>, String> {
        let mut seen = std::collections::HashSet::new();
        self.storage
            .iter()
            .map(|c| {
                if !seen.insert(c.name.clone()) {
                    return Err(format!("two [[storage]] locations are named {}", c.name));
                }
                patina_slide::locations::Location::from_config(c.clone()).map_err(|e| e.to_string())
            })
            .collect()
    }
}

/// `[auth]`: how people sign in.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuthConfig {
    /// Refuse password sign-in for everyone but server administrators
    /// (who keep it as a way in when the identity provider is down).
    #[serde(default)]
    pub disable_passwords: bool,
    /// A sign-in unused this many minutes ends (default 720; 60 in PHI
    /// mode).
    #[serde(default)]
    pub idle_minutes: Option<u64>,
    /// When password sign-in slows down after failures (`[auth.rate_limit]`).
    #[serde(default)]
    pub rate_limit: crate::throttle::RateLimit,
    /// Single sign-on providers, shown in this order.
    #[serde(default)]
    pub oidc: Vec<ProviderConfig>,
}

fn default_scopes() -> Vec<String> {
    vec!["openid".into(), "profile".into(), "email".into()]
}
fn default_username_claim() -> String {
    "preferred_username".into()
}
fn default_name_claim() -> String {
    "name".into()
}
fn default_groups_claim() -> String {
    "groups".into()
}
fn yes() -> bool {
    true
}

/// `[[auth.oidc]]`: one identity provider.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderConfig {
    /// Short name used in URLs and the audit log, such as `hospital`.
    pub id: String,
    /// The button text, such as "Sign in with Hospital account".
    #[serde(default)]
    pub label: String,
    /// The issuer URL; `<issuer>/.well-known/openid-configuration` must
    /// answer. For Keycloak, `https://host/realms/<realm>`.
    pub issuer: String,
    pub client_id: String,
    /// The client secret, inline. Prefer `client_secret_file`.
    #[serde(default)]
    pub client_secret: Option<String>,
    /// A file holding the client secret (its first line).
    #[serde(default)]
    pub client_secret_file: Option<PathBuf>,
    #[serde(default = "default_scopes")]
    pub scopes: Vec<String>,
    /// The ID token claim new users' login comes from (`email`, `sub`,
    /// ...). The login is only a name: users are found by issuer and
    /// subject, never by login or e-mail.
    #[serde(default = "default_username_claim")]
    pub username_claim: String,
    #[serde(default = "default_name_claim")]
    pub name_claim: String,
    /// The claim holding groups or roles: a list of strings or one string.
    /// A dotted path reaches into objects (`realm_access.roles`).
    #[serde(default = "default_groups_claim")]
    pub groups_claim: String,
    /// Create a Patina user at first sign-in. Without it, an administrator
    /// must link an existing user first.
    #[serde(default = "yes")]
    pub allow_signup: bool,
    /// If not empty, only people with one of these values in the groups
    /// claim may sign in.
    #[serde(default)]
    pub required_groups: Vec<String>,
    /// If not empty, only people whose e-mail address the provider has
    /// confirmed and this list names may sign in: `@hospital.org` for every
    /// address there, or one person's whole address.
    #[serde(default)]
    pub allowed_emails: Vec<String>,
    /// What someone `allowed_emails` leaves out is told to do, such as whom
    /// to write to.
    #[serde(default)]
    pub allowed_emails_help: String,
    /// Server administrators, by their whole e-mail addresses, which the
    /// provider has to confirm. For one that sends no groups, such as Google.
    #[serde(default)]
    pub admins: Vec<String>,
    /// The confirmed e-mail address says who someone is, not the provider's
    /// id for them. For a provider that itself offers several ways in, such
    /// as Google or an e-mailed code, and gives a person one id for each.
    #[serde(default)]
    pub one_account_per_email: bool,
    /// Each sign-in re-applies the mapping: memberships this provider
    /// granted and the claims no longer give are removed. Memberships made
    /// by hand are never touched.
    #[serde(default = "yes")]
    pub sync_on_login: bool,
    /// Signing out of Patina in a browser also ends the session at the
    /// provider, which sends the browser back to this address; the provider
    /// has to know it. Empty: the provider's session is left alone, as for
    /// an institution's own sign-in, which other programs share.
    #[serde(default)]
    pub signed_out_url: String,
    /// Trust this CA certificate (PEM) for the provider, as for an
    /// in-house Keycloak with its own CA. By default the system's trust
    /// store decides.
    #[serde(default)]
    pub ca_file: Option<PathBuf>,
    #[serde(default)]
    pub map: Vec<MapRule>,
}

/// `[[auth.oidc.map]]`: claim values to Patina groups.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MapRule {
    /// Matches when the groups claim holds exactly this value.
    #[serde(default)]
    pub claim: Option<String>,
    /// Matches every value starting with this; one group per value.
    #[serde(default)]
    pub claim_prefix: Option<String>,
    /// The Patina group. `{value}` is the matching claim value and
    /// `{suffix}` what follows `claim_prefix`. A rule with neither `claim`
    /// nor `claim_prefix` matches everyone (OMERO's `new_user_group`).
    #[serde(default)]
    pub group: Option<String>,
    /// `member` (the default) or `owner`.
    #[serde(default)]
    pub role: Option<String>,
    /// Create the group if it does not exist, with `level`.
    #[serde(default)]
    pub create: bool,
    /// Permission level for a created group (default `read-only`).
    #[serde(default)]
    pub level: Option<String>,
    /// Matching users are server administrators.
    #[serde(default)]
    pub admin: bool,
}

/// What `GET /server` says about a provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct ProviderInfo {
    pub id: String,
    pub label: String,
}

/// openidconnect's HTTP trait over ureq 3 with rustls and ring, the same
/// stack as the rest of Patina. Redirects are not followed, as the OIDC
/// specifications ask.
pub struct Http(ureq::Agent);

#[derive(Debug)]
pub struct HttpError(String);

impl std::fmt::Display for HttpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for HttpError {}

impl Http {
    pub fn new(ca_pem: Option<&[u8]>) -> Result<Self, String> {
        use ureq::tls::{Certificate, RootCerts, TlsConfig};
        let roots = match ca_pem {
            Some(pem) => RootCerts::new_with_certs(&[Certificate::from_pem(pem)
                .map_err(|e| format!("CA certificate: {e}"))?
                .to_owned()]),
            None => RootCerts::PlatformVerifier,
        };
        // ring rather than aws-lc-rs: it builds everywhere without cmake or NASM.
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let tls = TlsConfig::builder()
            .root_certs(roots)
            .unversioned_rustls_crypto_provider(provider)
            .build();
        Ok(Self(
            ureq::Agent::config_builder()
                .timeout_global(Some(Duration::from_secs(20)))
                .http_status_as_error(false)
                .max_redirects(0)
                .tls_config(tls)
                .build()
                .into(),
        ))
    }
}

impl openidconnect::SyncHttpClient for Http {
    type Error = HttpError;

    fn call(&self, request: HttpRequest) -> Result<HttpResponse, Self::Error> {
        let err = |e: &dyn std::fmt::Display| HttpError(e.to_string());
        let r = self.0.run(request).map_err(|e| err(&e))?;
        let (parts, mut body) = r.into_parts();
        let bytes = body
            .with_config()
            .limit(4 << 20)
            .read_to_vec()
            .map_err(|e| err(&e))?;
        Ok(HttpResponse::from_parts(parts, bytes))
    }
}

/// A provider, ready to use. Discovery happens at first use and is
/// refreshed hourly, so the server starts even when the provider is down.
pub struct Provider {
    pub cfg: ProviderConfig,
    secret: String,
    http: Http,
    meta: Mutex<Option<(Metadata, Instant)>>,
}

/// What the server keeps between sending someone to the provider and the
/// provider sending them back.
#[derive(Debug, Clone)]
pub struct Started {
    pub url: String,
    pub state: String,
    pub nonce: String,
    pub verifier: String,
}

/// A verified sign-in.
#[derive(Debug, Clone, PartialEq)]
pub struct Identity {
    pub issuer: String,
    pub subject: String,
    /// Suggested login for a new user.
    pub login: String,
    pub name: String,
    /// The groups claim's values.
    pub groups: Vec<String>,
    /// The e-mail address, only if the provider says it is confirmed.
    pub email: Option<String>,
    /// The provider's own session, to end it when this person signs out.
    pub session: Option<String>,
}

impl Provider {
    pub fn new(cfg: ProviderConfig) -> Result<Self, String> {
        let id = &cfg.id;
        if id.is_empty()
            || !id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_".contains(c))
        {
            return Err(format!("provider id {id:?}: use letters, digits, - and _"));
        }
        let secret = match (&cfg.client_secret, &cfg.client_secret_file) {
            (Some(s), None) => s.clone(),
            (None, Some(f)) => std::fs::read_to_string(f)
                .map_err(|e| format!("provider {id}: {}: {e}", f.display()))?
                .lines()
                .next()
                .unwrap_or_default()
                .trim()
                .to_owned(),
            _ => {
                return Err(format!(
                    "provider {id}: give one of client_secret_file or client_secret"
                ));
            }
        };
        IssuerUrl::new(cfg.issuer.clone()).map_err(|e| format!("provider {id}: issuer: {e}"))?;
        let ca = match &cfg.ca_file {
            Some(f) => Some(std::fs::read(f).map_err(|e| format!("{}: {e}", f.display()))?),
            None => None,
        };
        let http = Http::new(ca.as_deref()).map_err(|e| format!("provider {id}: {e}"))?;
        Ok(Self {
            cfg,
            secret,
            http,
            meta: Mutex::new(None),
        })
    }

    pub fn info(&self) -> ProviderInfo {
        ProviderInfo {
            id: self.cfg.id.clone(),
            label: if self.cfg.label.is_empty() {
                format!("Sign in with {}", self.cfg.id)
            } else {
                self.cfg.label.clone()
            },
        }
    }

    /// The discovery document and signing keys. Blocking.
    fn metadata(&self, fresh: bool) -> Result<Metadata, String> {
        let mut m = self.meta.locked();
        if !fresh
            && let Some((meta, at)) = m.as_ref()
            && at.elapsed() < METADATA_TTL
        {
            return Ok(meta.clone());
        }
        let issuer = IssuerUrl::new(self.cfg.issuer.clone()).map_err(|e| e.to_string())?;
        let meta = Metadata::discover(&issuer, &self.http).map_err(|e| {
            format!(
                "could not reach {} ({}): {}",
                self.cfg.id,
                self.cfg.issuer,
                error_chain(&e)
            )
        })?;
        *m = Some((meta.clone(), Instant::now()));
        Ok(meta)
    }

    /// Where to send the browser. Blocking (discovery).
    pub fn start(&self, redirect: &str) -> Result<Started, String> {
        let meta = self.metadata(false)?;
        let client = CoreClient::from_provider_metadata(
            meta,
            ClientId::new(self.cfg.client_id.clone()),
            Some(ClientSecret::new(self.secret.clone())),
        )
        .set_redirect_uri(RedirectUrl::new(redirect.to_owned()).map_err(|e| e.to_string())?);
        let (challenge, verifier) = PkceCodeChallenge::new_random_sha256();
        let (url, state, nonce) = client
            .authorize_url(
                CoreAuthenticationFlow::AuthorizationCode,
                CsrfToken::new_random,
                Nonce::new_random,
            )
            .add_scopes(
                self.cfg
                    .scopes
                    .iter()
                    .filter(|s| s.as_str() != "openid")
                    .map(|s| Scope::new(s.clone())),
            )
            .set_pkce_challenge(challenge)
            .url();
        Ok(Started {
            url: url.to_string(),
            state: state.secret().clone(),
            nonce: nonce.secret().clone(),
            verifier: verifier.secret().clone(),
        })
    }

    /// Where signing out goes on to, so that the provider's `session` ends
    /// too. `None` when that is not asked for, or the provider can't do it.
    /// Blocking (discovery).
    pub fn sign_out(&self, session: &str) -> Result<Option<String>, String> {
        if self.cfg.signed_out_url.is_empty() {
            return Ok(None);
        }
        let meta = self.metadata(false)?;
        let Some(at) = meta.additional_metadata().end_session_endpoint.clone() else {
            return Err(format!("{} has no address to sign out at", self.cfg.id));
        };
        let back = PostLogoutRedirectUrl::new(self.cfg.signed_out_url.clone())
            .map_err(|e| e.to_string())?;
        let mut ask = LogoutRequest::from(at)
            .set_client_id(ClientId::new(self.cfg.client_id.clone()))
            .set_post_logout_redirect_uri(back);
        if !session.is_empty() {
            ask = ask.set_logout_hint(LogoutHint::new(session.to_owned()));
        }
        Ok(Some(ask.http_get_url().to_string()))
    }

    /// Exchange the provider's code and verify the ID token (signature,
    /// issuer, audience, expiry, nonce). Blocking.
    pub fn finish(
        &self,
        redirect: &str,
        code: &str,
        verifier: &str,
        nonce: &str,
    ) -> Result<Identity, String> {
        let meta = self.metadata(false)?;
        let client = CoreClient::from_provider_metadata(
            meta.clone(),
            ClientId::new(self.cfg.client_id.clone()),
            Some(ClientSecret::new(self.secret.clone())),
        )
        .set_redirect_uri(RedirectUrl::new(redirect.to_owned()).map_err(|e| e.to_string())?);
        let reply = client
            .exchange_code(AuthorizationCode::new(code.to_owned()))
            .map_err(|e| e.to_string())?
            .set_pkce_verifier(PkceCodeVerifier::new(verifier.to_owned()))
            .request(&self.http)
            .map_err(|e| format!("{} refused the sign-in: {}", self.cfg.id, error_chain(&e)))?;
        let token = reply
            .id_token()
            .ok_or_else(|| format!("{} sent no ID token (is `openid` a scope?)", self.cfg.id))?;
        let nonce = Nonce::new(nonce.to_owned());
        let check = |meta: &Metadata| -> Result<(String, String), String> {
            let client = CoreClient::from_provider_metadata(
                meta.clone(),
                ClientId::new(self.cfg.client_id.clone()),
                Some(ClientSecret::new(self.secret.clone())),
            );
            let algs = signing_algs(meta);
            let verifier = client.id_token_verifier().set_allowed_algs(algs);
            let claims = token
                .claims(&verifier, &nonce)
                .map_err(|e| format!("the ID token from {} is not valid: {e}", self.cfg.id))?;
            Ok((
                claims.issuer().as_str().to_owned(),
                claims.subject().as_str().to_owned(),
            ))
        };
        // A key the cached set lacks may be a rotated key: fetch once more.
        let (issuer, subject) = match check(&meta) {
            Ok(v) => v,
            Err(_) => check(&self.metadata(true)?)?,
        };
        let claims = jwt_payload(&token.to_string())?;
        Ok(identity(&self.cfg, issuer, subject, &claims))
    }
}

/// The asymmetric algorithms the provider says it signs ID tokens with,
/// or RS256, which every provider must support.
fn signing_algs(meta: &Metadata) -> Vec<CoreJwsSigningAlgorithm> {
    use CoreJwsSigningAlgorithm as A;
    let algs: Vec<_> = meta
        .id_token_signing_alg_values_supported()
        .iter()
        .filter(|a| {
            matches!(
                a,
                A::RsaSsaPkcs1V15Sha256
                    | A::RsaSsaPkcs1V15Sha384
                    | A::RsaSsaPkcs1V15Sha512
                    | A::RsaSsaPssSha256
                    | A::RsaSsaPssSha384
                    | A::RsaSsaPssSha512
                    | A::EcdsaP256Sha256
                    | A::EcdsaP384Sha384
                    | A::EdDsa
            )
        })
        .cloned()
        .collect();
    if algs.is_empty() {
        vec![A::RsaSsaPkcs1V15Sha256]
    } else {
        algs
    }
}

fn error_chain(e: &dyn std::error::Error) -> String {
    let mut s = e.to_string();
    let mut src = e.source();
    while let Some(c) = src {
        s.push_str(": ");
        s.push_str(&c.to_string());
        src = c.source();
    }
    s
}

/// The claims of a JWT whose signature has already been checked.
fn jwt_payload(jwt: &str) -> Result<Value, String> {
    let part = jwt.split('.').nth(1).ok_or("malformed ID token")?;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(part.trim_end_matches('='))
        .map_err(|e| format!("ID token: {e}"))?;
    serde_json::from_slice(&bytes).map_err(|e| format!("ID token: {e}"))
}

/// A claim by dotted path.
pub fn claim<'a>(claims: &'a Value, path: &str) -> Option<&'a Value> {
    if let Some(v) = claims.get(path) {
        return Some(v);
    }
    path.split('.').try_fold(claims, |v, k| v.get(k))
}

fn claim_str(claims: &Value, path: &str) -> Option<String> {
    claim(claims, path)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

/// The values of the groups claim: a list of strings, or one string.
pub fn claim_values(claims: &Value, path: &str) -> Vec<String> {
    match claim(claims, path) {
        Some(Value::Array(a)) => a
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect(),
        Some(Value::String(s)) => vec![s.clone()],
        _ => Vec::new(),
    }
}

/// Who signed in, from verified claims.
pub fn identity(cfg: &ProviderConfig, issuer: String, subject: String, claims: &Value) -> Identity {
    let login = claim_str(claims, &cfg.username_claim)
        .or_else(|| claim_str(claims, "preferred_username"))
        .or_else(|| claim_str(claims, "email"))
        .unwrap_or_else(|| subject.clone());
    let name = claim_str(claims, &cfg.name_claim).unwrap_or_default();
    Identity {
        issuer,
        subject,
        login,
        name,
        groups: claim_values(claims, &cfg.groups_claim),
        email: claim_str(claims, "email").filter(|_| {
            // Some providers send the word rather than the value.
            claims
                .get("email_verified")
                .is_some_and(|v| *v == Value::Bool(true) || v.as_str() == Some("true"))
        }),
        session: claim_str(claims, "sid"),
    }
}

/// An address in two parts, lower case. The domain is what follows the last
/// `@`: the part before it may hold one too, in quotes.
fn split_email(s: &str) -> Option<(String, String)> {
    let (who, domain) = s.trim().rsplit_once('@')?;
    let ok = domain.contains('.') && !domain.contains(char::is_whitespace);
    ok.then(|| (who.to_ascii_lowercase(), domain.to_ascii_lowercase()))
}

/// Who someone is at their provider: its id for them or, with
/// `one_account_per_email`, their confirmed address in lower case. `None`
/// when that is asked for and there is none.
pub fn subject(cfg: &ProviderConfig, id: &Identity) -> Option<String> {
    if !cfg.one_account_per_email {
        return Some(id.subject.clone());
    }
    let (who, domain) = split_email(id.email.as_deref()?)?;
    (!who.is_empty()).then(|| format!("email:{who}@{domain}"))
}

/// Whether `allowed` ([`ProviderConfig::allowed_emails`]) names `email`.
/// `@hospital.org` does not cover `@mail.hospital.org`.
pub fn email_allowed(allowed: &[String], email: &str) -> bool {
    let Some((who, domain)) = split_email(email).filter(|(who, _)| !who.is_empty()) else {
        return false;
    };
    allowed
        .iter()
        .filter_map(|a| split_email(a))
        .any(|(w, d)| d == domain && (w.is_empty() || w == who))
}

/// A login made from a claim: the characters Patina allows, never empty.
pub fn clean_login(s: &str) -> String {
    let s: String = s
        .chars()
        .filter(|c| c.is_alphanumeric() || "._-@".contains(*c))
        .take(64)
        .collect();
    if s.is_empty() { "user".into() } else { s }
}

/// One group a sign-in should be a member of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Grant {
    pub group: String,
    pub role: GroupRole,
    /// Create the group with this level if it is missing.
    pub create: Option<PermissionLevel>,
}

/// What the mapping rules give a sign-in.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Grants {
    /// By group name, lower case.
    pub groups: BTreeMap<String, Grant>,
    pub admin: bool,
}

fn parse_level(s: Option<&str>) -> Result<PermissionLevel, String> {
    let s = s.unwrap_or("read-only");
    PermissionLevel::parse(s)
        .ok_or_else(|| format!("level {s:?}: use private, read-only, read-annotate or read-write"))
}

fn parse_role(s: Option<&str>) -> Result<GroupRole, String> {
    match s.unwrap_or("member") {
        "member" => Ok(GroupRole::Member),
        "owner" => Ok(GroupRole::Owner),
        s => Err(format!("role {s:?}: use member or owner")),
    }
}

/// What a sign-in is given: by the mapping rules, and by its address.
pub fn granted(cfg: &ProviderConfig, id: &Identity) -> Grants {
    let mut out = grants(&cfg.map, &id.groups);
    out.admin |= (id.email.as_deref()).is_some_and(|m| email_allowed(&cfg.admins, m));
    out
}

/// Check a provider's rules when the server starts.
pub fn check_rules(cfg: &ProviderConfig) -> Result<(), String> {
    // `@institution.org` here would make everyone there an administrator.
    let whole = |a: &String| split_email(a).is_some_and(|(who, _)| !who.is_empty());
    if let Some(a) = cfg.admins.iter().find(|a| !whole(a)) {
        return Err(format!(
            "provider {}: admins: {a:?} is not a person's whole e-mail address",
            cfg.id
        ));
    }
    if let Some(a) = cfg.allowed_emails.iter().find(|a| split_email(a).is_none()) {
        return Err(format!(
            "provider {}: allowed_emails: {a:?} is neither @institution.org nor an address",
            cfg.id
        ));
    }
    let back = &cfg.signed_out_url;
    if !back.is_empty() && !back.starts_with("https://") && !back.starts_with("http://") {
        return Err(format!(
            "provider {}: signed_out_url: {back:?} is not a whole address",
            cfg.id
        ));
    }
    for r in &cfg.map {
        if r.claim.is_some() && r.claim_prefix.is_some() {
            return Err(format!(
                "provider {}: a rule has both claim and claim_prefix",
                cfg.id
            ));
        }
        if r.group.is_none() && !r.admin {
            return Err(format!(
                "provider {}: a rule needs a group or admin = true",
                cfg.id
            ));
        }
        parse_role(r.role.as_deref()).map_err(|e| format!("provider {}: {e}", cfg.id))?;
        parse_level(r.level.as_deref()).map_err(|e| format!("provider {}: {e}", cfg.id))?;
    }
    Ok(())
}

/// Apply the mapping rules to the groups claim's values.
pub fn grants(rules: &[MapRule], values: &[String]) -> Grants {
    let mut out = Grants::default();
    let mut add = |name: String, rule: &MapRule| {
        let name = name.trim().to_owned();
        if name.is_empty() {
            return;
        }
        let role = parse_role(rule.role.as_deref()).unwrap_or(GroupRole::Member);
        let create = rule
            .create
            .then(|| parse_level(rule.level.as_deref()).unwrap_or(PermissionLevel::ReadOnly));
        let g = out.groups.entry(name.to_lowercase()).or_insert(Grant {
            group: name,
            role,
            create,
        });
        if role == GroupRole::Owner {
            g.role = GroupRole::Owner;
        }
        if g.create.is_none() {
            g.create = create;
        }
    };
    for rule in rules {
        let matched: Vec<(&str, &str)> = match (&rule.claim, &rule.claim_prefix) {
            (Some(c), _) => values
                .iter()
                .filter(|v| *v == c)
                .map(|v| (v.as_str(), ""))
                .collect(),
            (None, Some(p)) => values
                .iter()
                .filter_map(|v| Some((v.as_str(), v.strip_prefix(p.as_str())?)))
                .filter(|(_, s)| !s.is_empty())
                .collect(),
            (None, None) => vec![("", "")],
        };
        for (value, suffix) in matched {
            if rule.admin {
                out.admin = true;
            }
            if let Some(g) = &rule.group {
                add(
                    g.replace("{value}", value).replace("{suffix}", suffix),
                    rule,
                );
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn administrators_by_confirmed_address() {
        let p = provider(r#"admins = ["Jo@hospital.org"]"#);
        check_rules(&p).unwrap();
        let admin = |claims| granted(&p, &identity(&p, "i".into(), "1".into(), &claims)).admin;
        assert!(admin(
            json!({"email": "jo@hospital.org", "email_verified": true})
        ));
        for no in [
            json!({"email": "jo@hospital.org", "email_verified": false}),
            json!({"email": "jo@hospital.org"}),
            json!({"email": "al@hospital.org", "email_verified": true}),
            json!({"groups": ["jo@hospital.org"]}),
        ] {
            assert!(!admin(no));
        }
        for bad in ["@hospital.org", "jo"] {
            let e = check_rules(&provider(&format!("admins = [{bad:?}]"))).unwrap_err();
            assert!(e.contains("admins"), "{e}");
        }
    }

    fn provider(map: &str) -> ProviderConfig {
        let text = format!(
            r#"
            [[auth.oidc]]
            id = "kc"
            issuer = "https://kc.example.org/realms/patina"
            client_id = "patina"
            client_secret = "s"
            {map}
            "#
        );
        let f: ServerFile = toml::from_str(&text).unwrap();
        f.auth.oidc.into_iter().next().unwrap()
    }

    #[test]
    fn config_has_sensible_defaults() {
        let p = provider("");
        assert_eq!(p.scopes, ["openid", "profile", "email"]);
        assert_eq!(p.username_claim, "preferred_username");
        assert_eq!(p.groups_claim, "groups");
        assert!(p.allow_signup && p.sync_on_login);
        let pr = Provider::new(p).unwrap();
        assert_eq!(pr.info().label, "Sign in with kc");
    }

    #[test]
    fn rate_limit_is_configurable() {
        let f: ServerFile = toml::from_str("[auth]\n").unwrap();
        assert_eq!(f.auth.rate_limit.after_failures, 10);
        let f: ServerFile =
            toml::from_str("[auth.rate_limit]\nafter_failures = 5\nmax_delay_secs = 60\n").unwrap();
        assert_eq!(f.auth.rate_limit.after_failures, 5);
        assert_eq!(f.auth.rate_limit.max_delay_secs, 60);
        assert_eq!(f.auth.rate_limit.ip_after_failures, 100);
        assert!(toml::from_str::<ServerFile>("[auth.rate_limit]\nattempts = 5\n").is_err());
    }

    #[test]
    fn unknown_keys_and_bad_rules_are_refused() {
        let bad: Result<ServerFile, _> = toml::from_str("[auth]\nsso = true\n");
        assert!(bad.is_err());
        let p = provider("[[auth.oidc.map]]\nclaim = \"x\"\n");
        assert!(check_rules(&p).is_err(), "a rule needs a group or admin");
        let p = provider("[[auth.oidc.map]]\nclaim = \"x\"\ngroup = \"g\"\nrole = \"boss\"\n");
        assert!(check_rules(&p).is_err());
        let mut p = provider("");
        p.id = "has space".into();
        assert!(Provider::new(p).is_err());
    }

    #[test]
    fn claims_by_dotted_path() {
        let c = json!({
            "groups": ["a", "b"],
            "realm_access": {"roles": ["r1"]},
            "hd": "example.org",
            "dotted.key": "x"
        });
        assert_eq!(claim_values(&c, "groups"), ["a", "b"]);
        assert_eq!(claim_values(&c, "realm_access.roles"), ["r1"]);
        assert_eq!(claim_values(&c, "hd"), ["example.org"]);
        assert_eq!(claim_values(&c, "dotted.key"), ["x"]);
        assert!(claim_values(&c, "missing").is_empty());
    }

    #[test]
    fn identity_falls_back_for_the_login() {
        let p = provider("");
        let id = identity(
            &p,
            "iss".into(),
            "sub-1".into(),
            &json!({"email": "a@example.org", "name": "A"}),
        );
        assert_eq!(id.login, "a@example.org");
        assert_eq!(id.name, "A");
        let id = identity(&p, "iss".into(), "sub-1".into(), &json!({}));
        assert_eq!(id.login, "sub-1");
        assert_eq!(clean_login("Dr. Jane Doe!"), "Dr.JaneDoe");
        assert_eq!(clean_login("!!"), "user");
    }

    /// Not as the standard has them: Auth0 sends `updated_at` as text, which
    /// once refused every sign-in through it.
    #[test]
    fn times_and_booleans_as_text_are_read() {
        for (updated_at, verified) in [
            (json!("2026-12-24T18:30:00.123Z"), json!(true)),
            (json!(1798137000), json!("true")),
        ] {
            let claims: openidconnect::core::CoreIdTokenClaims = serde_json::from_value(json!({
                "iss": "https://tenant.us.auth0.com/", "aud": "patina", "sub": "email|1",
                "iat": 1798137000, "exp": 1798173000, "nonce": "n",
                "nickname": "a", "name": "a@example.org", "email": "a@example.org",
                "email_verified": verified, "updated_at": updated_at,
            }))
            .unwrap();
            assert_eq!(claims.updated_at().unwrap().timestamp(), 1798137000);
            assert_eq!(claims.email_verified(), Some(true));
        }
    }

    #[test]
    fn only_a_confirmed_email_counts() {
        let p = provider("");
        let email = |claims| identity(&p, "iss".into(), "s".into(), &claims).email;
        let a = json!("a@hospital.org");
        assert_eq!(
            email(json!({"email": a, "email_verified": true})).as_deref(),
            Some("a@hospital.org")
        );
        assert!(email(json!({"email": a, "email_verified": "true"})).is_some());
        assert_eq!(email(json!({"email": a})), None);
        assert_eq!(email(json!({"email": a, "email_verified": false})), None);
        assert_eq!(email(json!({"email": a, "email_verified": "false"})), None);
        assert_eq!(email(json!({"email_verified": true})), None);
    }

    #[test]
    fn one_person_two_ways_in() {
        let dir = tempfile::tempdir().unwrap();
        let server = crate::server::Server::new(crate::server::Config {
            data_dir: dir.path().to_owned(),
            ..Default::default()
        })
        .unwrap();
        let come = |more: &str, subject: &str, claims: Value| {
            let p = Provider::new(provider(more)).unwrap();
            let id = identity(&p.cfg, p.cfg.issuer.clone(), subject.into(), &claims);
            crate::sync::wait(server.sign_in_identity(&p, &id))
        };
        let one = "username_claim = \"email\"\none_account_per_email = true";
        let google = json!({"email": "Jo@Hospital.org", "email_verified": true, "name": "Jo Doe"});
        // Auth0 calls someone who came by e-mailed code by their address.
        let code =
            json!({"email": "jo@hospital.org", "email_verified": true, "name": "jo@hospital.org"});
        let a = come(one, "google-oauth2|1", google.clone()).unwrap();
        let b = come(one, "email|2", code.clone()).unwrap();
        assert_eq!((b.id, b.display_name.as_str()), (a.id, "Jo Doe"));
        // Another address is another person, and none is nobody.
        let other = json!({"email": "al@hospital.org", "email_verified": true, "name": "Al"});
        assert_ne!(come(one, "google-oauth2|3", other).unwrap().id, a.id);
        let unsure = json!({"email": "jo@hospital.org", "email_verified": false});
        let e = come(one, "google-oauth2|4", unsure).unwrap_err();
        assert!(e.contains("no confirmed e-mail address"), "{e}");
        // Without the setting the provider's ids decide, as before.
        let c = come("", "google-oauth2|1", google).unwrap();
        let d = come("", "email|2", code).unwrap();
        assert!(c.id != d.id && c.id != a.id);
    }

    #[test]
    fn emails_are_allowed_by_institution_or_one_by_one() {
        let list = ["@Hospital.org".to_owned(), "Jo@example.com".to_owned()];
        for yes in ["a@hospital.org", "A.B@HOSPITAL.ORG", "jo@example.com"] {
            assert!(email_allowed(&list, yes), "{yes}");
        }
        for no in [
            "al@example.com",
            "a@mail.hospital.org",
            "a@nothospital.org",
            "a@hospital.org.evil.com",
            "\"a@hospital.org\"@evil.com",
            "@hospital.org",
            "hospital.org",
            "",
        ] {
            assert!(!email_allowed(&list, no), "{no}");
        }
        assert!(!email_allowed(&[], "a@hospital.org"));
        check_rules(&provider(
            "allowed_emails = [\"@hospital.org\", \"jo@example.com\"]",
        ))
        .unwrap();
        // Written without the @, it would let nobody in.
        for bad in ["hospital.org", "@", "@hospital", "*"] {
            let p = provider(&format!("allowed_emails = [{bad:?}]"));
            assert!(check_rules(&p).is_err(), "{bad}");
        }
    }

    #[test]
    fn rules_map_values_to_groups() {
        let p = provider(
            r#"
            [[auth.oidc.map]]
            claim = "Pathology.Reader"
            group = "pathology"

            [[auth.oidc.map]]
            claim = "Pathology.Lead"
            group = "pathology"
            role = "owner"

            [[auth.oidc.map]]
            claim_prefix = "study-"
            group = "Study {suffix}"
            create = true
            level = "read-annotate"

            [[auth.oidc.map]]
            group = "everyone"

            [[auth.oidc.map]]
            claim = "admins"
            admin = true
            "#,
        );
        check_rules(&p).unwrap();
        let v = |s: &[&str]| s.iter().map(|s| s.to_string()).collect::<Vec<_>>();

        let g = grants(&p.map, &v(&["Pathology.Reader", "study-lung", "study-"]));
        assert!(!g.admin);
        let names: Vec<_> = g.groups.values().map(|g| g.group.as_str()).collect();
        assert_eq!(names, ["everyone", "pathology", "Study lung"]);
        assert_eq!(g.groups["pathology"].role, GroupRole::Member);
        assert_eq!(g.groups["pathology"].create, None);
        assert_eq!(
            g.groups["study lung"].create,
            Some(PermissionLevel::ReadAnnotate)
        );

        // The higher role wins when two rules give the same group.
        let g = grants(
            &p.map,
            &v(&["Pathology.Reader", "Pathology.Lead", "admins"]),
        );
        assert_eq!(g.groups["pathology"].role, GroupRole::Owner);
        assert!(g.admin);

        // Nothing matched but the catch-all.
        let g = grants(&p.map, &[]);
        assert_eq!(g.groups.len(), 1);
    }
}
