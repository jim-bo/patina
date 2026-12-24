# Patina on your own hardware

This page sets up Patina inside an institution's own network with Docker
Compose: a server, a worker that runs jobs next to the slides, and nothing
that depends on a cloud. For a public server behind Cloudflare, see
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
- For patient data: encrypted disks, a certificate, and single sign-on.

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
| `secrets/` | The worker's token, and the keys of buckets |
| `data/` | Accounts, projects and annotations. **This is what to back up** |

Run it again whenever you like: it keeps what is there.

**Your own certificate.** Put the chain in `certs/server.crt` and the key in
`certs/server.key`. If your institution signs its own certificates, put its CA
certificate in `trust/ca.crt`, or delete that file if a public authority signed
yours. Then run `./setup.sh` and `docker compose restart`. The certificate must
name the address given with `--host`.

Open the address, sign in, make a group and a project, and add slides from
**Slides**.

## Day to day

| To | Run |
| --- | --- |
| See what is running, and whether it is healthy | `docker compose ps` |
| Read the log | `docker compose logs -f patina worker` |
| Apply a change to `.env` | `docker compose up -d` |
| Apply a change to `config/server.toml` | `docker compose restart` |
| Run more jobs at once | `docker compose up -d --scale worker=3` |
| Add an account | `docker compose run --rm patina user add alice` |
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

1. Set up [single sign-on](sign-in.md) in `config/server.toml`. The client
   secret goes in `secrets/server/oidc.secret`. If the provider's certificate
   comes from an in-house authority, put that authority's certificate in
   `trust/` and name it in `ca_file`. Then run `./setup.sh`, so that the server
   can read the secret.
2. Ask what is missing: `docker compose run --rm patina phi-mode`.
3. Turn on `phi_mode` and read [what is left to you](phi-mode.md#what-is-left-to-you).

The slide cache and the backup hold patient images too. Put them on encrypted
disks.

## With no way out to the internet

Nothing in the setup needs the internet once the image is there. Fetch it on a
computer that has a connection and carry it over:

```sh
docker pull ghcr.io/jim-bo/patina-server:latest
docker save ghcr.io/jim-bo/patina-server:latest | gzip > patina-image.tar.gz
# on the server
docker load < patina-image.tar.gz
```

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
