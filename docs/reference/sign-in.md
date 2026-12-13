# Single sign-on for desktop and web (research)

Researched 2026-12-12 for a later phase. Phase 9 built most of it: see
[docs/sign-in.md](../sign-in.md) for what exists and how to set it up. Not
built yet: refresh tokens, back-channel logout, SCIM and the local-app
password.

**Recommendation in one paragraph.** Make the Patina server the only
OpenID Connect (OIDC) client of the institution's identity provider, and let
the desktop app, the browser build, the CLI and remote MCP clients get their
ordinary Patina token from the server. The desktop app opens the system
browser and catches the answer on a loopback port with PKCE (RFC 8252); the
browser build gets an `HttpOnly` cookie and never sees a token (RFC 10017's
backend-for-frontend pattern); headless tools use a device code issued by the
Patina server, not by the identity provider. Every provider (Keycloak, Entra
ID, Google, Okta, any OIDC issuer) is a block of server configuration, not
code. SAML-only and LDAP-only sites go through Keycloak, which brokers both
to OIDC. Group membership comes from token claims through mapping rules
modelled on OMERO's LDAP options, refreshed at each sign-in.

The rest of this page gives the reasons, the flows, what each provider needs,
what OMERO, QuPath and similar tools do, and the Rust crates to use.

## Where Patina is today

The Phase 5 server ([PR 15](https://github.com/jim-bo/patina/pull/15),
[docs/server.md](../server.md)) has:

- password accounts (Argon2id) and `POST /auth/login`, which returns a random
  256-bit token whose SHA-256 is stored in the `token` table, with an
  optional `expires_at`;
- `oidc_issuer` and `oidc_subject` columns on `user`, unique together, unused
  so far;
- `GET /server`, which already lists the sign-in methods without a token;
- `Authorization: Bearer` for the app and scripts, and a planned
  `patina_token` cookie for browsers;
- the desktop app remembering each server's token in `servers.json`, never the
  password.

So single sign-on is "another way to obtain the same token". Nothing after
sign-in changes: permissions, groups, audit and `ServerStore` stay as they are.
A desktop app with no server needs no sign-in at all, and `patina serve` on
one's own computer keeps using its local token file.

## Who talks to whom

There are two ways to wire OIDC into a desktop-plus-server product.

| | A. Each client is an OIDC client | B. The server brokers (recommended) |
| --- | --- | --- |
| Registrations at the IdP | Two or more: a public native client for desktop, a web client for the server | One confidential web client, the server |
| What the desktop app holds | IdP tokens; must send them to the server, which must validate them as an API audience | A Patina token only |
| Provider quirks (Entra groups overage, Google `hd`, Keycloak mappers) | Handled in the app and the server | Handled in the server only |
| Adding a provider | Server config and an app release, or app-side config | Server config only |
| Works with providers that block public clients | No | Yes |
| Hospital IT effort | Two app registrations, one of them "mobile and desktop" | One app registration with one redirect URI |
| Offline desktop use | Unchanged | Unchanged |

Option B is what the server's existing design already points to (one token,
issuer and subject on the user), and it keeps the desktop app free of any
provider-specific code. The Patina server then plays two roles: an OIDC
*relying party* towards the identity provider, and a small OAuth
*authorization server* towards its own clients. That second role is only the
authorization-code-with-PKCE endpoint, the token endpoint and, later, the
device endpoint; it does not need to be a general-purpose OAuth server.

Option A is only worth it if Patina's desktop app must call other APIs at the
institution with the user's identity (for example a hospital PACS or Graph).
Nothing in the plan does.

## The flows

### Desktop app

```mermaid
sequenceDiagram
    participant App as Patina desktop
    participant Browser as System browser
    participant S as Patina server
    participant IdP as Identity provider
    App->>App: listen on 127.0.0.1:random, make PKCE verifier and state
    App->>Browser: open S/auth/authorize?provider=..&redirect_uri=http://127.0.0.1:port/cb&code_challenge=..&state=..
    Browser->>S: GET /auth/authorize
    S->>Browser: redirect to IdP (S's own PKCE, state, nonce)
    Browser->>IdP: sign in (SSO cookie, MFA, whatever the IdP requires)
    IdP->>Browser: redirect to S/auth/callback?code=..
    Browser->>S: GET /auth/callback
    S->>IdP: exchange code (client secret), validate ID token
    S->>S: find or create user by (issuer, subject), apply group mapping, audit
    S->>Browser: redirect to http://127.0.0.1:port/cb?code=one-time&state=..
    Browser->>App: GET /cb (page says "you can close this tab")
    App->>S: POST /auth/token code + PKCE verifier
    S->>App: Patina token (+ refresh token, expiry)
```

