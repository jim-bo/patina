# Running a public server

This page sets up a public Patina server on a small virtual machine behind
Cloudflare. Anyone can sign in and work on public slides; it is not for patient
data. [Ways to run Patina](ways-to-run.md) compares it with a server inside your
own network and the others.

**Nobody has run this recipe from start to finish yet.** patina.bio runs as [a
view-only site](view-only.md) instead. One problem is known: all visitors count
as one address, so with the settings here only five guests a day get in, from everyone together
([#521](https://github.com/jim-bo/patina/issues/521)).

- **Slides.** They stream from public datasets (CAMELYON16, TCGA, IDC,
  ORION). The server never stores slide files.
- **Visitors.** They sign in with a social account through Auth0, or try
  Patina as a guest.
- **Their work.** Annotations, projects and other small data are kept on the
  server, and the web viewer, the desktop app and agents (over `/mcp`) all
  reach them.

The pieces, with `demo.example.org` standing for your domain:

| Piece | What it does |
| --- | --- |
| A VM (2 vCPU, 4 GB, 40 GB disk or more) | Runs `patina-server` and `cloudflared` in Docker |
| Cloudflare (free plan) | DNS for the domain, the Tunnel, the edge cache for public tiles |
| Cloudflare R2 | Nightly copies of the server's databases |
| Auth0 (free plan) | Sign-in with Google, GitHub, Microsoft and others |
| GitHub | Has the server's image, `ghcr.io/jim-bo/patina-server`, ready to use |

Nothing on the VM listens on a public port. `cloudflared` dials out to
Cloudflare, and Cloudflare sends the domain's traffic back through that
connection.

The files are in the repository's `deploy/` folder:

| File | What it is |
| --- | --- |
| `server.toml` | The demo's settings: catalog-only slides, guests, limits, Auth0, the notice and the terms of use |
| `theme/terms.md` | The terms of use visitors accept first |
| `docker-compose.yml` | Patina and `cloudflared` together |
| `backup.sh` | The nightly backup to R2 |
| `Dockerfile` | The image that releases publish as `ghcr.io/jim-bo/patina-server` |

## 1. Accounts and settings (once)

1. **Domain on Cloudflare.**
   1. Add the domain to Cloudflare (Websites > Add a site, free plan).
   2. Set the name servers that Cloudflare shows at your registrar.
2. **R2 bucket.**
   1. Go to R2 > Create bucket and name it `patina-backups`.
   2. Under R2 > Manage API tokens, make a token with *Object Read & Write*
      on that bucket only.
   3. Note the access key, the secret and the S3 endpoint
      (`https://<account>.r2.cloudflarestorage.com`).
3. **Auth0.**
   1. Create a tenant in a US region. In Applications > Create Application,
      choose *Regular Web Application*.
   2. Under Settings:
      - Allowed Callback URLs: `https://demo.example.org/api/v1/auth/oidc/callback`
      - Allowed Logout URLs: `https://demo.example.org/`
   3. Note the Domain, the Client ID and the Client Secret.
   4. Under Authentication > Social, turn on the providers you want, such
      as Google, GitHub, Microsoft or Apple.

## 2. The VM

Any small Linux VM works. US East keeps it close to the AWS buckets the
slides stream from. Install Docker, then:

```sh
sudo mkdir -p /opt/patina/data/theme && cd /opt/patina
# deploy/ from the repository
curl -fsSLO https://raw.githubusercontent.com/jim-bo/patina/main/deploy/docker-compose.yml
curl -fsSL -o data/server.toml https://raw.githubusercontent.com/jim-bo/patina/main/deploy/server.toml
curl -fsSL -o data/theme/terms.md https://raw.githubusercontent.com/jim-bo/patina/main/deploy/theme/terms.md
```

1. In `data/server.toml`, set `public_url` (your site's address),
   `issuer` (`https://<Auth0 domain>/`, with the trailing slash) and
   `client_id`.
2. Put the client secret in `data/auth0.secret`:
   `sudo sh -c 'cat > data/auth0.secret' && sudo chmod 600 data/auth0.secret`,
   then paste the secret and press Ctrl-D.
3. The container runs as user 10001, so give it the folder:
   `sudo chown -R 10001 data`.
4. Make the first administrator. They sign in with a password, at
   `/sign-in?password`:

   ```sh
   docker compose run --rm patina user add admin --admin   # then type the password and press Enter
   ```

## 3. The Tunnel

1. In Cloudflare, go to Zero Trust > Networks > Tunnels > Create a tunnel,
   choose *Cloudflared*, and name it `patina`.
2. Copy the token from the install command it shows (the long string after
   `--token`).
3. Under Public hostnames, add one:
   - Hostname: `demo.example.org` (path left empty)
   - Service: `http://localhost:7171`. `cloudflared` shares Patina's network,
     so that Patina counts each visitor under their own address and not all of
     them under the tunnel's. A tunnel set up before with `http://patina:7171`
     needs this changed too.
4. Start both containers:

   ```sh
   cd /opt/patina
   echo "TUNNEL_TOKEN=<the token>" | sudo tee .env >/dev/null && sudo chmod 600 .env
   docker compose up -d
   docker compose logs -f patina     # "Patina server on http://0.0.0.0:7171"
   ```

`https://demo.example.org` now shows the landing page.

## 4. Caching public tiles

Tiles of public-dataset images are sent with `Cache-Control: public`, but
Cloudflare caches only some file types unless told to. To cache them:

1. Go to Caching > Cache Rules > Create rule.
2. Set *When incoming requests match* to: URI Path starts with
   `/api/v1/images/`.
3. Set *Cache eligibility* to *Eligible for cache*. Edge TTL: use the
   origin's cache-control header.

Tiles of anything else (a project's own slides, or images that aren't
public) are `private` and never cached. Responses that need a sign-in vary
with it.

## 5. Nightly backup

On the VM, install `sqlite3` and `rclone`, then:

```sh
rclone config create r2 s3 provider=Cloudflare \
  access_key_id=<key> secret_access_key=<secret> \
  endpoint=https://<account>.r2.cloudflarestorage.com
sudo curl -fsSL -o /opt/patina/backup.sh https://raw.githubusercontent.com/jim-bo/patina/main/deploy/backup.sh
sudo chmod +x /opt/patina/backup.sh
/opt/patina/backup.sh /opt/patina/data r2:patina-backups/nightly   # try it once
( crontab -l 2>/dev/null; echo "17 3 * * * /opt/patina/backup.sh /opt/patina/data r2:patina-backups/nightly" ) | crontab -
```

The script takes consistent copies of `server.db`, the job list, the access log
and every project file while the server runs, and keeps one folder per weekday.
DICOM files and de-identified copies are kept once, in `files/`, and only new
ones are sent each night. One deleted on the server stays in `files-removed/` for a week.
Slides Patina reads from slide folders or buckets are not in the backup.

The backup holds patient data when the server does: give the bucket the same
protection.

To restore:

1. Set `read_only = true`, or stop the server.
2. Copy a day's folder back into `data/`, then what is in `files/`
   (`dicom/` and `deidentified/`) beside it. For an older day, add the files
   under `files-removed/` for the days since.
3. Start the server again.

## Upgrading

```sh
cd /opt/patina
docker compose pull && docker compose up -d
```

The image tag `latest` follows the newest release. To pin a version, put it
in `docker-compose.yml` (`ghcr.io/jim-bo/patina-server:0.2.0`).

The server upgrades its database on first start. Take a backup first. For
a long upgrade, set `read_only = true` beforehand: visitors can still look
around, but can't change anything.

## Turning things down

All of these are in `server.toml`. Changes take effect after
`docker compose restart patina`.

| If... | Set |
| --- | --- |
| Too many guests | `[guests] per_hour` lower, or `enabled = false` |
| One visitor sends too many requests | `[limits.rate]` lower |
| Storage grows | `[limits] max_annotation_mb_per_user`, `max_revisions_per_slide`, `idle_days` lower |
| Something has gone wrong | `[server] read_only = true` |

Every visitor and guest is an ordinary account. The audit log
(`GET /api/v1/audit`, administrators only) records sign-ins, guest accounts,
projects and expiries.
