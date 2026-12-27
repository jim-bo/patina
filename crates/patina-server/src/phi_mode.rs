//! PHI mode: one setting for a server that holds patient data.
//!
//! `[server] phi_mode = true` turns on every protection Patina has, over
//! whatever the rest of the file says, and stops the server from starting
//! where a protection needs something only the administrator can give
//! (a certificate, an identity provider) or the file asks for the opposite
//! (guests). `patina-server phi-mode` says what is missing beforehand.
//!
//! It is a set of defaults that cannot be loosened one by one, not a
//! finding that a server complies with anything: docs/phi-mode.md says what
//! is left to the institution.

use crate::agents::AgentPhi;
use crate::server::Config;

/// What PHI mode does, for the start message and `patina-server phi-mode`.
pub const PROTECTIONS: [&str; 9] = [
    "HTTPS only, and browser cookies are marked Secure",
    "Single sign-on; passwords work for administrators alone, as the way in when it is down",
    "Every sign-in ends: after an hour unused ([auth] idle_minutes), and after 7 days at most",
    "No guests, no slide files served without an account, no publish-static",
    "The access log is kept, and nothing is shown that it cannot record",
    "Only approved AI connections see slides that may hold patient data",
    "The automatic PHI check runs on every slide added",
    "Projects are shared only inside their group, unless [sharing] outside_group is true",
    "The API and the apps can tell that the server is in PHI mode",
];

/// Sign-ins unused this long end, unless `[auth] idle_minutes` says other.
const IDLE_MINUTES: u64 = 60;
/// The longest `idle_minutes` PHI mode takes.
const MAX_IDLE_MINUTES: u64 = 12 * 60;

/// Turn the protections on in `cfg`.
pub fn apply(cfg: &mut Config) {
    cfg.phi_mode = true;
    cfg.auth.disable_passwords = true;
    cfg.sessions.idle_secs = cfg.auth.idle_minutes.unwrap_or(IDLE_MINUTES) * 60;
    cfg.sessions.password_tokens_end = true;
    cfg.access_log.enabled = true;
    cfg.access_log.required = true;
    cfg.agents.phi = AgentPhi::Approved;
    cfg.phi.check_on_add = true;
}

/// What stops PHI mode from starting with these settings.
pub fn problems(cfg: &Config) -> Vec<String> {
    let mut out = Vec::new();
    let mut need = |ok: bool, why: &str| {
        if !ok {
            out.push(why.to_owned());
        }
    };
    need(
        cfg.sessions.secure,
        "HTTPS: give --tls-cert and --tls-key, or --https-proxy when an HTTPS proxy is in front",
    );
    need(
        cfg.public_url
            .as_ref()
            .is_none_or(|u| u.starts_with("https://")),
        "[server] public_url must start with https://",
    );
    need(
        !cfg.auth.oidc.is_empty(),
        "Single sign-on: add an [[auth.oidc]] provider (docs/sign-in.md)",
    );
    need(
        cfg.auth
            .oidc
            .iter()
            .all(|p| p.issuer.starts_with("https://")),
        "every [[auth.oidc]] issuer must start with https://",
    );
    need(
        cfg.auth
            .idle_minutes
            .is_none_or(|m| (1..=MAX_IDLE_MINUTES).contains(&m)),
        "[auth] idle_minutes must be 1 to 720",
    );
    need(!cfg.guests.enabled, "[guests] enabled must be false");
    need(
        cfg.open_slides.ids().all(|id| id == "demo"),
        "slide files on the command line are open to anyone: add them to a project instead",
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn provider(issuer: &str) -> crate::oidc::AuthConfig {
        toml::from_str(&format!(
            "[[oidc]]\nid = \"h\"\nissuer = \"{issuer}\"\nclient_id = \"patina\"\n"
        ))
        .unwrap()
    }

    #[test]
    fn it_lists_everything_that_is_missing_at_once() {
        let mut cfg = Config::default();
        cfg.guests.enabled = true;
        cfg.public_url = Some("http://patina.example.org".into());
        apply(&mut cfg);
        let p = problems(&cfg).join("\n");
        for word in ["--tls-cert", "public_url", "[[auth.oidc]]", "[guests]"] {
            assert!(p.contains(word), "{word} is not in {p}");
        }
    }

    #[test]
    fn it_overrides_looser_settings() {
        let mut cfg = Config {
            auth: provider("https://sso.example.org"),
            ..Config::default()
        };
        cfg.sessions.secure = true;
        cfg.access_log.enabled = false;
        cfg.phi.check_on_add = false;
        apply(&mut cfg);
        assert_eq!(problems(&cfg), Vec::<String>::new());
        assert!(cfg.access_log.enabled && cfg.access_log.required);
        assert!(cfg.phi.check_on_add && cfg.auth.disable_passwords);
        assert_eq!(cfg.agents.phi, AgentPhi::Approved);
        assert_eq!(cfg.sessions.idle_secs, 3600);

        cfg.auth = provider("http://sso.example.org");
        cfg.auth.idle_minutes = Some(0);
        assert_eq!(problems(&cfg).len(), 2);
    }
}
