# Single sign-on

A Patina server can let people sign in with their institution's account
through any OpenID Connect (OIDC) identity provider: Keycloak, Microsoft
Entra ID, Google, Okta, Authentik and others. Passwords stay available next
to it. The research and the reasons for this design are in
[reference/sign-in.md](reference/sign-in.md).

The server is the only OIDC client of the identity provider. The desktop
app, the browser version and headless tools never talk to the provider
directly: after the provider's sign-in, the server hands them the same kind
of Patina token a password sign-in gives. So permissions, groups, the audit
log and revocation work the same whichever way someone signed in, and the
identity provider needs one registration with one redirect address.

## Setting up the server

Put the providers in a settings file, `server.toml` in the server's data
folder, or any file given with `--config`:

```toml
[server]
# Where people reach the server. The provider sends them back to
# <public_url>/api/v1/auth/oidc/callback, which must be registered there.
public_url = "https://patina.example.org"

[auth]
# Refuse passwords for everyone but server administrators (default false).
disable_passwords = false
# A sign-in unused this long ends (default 720; 60 in PHI mode).
# idle_minutes = 60

[[auth.oidc]]
id = "hospital"                          # used in URLs and the audit log
label = "Sign in with Hospital account"  # the button text
issuer = "https://sso.example.org/realms/hospital"
client_id = "patina"
client_secret_file = "/etc/patina/oidc.secret"
groups_claim = "groups"                  # or "roles", or a dotted path such as "realm_access.roles"
```

```sh
patina-server --data /srv/patina --config /etc/patina/server.toml --tls-cert cert.pem --tls-key key.pem
```

The server prints each provider when it starts. It fetches the provider's
discovery document at the first sign-in (and hourly after that), so it
starts even when the provider is down; a sign-in then fails with a clear
message instead.

Every key of a provider block:

| Key | Default | What |
| --- | --- | --- |
| `id` | (required) | Letters, digits, `-` and `_` |
| `label` | `Sign in with <id>` | Button text in the app and the browser |
| `issuer` | (required) | The issuer URL; `<issuer>/.well-known/openid-configuration` must answer |
| `client_id` | (required) | |
| `client_secret_file`, `client_secret` | (one required) | Prefer the file (first line is the secret) |
| `scopes` | `openid profile email` | |
| `username_claim` | `preferred_username` | New users' login comes from it (then `email`, then the subject) |
| `name_claim` | `name` | Display name, updated at each sign-in |
| `groups_claim` | `groups` | A list of strings or one string; dots reach into objects |
| `allow_signup` | `true` | Create a Patina user at first sign-in. With `false` an administrator links accounts first |
| `required_groups` | none | Only people with one of these values in the groups claim may sign in |
| `allowed_emails` | none | Only people whose e-mail address the provider has confirmed and this list names may sign in (below) |
| `allowed_emails_help` | none | What someone left out is told to do, such as whom to write to |
| `admins` | none | Whole e-mail addresses of server administrators, which the provider has to confirm. For a provider that sends no groups |
| `one_account_per_email` | `false` | A person is their confirmed e-mail address, not the provider's id for them (below) |
| `signed_out_url` | none | Signing out in a browser also ends the session at the provider, which then sends the browser to this address (below) |
| `sync_on_login` | `true` | Each sign-in re-applies the mapping (see below) |
| `ca_file` | system trust store | A PEM CA certificate for a provider with an in-house CA |
| `map` | none | Group mapping rules (below) |

Users are identified by the provider's issuer and subject, never by login
or e-mail, which can change or be reused. A login that is already taken
gets `-2`, `-3`... added. To let an existing password account sign in
through the provider instead of getting a new account, link it by hand:

```sh
patina-server --data /srv/patina user link alice https://sso.example.org/realms/hospital 0b6c1e1a-...
```

## Letting in institutions

On a server open to more than one institution, `allowed_emails` says who may
sign in: a whole institution, or single people.

```toml
allowed_emails = ["@hospital.org", "@research.hospital.org", "jo@example.com"]
allowed_emails_help = "To add your institution, write to help@example.org."
```

- The provider must say the address is confirmed (`email_verified` in the ID
  token). Without that nobody gets in, whatever their address.
- `@hospital.org` does not cover `@research.hospital.org`: list both.
- The list is checked at every sign-in. Taking an address off it does not end
  a sign-in that is already open, which lasts 7 days at most; disable the
  account to end it at once.
- Someone left out gets no account, and `login_refused` goes into the audit
  log.

A service such as Auth0 can offer several ways in, such as Google or an
e-mailed code, and gives the same person another id for each. With
`one_account_per_email = true` both open one Patina account. Set it before
anyone signs in: accounts made without it are not found by address. Use it
only where every way in proves that the address is the person's, and where
addresses are not handed on to someone else, who would get the account too.

## Signing out

