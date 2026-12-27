# PHI mode

One setting for a server that holds patient data. In `server.toml`:

```toml
[server]
phi_mode = true
public_url = "https://patina.example.org"

[[auth.oidc]]              # see sign-in.md
id = "hospital"
issuer = "https://sso.example.org/realms/hospital"
client_id = "patina"
client_secret_file = "/etc/patina/oidc.secret"
```

Ask what is missing before turning it on, with the options the server is
started with:

```sh
patina-server --data /srv/patina --https-proxy phi-mode
```

**PHI mode does not make a server HIPAA compliant.** It turns on what Patina
can do. Compliance is the institution's, and covers things no program can
see; [what is left](#what-is-left-to-you) is below.

## What it does

| Protection | Without PHI mode |
| --- | --- |
| Starts only with HTTPS: its own certificate, or `--https-proxy` | Plain HTTP works, with a warning |
| Starts only with single sign-on over HTTPS. Passwords work for administrators alone, as the way in when it is down | Passwords work for everyone |
| A sign-in ends after an hour unused (`[auth] idle_minutes`, up to 720) and after 7 days at most | 12 hours unused for browsers and single sign-on; a password sign-in from the desktop app or a script never ends |
| No guests, no slide files served without an account, no `publish-static` | Each can be turned on |
| The [access log](access-log.md) is on, and a read it cannot record is refused | On, but a read goes through when it cannot be recorded |
| Only [approved AI connections](ai-approval.md) see slides that may hold patient data | Any agent sees what its user may |
| The automatic PHI check runs on every slide added | On unless turned off |
| Projects are shared [only inside their group](server.md#sharing-one-project), unless `[sharing] outside_group = true` | Also with other people and groups on the server |

These win over the rest of the file, unless the table names a setting for it: `[access_log] required = false`, for
example, changes nothing. Where the file asks for the opposite (guests), or
something is missing, the server does not start and lists all of it.

Tokens an administrator issues with an end date, for an approved AI
connection or with `user token`, last until that date (366 days at most).

The first start in PHI mode ends every sign-in that had no end. People sign
in again. A script or a [worker](storage.md#jobs-next-to-the-data) needs a
token with one:

```sh
patina-server --data /srv/patina user token gpu-worker --days 180
```

`patina serve`, the server one person runs on their own computer, has no PHI
mode.

## What is left to you

- **Encrypting the disk**, and the backups. Patina stores slides, DICOM files
  and its databases as they are, and cannot tell whether the disk is
  encrypted.
- **Backups that are tried.** `deploy/backup.sh` copies the databases, the
  DICOM files and the de-identified copies, not slides kept in folders of
  their own.
- **The proxy**, with `--https-proxy`: Patina takes your word that it is
  there and that nobody can reach the server around it.
- **Two-step sign-in**, at the identity provider.
- **Reading the access log**, and keeping a copy of it elsewhere (`export_dir`).
- **The desktop app.** Files opened from someone's own computer do not go
  through the server. An AI agent connected to the app itself
  (`patina --mcp`) is kept from this server's slides, and from files on that
  computer only where [its own setting](ai-approval.md#the-desktop-app) says
  so.
- Agreements, risk analysis, training and the rest of the rule.