Rules from RFC 8252 (OAuth 2.0 for Native Apps) and RFC 9700 (OAuth 2.0
Security Best Current Practice) that apply:

- Use the **system browser**, never an embedded web view: the user's
  existing single sign-on session and password manager work, and the app never
  sees the password. `webbrowser` opens it on all three platforms.
- **Loopback redirect** on `127.0.0.1` with a port picked at run time. The
  Patina server accepts any port on `127.0.0.1` and `[::1]` for its own
  desktop client, which is what RFC 8252 asks of authorization servers.
  Because the server, not the IdP, receives this redirect, the IdP's own
  loopback rules (below) do not matter in option B.
- **PKCE with S256** on both legs: app to server, and server to IdP.
  `state` and `nonce` on the IdP leg.
- The one-time code the server hands back lives for 60 seconds and works once.
- A **custom URL scheme** (`patina://`) is an alternative to loopback, but it
  needs per-OS registration in the installers and can be claimed by another
  app; loopback is simpler and what Google and Microsoft recommend.

### Browser build (WASM)

RFC 10017, *OAuth 2.0 for Browser-Based Applications* (BCP 212, August
2026), ranks three designs and "strongly recommends" the
backend-for-frontend (BFF) for sensitive applications. Patina's server is
already the backend that serves the WASM app and every API call, so the BFF
costs almost nothing:

- `/auth/authorize?provider=..` with no `redirect_uri` means "browser
  sign-in": after the IdP callback the server sets a session cookie and
  redirects to the app.
- Cookie: `Secure`, `HttpOnly`, `SameSite=Strict`, `Path=/`, no `Domain`,
  and a `__Host-` name prefix (RFC 10017 suggests `__Host-Http-`). The value
  is the same opaque Patina token, so the server's token table and
  revocation work unchanged; rename the planned `patina_token` cookie.
- Cross-site request forgery: `SameSite=Strict` plus a required custom header
  (for example `X-Patina: 1`) on every state-changing call.
- The WASM code never holds an access or refresh token, so a script
  injection cannot steal one.

### Headless: CLI, scripts, remote MCP clients, SSH sessions

A device code flow (RFC 8628) lets a tool with no browser print "open
https://server/device and type ABCD-EFGH". Two places could run it:

- **At the identity provider.** Microsoft calls device code flow "a high-risk
  authentication method" and recommends blocking it with Conditional Access
  "wherever possible"; CIS Microsoft 365 benchmarks check that it is blocked.
  Google allows it only for `openid`, `email`, `profile` and a few Drive and
  YouTube scopes. Many hospitals will have it switched off.
- **At the Patina server (recommended).** The server issues the user code;
  the user opens `/device` in any browser, signs in with the normal browser
  flow above, and approves. The IdP only ever sees an ordinary web sign-in, so
  Conditional Access blocks on device code do not apply. Show the requesting
  tool's name, IP address and time on the approval page, expire codes after
  10 minutes, and audit approvals, since device-code phishing is the known
  abuse.

Long-running automation should keep using named, revocable Patina tokens that
an administrator or the user creates (the `token.name` column exists), not a
person's session.

Remote MCP: the MCP authorization specification is built on OAuth 2.1, with
the MCP server acting as a protected resource. Because the Patina server is
already the authorization server for its own clients under option B, the same
endpoints can serve MCP clients later. That belongs with the remote MCP work,
not here.

## Sessions, refresh and offline use

- **Session length.** The server issues a Patina token with an expiry set per
  provider (default 12 hours idle, 7 days absolute, configurable) and a
  refresh token. RFC 9700 says refresh tokens for public clients must be
  either sender-constrained or rotated on every use; rotate them, and treat
  reuse of an old refresh token as theft (revoke the whole family).