Signing out ends the Patina session. The provider keeps its own, so the next
"Sign in" in that browser may ask for nothing. That is right for an
institution's sign-in, which other programs share. Where the provider serves
Patina alone, set `signed_out_url` to the page people come back to, such as
`https://patina.example.org/app/`, and add the same address at the provider
(Auth0: "Allowed Logout URLs"). Signing out then ends both. Someone who came
in with Google stays signed in to Google itself.

## Mapping groups

Rules turn values of the groups claim into Patina groups and roles, like
OMERO's LDAP `new_user_group` options:

```toml
[[auth.oidc.map]]
claim = "pathology-readers"   # exactly this value
group = "pathology"
role = "member"               # or "owner"

[[auth.oidc.map]]
claim = "pathology-leads"
group = "pathology"
role = "owner"

[[auth.oidc.map]]
claim_prefix = "study-"       # every value starting with study-
group = "Study {suffix}"      # {value} is the whole value, {suffix} what follows the prefix
create = true                 # make the group if it is missing...
level = "read-annotate"       # ...with this permission level

[[auth.oidc.map]]
group = "everyone"            # no claim: everyone who signs in

[[auth.oidc.map]]
claim = "patina-admins"
admin = true                  # server administrator
```

- When two rules give the same group, the higher role wins.
- A rule's group must exist unless it has `create = true`; otherwise the
  rule is skipped with a warning in the log.
- Memberships a provider grants are marked as managed by it. With
  `sync_on_login`, each sign-in adds what the claims give and removes the
  provider's own memberships they no longer give. **Memberships made by
  hand are never touched**, and changing a managed membership by hand
  (in the app or with `group member`) makes it a hand-made one.
- Administrator rights from a rule are taken back the same way, but only if
  that provider gave them.
- Every sign-in, user created, group created and membership changed goes
  into the audit log with the provider's id.

## What to set up at the provider

Register one confidential web client ("standard" or "authorization code"
flow) with the redirect URI `https://patina.example.org/api/v1/auth/oidc/callback`
and put the groups or roles you map into the **ID token**.

