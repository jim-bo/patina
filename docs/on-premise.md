# Patina on your own hardware

This page sets up Patina inside an institution's own network with Docker
Compose: a server, a worker that runs jobs next to the slides, and nothing
that depends on a cloud. People sign in through a Keycloak you already run; if
you have none, the setup can run one too. For a public server behind Cloudflare, see
[Running a public server](deploy.md).

| Part | What it does |
| --- | --- |
| `patina` | Accounts, projects, annotations, the browser version and slide tiles, over HTTPS |
| `worker` | Cell detection. Runs beside the server, on another computer, or for a server somewhere else |

The files are in the repository's `deploy/on-premise/` folder.

## What you need

- A Linux server (x86-64) with Docker and its compose plugin, 2.20 or later.
- The slides in a folder on it: a local disk, or a mounted NFS or SMB share.
  Patina only reads it. User 10001 must be able to read the files.
- A local disk for this folder. The databases must not be on a network share,
  because SQLite's locks are not reliable there.
- A Keycloak, or another OpenID Connect (OIDC) provider, for everyone but
  administrators to sign in with. It can be added later.
- For patient data: encrypted disks and a certificate.

## Set it up

```sh
git clone --depth 1 https://github.com/jim-bo/patina.git
cp -r patina/deploy/on-premise /opt/patina && cd /opt/patina
./setup.sh --host patina.example.org --slides /mnt/pathology/slides
docker compose up -d
```

`setup.sh` asks for the first administrator's password. It writes:

| | |
| --- | --- |
| `.env` | What Docker Compose reads: which parts run, the image, the slide folder, the port, the cache |
| `config/server.toml` | The server's settings: single sign-on, storage locations, PHI mode |
| `certs/`, `trust/ca.crt` | A test certificate, if you have not put your own in `certs/` |
| `secrets/` | The worker's token, the secret Patina shows Keycloak, and the keys of buckets |
| `data/` | Accounts, projects and annotations. **This is what to back up** |

Run it again whenever you like: it keeps what is there.

**Your own certificate.** Put the chain in `certs/server.crt` and the key in
`certs/server.key`. If your institution signs its own certificates, put its CA
certificate in `trust/ca.crt`, or delete that file if a public authority signed
yours. Then run `./setup.sh` and `docker compose restart`. The certificate must
name the address given with `--host`.

Now [let people in](#who-may-sign-in), sign in, make a project, and add slides
from **Slides**.

## Who may sign in

**With the Keycloak you already run.** Give the address of its realm, now or on
the first run:

```sh
./setup.sh --sign-in https://keycloak.example.org/realms/main
docker compose restart patina
```

If its certificate comes from an in-house authority, add
`--sign-in-ca authority.crt`. Then, in that realm:

1. **Clients > Import client**: choose `secrets/keycloak-client.json`, which
   `setup.sh` made with the right addresses and secret. Save, and delete the
   file.
2. Make the groups below and put people in them.

| Keycloak group | In Patina |
| --- | --- |
| `patina-users` | May sign in |
| `patina-admins` | Administrator |
| `lab-<name>`, if you like | Also a member of the Patina group `<name>`, made at the first sign-in |

Someone in neither of the first two cannot sign in. To use groups you have
already, change the names at the end of `config/server.toml`;
[Single sign-on](sign-in.md) explains the rules, and other OIDC providers. The
administrator that `setup.sh` made still signs in with a password, at
`/sign-in?password`, for when Keycloak is down.

**With no Keycloak yet.** Add `--with-keycloak` to the first run of `setup.sh`.
Keycloak then runs beside Patina with its own database, at the same address on
port 8443, already connected.

- Its console is at `https://patina.example.org:8443/admin`. Sign in as `admin`
  with the password in `secrets/keycloak/keycloak.env`, make yourself a
  permanent administrator, and delete that first account.
- Add people and groups in the realm **Patina**, or connect a directory under
  **User federation** (Active Directory, LDAP) or **Identity providers** (SAML,
  OIDC).
- Back up its database as well:
  `docker compose exec -T keycloak-db pg_dump -U keycloak keycloak > keycloak.sql`

## Day to day

| To | Run |
| --- | --- |
| See what is running, and whether it is healthy | `docker compose ps` |
| Read the log | `docker compose logs -f patina worker` |
| Apply a change to `.env` | `docker compose up -d` |
| Apply a change to `config/server.toml` | `docker compose restart` |
| Run more jobs at once | `docker compose up -d --scale worker=3` |
| Get the detection models | `docker compose run --rm patina models download`, then `docker compose restart` |
| Upgrade | Back up, `docker compose pull`, `docker compose up -d` |
| Stop, keeping the data | `docker compose down` |

Every command of `patina-server` works after `docker compose run --rm patina`.
To stay on one version, name it in `.env`
(`PATINA_IMAGE=ghcr.io/jim-bo/patina-server:<version>`).

**Back up** every night with the script the public server uses. Its destination
can be a folder. Run it as root, with `sqlite3` and `rclone` installed:

```sh
/path/to/patina/deploy/backup.sh /opt/patina/data /mnt/backup/patina
```

Keep `config/`, `certs/` and `secrets/` somewhere safe as well: they are not in
it. To restore, stop Patina, copy a day's folder into `data/`, then what is in
`files/`, and run `./setup.sh` and `docker compose up -d`.

## Before patient data goes in

1. Replace the test certificate, and set up sign-in, with two steps in
   Keycloak.
2. Ask what is missing: `docker compose run --rm patina phi-mode`.
3. Turn on `phi_mode` and read [what is left to you](phi-mode.md#what-is-left-to-you).

The slide cache and the backup hold patient images too. Put them on encrypted
disks.

## With no way out to the internet

Nothing in the setup needs the internet once the images are there. Fetch them on
a computer that has a connection and carry them over:

```sh
docker pull ghcr.io/jim-bo/patina-server:latest
docker save ghcr.io/jim-bo/patina-server:latest | gzip > patina-image.tar.gz
# on the server
docker load < patina-image.tar.gz
```

`--with-keycloak` needs two more: the ones named in `compose.keycloak.yaml`.

The catalog of public slides does not work there. For detection models, see
[installing the models](analysis.md#installing-the-models).

## With a bucket or a cloud

**Slides in a bucket.** Uncomment the second `[[storage]]` table in
`config/server.toml` and put its key in `secrets/storage/`. Any store with the
S3 API works, on site or in a cloud. The server keeps the parts people look at
on its own disk, so the second look does not leave the building. `CACHE_DIR`
and `PATINA_CACHE_GB` in `.env` say where and how much; the least used parts go
first.

**A worker for a server elsewhere.** On the computer beside the slides:

```sh
./setup.sh --worker-for https://patina.example.org --slides /mnt/slides
docker compose up -d
```

It asks for a token, which an administrator of that server makes with
`patina-server user token LOGIN --days N` for an account in `[jobs] workers`.
The names in `config/storage.toml` must be that server's names for the same
storage. The worker only calls out, so it needs no open port. The server itself
must be able to read the slides too, to show them.

What comes next is in the [plan](https://github.com/jim-bo/patina/blob/main/planning/on-premise.md).

## Not yet

- A GPU build of the image. Workers use the processor.
- More than one server at a time. The databases are files on one computer.
- Combining a site with a Patina server in a cloud, beyond the above.