- **Re-checking the IdP.** On refresh, the server refreshes its own IdP
  session (it kept the IdP refresh token, encrypted, if the IdP issued one)
  or, if it cannot, sends the user through the browser again. With the IdP's
  single sign-on cookie this is usually one click and no password. This is
  where a user disabled at the IdP loses access: at the latest when their
  Patina token next refreshes.
- **Faster revocation**, if a site needs it: OIDC Back-Channel Logout (the IdP
  calls the server when a session ends) or SCIM deprovisioning (below).
  Neither is needed for a first version.
- **Offline.** Local projects never need sign-in. Server projects need the
  server; whether a desktop app may keep a readable offline copy of a server
  project is a data-policy question that belongs with the PHI flag, not with
  sign-in.
- **Binding tokens to a device** (DPoP, RFC 9449) is possible later. It makes
  a stolen desktop token useless on another machine, at the cost of a key per
  install. Not needed for a first version.

## Storing tokens on each OS

Today the token sits in `servers.json` in the settings folder. Move it to the
operating system's credential store and keep only the server URL and account
name in `servers.json`.

| OS | Store | Crate |
| --- | --- | --- |
| macOS | Keychain | `apple-native-keyring-store` |
| Windows | Credential Manager | `windows-native-keyring-store` |
| Linux desktop | Secret Service (GNOME Keyring, KWallet) | `dbus-secret-service-keyring-store` |
| Linux without a keyring (servers, CI, SSH) | file readable only by the user, as today, with a warning | none |

`keyring` 4.x is now split into `keyring-core` plus one store crate per
platform, all maintained under the open-source-cooperative organisation
(store crates released between May and December 2026). Use `keyring-core`
with the three native stores behind `cfg(target_os)`, and fall back to the
file. The key is the server URL plus account name, which also handles signing
in to several servers, or as two accounts on one server.

## Providers