**Keycloak.** In the realm, create a client with *Client authentication*
on and *Standard flow* only, the redirect URI above, and *PKCE method*
S256. Under its dedicated scope, add a *Group Membership* mapper with token
claim name `groups`, *Full group path* off and *Add to ID token* on (or a
*User Realm Role* mapper and `groups_claim = "realm_access.roles"`). The
issuer is `https://<host>/realms/<realm>`. Keycloak can itself broker SAML
(ADFS, Shibboleth, eduGAIN) and LDAP or Active Directory, which is how a
site with only those reaches Patina. A complete test realm is in
[crates/patina-server/tests/keycloak/patina-realm.json](https://github.com/jim-bo/patina/blob/main/crates/patina-server/tests/keycloak/patina-realm.json).

**Microsoft Entra ID.** Register a *Web* app with the redirect URI above
and a client secret. Prefer app roles over groups (`groups_claim =
"roles"`), because a `groups` claim is replaced by an overage marker for
people in more than 200 groups. The issuer is
`https://login.microsoftonline.com/<tenant-id>/v2.0`, and
`username_claim = "preferred_username"` gives the UPN.

**Google.** Create a *Web application* OAuth client. The issuer is
`https://accounts.google.com`. Google puts no groups in the ID token, so use
a catch-all rule for a default group and add people to other groups by
hand. Set `username_claim = "email"`, because Google sends no user name. To
let in only the accounts of your Google Workspace domain, set
`groups_claim = "hd"` and `required_groups = ["example.org"]`; private Google
accounts have no `hd` and are refused. Do not use `allowed_emails =
["@example.org"]` for that: a private Google account can carry an address of
your domain, and [Google says](https://developers.google.com/identity/openid-connect/openid-connect)
to go by `hd`. Name the administrators in `admins`. For a server on Google Cloud,
[a script](google-cloud.md#signing-in-with-google-instead) sets all of this.

Entra ID and Google are configuration only; they have not been tested
against real tenants yet.

## Signing in

**Desktop app.** *Sign in to a server…* asks for the address and then shows
a button per provider above the password fields. The button opens the
system browser, where the provider's own page (with its single sign-on
cookie, password manager and MFA) does the rest; the app listens on
`127.0.0.1` for the answer and exchanges a one-time code with PKCE, so
nothing secret passes through the browser's address bar for long and no
client secret ships with the app. Home shows *Finish signing in in your
browser* until then. Tokens are kept in the macOS Keychain, the
Windows Credential Manager or the Secret Service (GNOME Keyring, KWallet);
`servers.json` keeps only the address and login. Where there is no
credential store, the token stays in `servers.json`, readable only by you.

**Browser version.** The server's sign-in page (`/sign-in`, and the box on
the landing page at `/`) shows a button per provider next to the password
form; the page goes to the provider and comes back signed in with the
HttpOnly session cookie, to the address it started from ([web.md](web.md)).
The page never holds a token. The buttons' order, the page's text and its
look are set in `[site]` ([site.md](site.md)).

**Without a browser** (`--headless`, an SSH session, an agent): *No browser
here? Sign in with a code instead*, or the `server.sign-in-device` command,
shows a code such as `BCDF-GHJK` and an address, `https://patina.example.org/device`.
Open it in any browser, check the tool's name, address and time it shows,
and sign in with a provider or a password. The tool picks up its token
within a few seconds. Codes last 10 minutes and work once, and *This was
not me* refuses one. This device flow is the Patina server's own, so it
works even where the hospital blocks the identity provider's device-code
flow.

Every sign-in gives a session that ends after 12 hours unused or 7 days at
most; signing in again with the provider is usually one click. Someone
disabled at the provider can still use a session they already have until it
ends; disable them in Patina too (`PATCH /users/{login}`) to cut it at once.

Agent commands: `server.sign-in-methods` (what a server offers, before
signing in), `server.sign-in-sso`, `server.sign-in-device`, and the
existing `server.sign-in`, `server.list` (which shows a sign-in waiting for
the person, with the device code) and `server.sign-out`.

## Wrong passwords

Password sign-in slows down after repeated failures; single sign-on is not
affected. After 10 failed sign-ins to one account, each further attempt
waits 1 second, then 2, 4, 8... up to 15 minutes, and is refused with
`429 Too Many Requests` and a `Retry-After` header until then, without the
password being checked. A correct password clears the account's count.
There is no hard lockout, so nobody can lock another person out for good
by guessing at their account. One address (an IPv6 /64) gets 100 failures
across all accounts before the same delays apply, which slows down someone
trying one password on many accounts. Loopback addresses are not counted,
since behind a reverse proxy every caller looks like the proxy; the
per-account limit still applies there. Counts are forgotten a day after
the last attempt. Failed sign-ins are in the audit log as `login_failed`.

All of it can be changed in `server.toml` (a limit of 0 turns it off):

```toml
[auth.rate_limit]
after_failures = 10        # per account
ip_after_failures = 100    # per address
first_delay_secs = 1       # doubles with each further failure
max_delay_secs = 900
forget_after_secs = 86400
```

## Routes

| Route | What |
| --- | --- |
| `GET /api/v1/server` | `sign_in` (`password`, `oidc`) and `providers` (`id`, `label`) |
| `GET /api/v1/auth/oidc/{provider}/authorize` | Start a sign-in. Desktop: `redirect_uri` (a `http://127.0.0.1:PORT/` or `[::1]` loopback), `code_challenge` (S256), `state`, `client`. Browser: optional `next`, a path on this server to return to (default `/`). Device approval: `device=USER-CODE` |
| `GET /api/v1/auth/oidc/callback` | The provider's redirect back |
| `POST /api/v1/auth/token` | Form-encoded. `grant_type=authorization_code` with `code`, `code_verifier`, `redirect_uri`; or `grant_type=urn:ietf:params:oauth:grant-type:device_code` with `device_code`. Answers `access_token`, `token_type`, `expires_in`, `user`, or an OAuth error (`invalid_grant`, `authorization_pending`, `slow_down`, `access_denied`, `expired_token`) |
| `POST /api/v1/auth/device` | Form-encoded `client`: a device code, user code and `verification_uri` (RFC 8628) |
| `GET, POST /device` | The page where a person types a code and approves or refuses it |
| `GET, POST /sign-in`, `POST /sign-out` | The server's sign-in page and form ([site.md](site.md)) |

The provider's answer must come back to the browser that started the
sign-in (a short-lived cookie checks this), so a sign-in link someone else
made cannot sign you in as them.

## Testing

`crates/patina-server/tests/sso.rs` covers the broker's refusals, device
sign-in with a password and turning passwords off without a provider, and,
when `PATINA_TEST_KEYCLOAK` points at a Keycloak that has imported the test
realm, the desktop, browser and device flows through Keycloak's real login
page, group mapping and `sync_on_login`, required groups, sign-up turned
off, disabled users, one-time codes and the browser binding. CI runs
Keycloak 26.4 in a container on Linux for these. To run them locally:

```sh
docker run -d --name keycloak -p 8180:8080 \
  -e KC_BOOTSTRAP_ADMIN_USERNAME=admin -e KC_BOOTSTRAP_ADMIN_PASSWORD=admin \
  -v "$PWD/crates/patina-server/tests/keycloak:/opt/keycloak/data/import:ro" \
  quay.io/keycloak/keycloak:26.4 start-dev --import-realm
PATINA_TEST_KEYCLOAK=http://127.0.0.1:8180 cargo test -p patina-server --test all sso::
```

(or unpack Keycloak's release archive and run
`bin/kc.sh start-dev --import-realm --http-port 8180` with the realm file
in `data/import/`). The test users are `alice`, `bob` and `carol`, with
passwords `alice-password` and so on.

## Not yet

- Refresh tokens with rotation: a session ends at its limit and you sign in
  again.
- Back-channel logout and SCIM provisioning, so that disabling someone at
  the provider ends their Patina sessions at once.
- The optional password for the desktop app and `patina serve` on one's
  own computer.
- Remote MCP clients signing in with OAuth (they use a token for now).