| Provider | What the server needs | Groups and roles | Things to know |
| --- | --- | --- | --- |
| **Any OIDC issuer** | issuer URL (discovery), client id and secret, scopes | a configurable claim | the generic path; everything below is configuration on top of it |
| **Keycloak** | realm issuer URL, a confidential client with standard flow | add a "Group Membership" or role mapper to the client so `groups` or `roles` appear in the ID token | brokers SAML 2.0 and OIDC identity providers and federates LDAP and Active Directory, so it is the answer for SAML-only or LDAP-only sites; Cytomine and Orthanc both use it |
| **Microsoft Entra ID** | tenant issuer (`https://login.microsoftonline.com/{tenant}/v2.0`), web platform redirect URI, client secret or certificate | prefer **app roles** (a `roles` claim); a `groups` claim is dropped above 200 groups (150 in SAML) and replaced by an overage marker that requires a Microsoft Graph call | for multi-tenant (`common`) the issuer differs per tenant, so validate `iss` against the `tid` claim and an allow-list of tenants; `http://localhost` redirects ignore the port, but `127.0.0.1` with `http` can only be added through the app manifest, and `[::1]` is not supported (matters only for option A) |
| **Google** | issuer `https://accounts.google.com`, a "Web application" OAuth client | none in the ID token; Workspace groups need the Admin SDK or Cloud Identity API and an administrator's consent | restrict to an institution with the `hd` (hosted domain) claim and check it server-side; desktop clients must use loopback (custom schemes and out-of-band copy and paste are no longer supported), which again matters only for option A |
| **Okta, Auth0, Ping, Authentik, Zitadel, Dex** | generic OIDC | usually a `groups` claim configured at the IdP | no special handling expected; test against one in CI only if a user asks |
| **SAML 2.0 only** (older hospital ADFS, Shibboleth and eduGAIN research federations) | not directly | via the broker | put Keycloak (or the site's existing broker) in front; Patina does not implement SAML (see crates) |
| **LDAP or Active Directory only** | not directly | via the broker | Keycloak's LDAP federation; OMERO talks LDAP directly, Patina should not |

Account rules that apply to every provider:

- Identify a user by **issuer plus subject** only, never by e-mail or name,
  which can change or be reassigned. The `UNIQUE (oidc_issuer, oidc_subject)`
  constraint already enforces this.
- Linking an existing password account to an SSO identity is an explicit
  action (an administrator, or the signed-in user proving both), never an
  automatic e-mail match.
- Per provider: `allow_signup` (create users on first sign-in, as OMERO's
  LDAP does), an allow-list (tenant ids, `hd` domains, or a required group
  or role). Password accounts stay available next to SSO by default, for
  people with no SSO (see Decided); a site that wants SSO only can still set
  `disable_passwords`, which keeps one break-glass administrator.

## Mapping IdP groups to Patina groups

OMERO's LDAP support has a good, tested set of options: users are created on
first login, `new_user_group` says which OMERO groups they join (a fixed
group, the user's `ou`, every value of an attribute, a filtered attribute, a
DN attribute mapped through `group_mapping`, or an LDAP query), and
`omero.ldap.sync_on_login` re-reads membership at each login, which can undo
an administrator's manual change. Patina can offer the same ideas over
claims:

```toml
[[auth.oidc]]
id = "hospital"
label = "Sign in with Hospital account"
issuer = "https://login.microsoftonline.com/<tenant>/v2.0"
client_id = "..."
client_secret_file = "/etc/patina/entra.secret"
scopes = ["openid", "profile", "email"]
username_claim = "preferred_username"
groups_claim = "roles"                 # or "groups", or a dotted path
allow_signup = true
sync_on_login = true                   # IdP decides membership; manual edits are overwritten

[[auth.oidc.map]]                      # claim value -> Patina group and role
claim = "Pathology.Reader"
group = "pathology"
role = "member"

[[auth.oidc.map]]
claim = "Pathology.Lead"
group = "pathology"
role = "owner"

[[auth.oidc.map]]
claim_prefix = "study-"                # one Patina group per matching value
group = "{value}"
create = true
level = "read-annotate"
```

- Groups the mapping creates, and memberships it grants, are marked as
  managed by that provider, so `sync_on_login` only adds and removes
  memberships it owns and leaves hand-made groups alone. This avoids OMERO's
  known surprise of a manual change being reverted.
- Server administrator rights come from a mapping too (`admin = true` on a
  rule) or stay manual; never from an e-mail address.
- Every sign-in and every membership change from a mapping goes into the
  audit log with the provider id.

## SCIM provisioning

SCIM 2.0 lets the IdP push users and groups to an application before anyone
signs in, and disable them when they leave. Entra's provisioning service needs
`/Users` (create, get, filter by `userName` and `externalId` with `eq` and
`and`, `PATCH`, soft delete with `active=false`), optionally `/Groups`, and
`/Schemas`; it authenticates with OAuth client credentials or a signed JWT,
and syncs about every 40 minutes.

What it would give Patina: users visible in sharing dialogs before their
first sign-in, and accounts disabled without waiting for a token refresh.
Sign-in mapping already covers group membership. Recommendation: **leave SCIM
out** until a site asks for it; keep the user table's `disabled` flag and the
managed-membership marker so that SCIM can be added without a migration.

## How others do it

| Tool | Sign-in | Lesson for Patina |
| --- | --- | --- |
| **OMERO** | Server: local passwords plus LDAP or Active Directory; users created on first login, groups mapped by `new_user_group`, optional `sync_on_login`. No OIDC or SAML in the server. | Copy the mapping options and create-on-first-login. |
| **omero-oauth** (third-party OMERO.web app) | Adds OAuth2/OIDC sign-in to OMERO.web only, using an admin account to create users and sessions. Users get no password, so desktop clients cannot sign in unless the admin enables `/oauth/sessiontoken` and users copy a token by hand. New users all join one configured default group. | Shows the cost of adding SSO to the web front end only; option B avoids it by giving desktop and web one server-side path. |
| **QuPath** | No accounts of its own. The OMERO extension signs in with OMERO username and password, or as OMERO's public user; one account per server, different accounts on different servers. | Desktop users already expect a per-server sign-in; Patina's per-server token list matches. |
| **Cytomine** | Keycloak is its identity and access management layer and brokers to external OIDC providers (LS-AAI), with a role mapper for brokered users. | Keycloak as the broker for research federations is an accepted pattern in this field. |
| **Orthanc** (DICOM server, with OHIF) | Advanced authorization plugin calls an external web service per request; the companion orthanc-auth-service gets user tokens from Keycloak and returns permissions and labels. | Works, but puts authorization outside the server; Patina keeps permissions in `patina_core::access`. |

## Rust crates

Checked on crates.io on 2026-12-12.

| Crate | Version, last release | Use | Notes |
| --- | --- | --- | --- |
| [`openidconnect`](https://github.com/ramosbugs/openidconnect-rs) | 4.1.0, 2026-10-31; MSRV 1.88; ~20 M downloads | server: discovery, ID token validation, PKCE, nonce, device flow types | mature, same author as `oauth2`. Its `ureq` feature is ureq 2 while Patina uses ureq 3; implement its HTTP client trait over Patina's existing client (a few dozen lines) to keep one TLS stack (rustls with ring) |
| [`oauth2`](https://github.com/ramosbugs/oauth2-rs) | 5.0.0, 2025-01-21; ~72 M downloads | comes with `openidconnect` | stable; no need to depend on it directly |
| `keyring-core` + `apple-native-keyring-store`, `windows-native-keyring-store`, `dbus-secret-service-keyring-store` | 1.1.0 (2026-11-20), 1.0.3, 1.1.0, 1.1.0 | desktop: token storage | `keyring` 4.2.0 (2026-08-29) bundles them; using the parts keeps Linux D-Bus optional |
| [`webbrowser`](https://github.com/amodm/webbrowser-rs) | 1.2.8, 2026-11-29 | desktop: open the system browser | widely used |
| [`jsonwebtoken`](https://github.com/Keats/jsonwebtoken) | 12.0.0, 2026-11-13 | only if SCIM with signed-JWT auth is added | `openidconnect` already validates ID tokens |
| [`axum-oidc`](https://codeberg.org/pfzetto/axum-oidc) | 0.6.0, 2026-05-15; ~62 k downloads | not recommended | small, session-centred middleware; Patina needs its own token table and the broker endpoints anyway |
| [`openid`](https://github.com/kilork/openid) | 0.27.0, 2026-12-11 | alternative to `openidconnect` | active, smaller user base; no reason to switch |
| [`samael`](https://github.com/njaremko/samael) | 0.0.22, 2026-07-07 | not recommended | SAML, still pre-1.0; leave SAML to a broker |
| [`scim_v2`](https://github.com/ShiftControl-io/scim-v2-rust), [`scim-server`](https://github.com/pukeko37/scim-server) | 1.0.0 (2026-09-20), 0.5.3 (2025-09-21) | only if SCIM is built | `scim_v2` is types only, which is what Patina would want |
| [`oauth2-test-server`](https://github.com/rust-mcp-stack/oauth2-test-server) | 0.2.3, 2026-06-24 | tests: in-process mock issuer | or write a tiny mock issuer in the test crate |

The desktop side needs no OIDC crate at all: a loopback listener, `sha2`
and `base64` for PKCE (both already in the workspace), `webbrowser`, and
the keyring crates.

## Testing

- **Unit and integration tests in CI:** an in-process mock OIDC issuer
  (discovery document, JWKS, authorize and token endpoints) started by
  `patina_server::spawn` tests, covering: first sign-in creates the user,
  mapping rules, `sync_on_login` keeps hand-made memberships, wrong `iss`,
  `aud`, `nonce`, expired token, reused one-time code, reused refresh token
  revokes the family, loopback redirect with a non-loopback host refused.
- **Desktop flow end to end:** the `--automation` mode drives sign-in with a
  stub browser opener that follows redirects with an HTTP client.
- **Real providers:** a weekly CI job runs Keycloak in a container (a realm
  export checked into `test-data/`) for the full browser flow. Entra and
  Google need real tenants and secrets, so test them by hand before a
  release, using a free Entra tenant and a Google Cloud project.

## Proposed phase

Phase 9, **Single sign-on**, about 3 to 4 weeks part time. It depends only on
Phase 5, so it can move ahead of Phases 6 to 8 if a hospital deployment needs
it first.

1. Provider configuration, discovery and ID token validation; users by issuer
   and subject; sign-up and allow-lists; audit.
2. The broker endpoints (`/auth/authorize`, `/auth/callback`,
   `/auth/token`) and the desktop loopback flow; providers listed on the
   sign-in dialog from `GET /server`.
3. Browser sessions with `__Host-` cookies for the WASM build.
4. Group and role mapping with managed memberships and `sync_on_login`.
5. Refresh with rotation; tokens in the OS credential store.
6. Server-side device flow for the CLI and remote tools.
7. Optional password for the local app and `patina serve`.
8. Later, on request: SCIM, back-channel logout, DPoP.

**Gate:** the same Keycloak account, and the same Entra ID account, sign in
to the desktop app on macOS and Windows and to the browser build, land in the
groups their roles map to, and lose access within one token lifetime after
being disabled at the IdP; no client secret ships in the desktop app, and no
token is stored in a plain file on macOS or Windows.

## Decided

- 2026-12-12: **Keycloak first, through generic OIDC.** The first provider
  built and tested is Keycloak, using the generic OIDC path with no
  Keycloak-specific code, so Entra ID, Google and others follow as
  configuration. The weekly Keycloak CI job above is part of the first step.
- 2026-12-12: **Passwords stay a normal option.** Password accounts remain
  available alongside SSO on every server, for people whose institution has
  no single sign-on. A server may also run with passwords only.
- 2026-12-12: **The local app may have an optional password.** The desktop
  app with no server, and `patina serve` on one's own computer, can be
  protected by a password the user sets (off by default). Still to design:
  an unlock screen only keeps out someone using the app, not someone reading
  the project files on disk, so real protection needs the project database
  encrypted with a key derived from the password (for example SQLCipher)
  or kept in the OS credential store. Slide files themselves stay where they
  are and are not encrypted by Patina.

## Open questions

- Local app password: an unlock screen only, or encrypted project files too?
- Session length defaults: hospitals often require re-authentication after
  a fixed time; is 12 hours idle and 7 days absolute right?
- Must any site use SAML with no broker available? If so, Patina would need
  SAML support itself, which this page advises against.

## Sources

- [RFC 8252, OAuth 2.0 for Native Apps](https://www.rfc-editor.org/rfc/rfc8252)
- [RFC 8628, OAuth 2.0 Device Authorization Grant](https://www.rfc-editor.org/rfc/rfc8628)
- [RFC 9700, Best Current Practice for OAuth 2.0 Security](https://www.rfc-editor.org/rfc/rfc9700.html)
- [RFC 10017, OAuth 2.0 for Browser-Based Applications](https://www.rfc-editor.org/rfc/rfc10017.html)
- [RFC 9449, DPoP](https://www.rfc-editor.org/rfc/rfc9449)
- [Microsoft: redirect URI restrictions](https://learn.microsoft.com/en-us/entra/identity-platform/reply-url)
- [Microsoft: group claims and app roles](https://learn.microsoft.com/en-us/security/zero-trust/develop/configure-tokens-group-claims-app-roles)
- [Microsoft: Conditional Access authentication flows (device code)](https://learn.microsoft.com/entra/identity/conditional-access/concept-authentication-flows)
- [Microsoft: SCIM provisioning for Entra ID](https://learn.microsoft.com/en-us/Entra/Identity/app-provisioning/use-scim-to-provision-users-and-groups)
- [Google: OAuth 2.0 for desktop apps](https://developers.google.com/accounts/docs/OAuth2InstalledApp)
- [Google: OAuth 2.0 for limited-input devices](https://developers.google.com/accounts/docs/OAuth2ForDevices)
- [Keycloak server administration guide](https://www.keycloak.org/docs/latest/server_admin/index.html)
- [OMERO: LDAP authentication](https://omero.readthedocs.io/en/stable/sysadmins/server-ldap.html)
- [omero-oauth](https://github.com/labsyspharm/omero-oauth)
- [QuPath: OMERO extension](https://qupath.readthedocs.io/en/0.6/docs/advanced/omero.html)
- [Cytomine: configuration (Keycloak and LS-AAI)](https://mont-cloud16.segi.ulg.ac.be/admin-guide/ce/configuration)
- [Orthanc: advanced authorization plugin](https://orthanc.uclouvain.be/book/plugins/authorization.html)
