# On premise

**Goal:** a version of Patina that is complete inside an institution's network,
built for what a data centre has: servers, shared storage, GPUs and a batch
system. It needs no cloud.

**Status, 2026-12-24:** one site runs with Docker Compose
([guide](../docs/on-premise.md)). Agreed: build this version and the
[Google Cloud](google-cloud.md) version each natively, and talk about combining
them once both stand on their own.

## Steps

The first two steps are done. The rest is a proposed order.

| Step | Why | Status |
| --- | --- | --- |
| 1. One site with Docker Compose, tested from set-up to restore | The base for the rest | Done |
| 2. Sign-in with Keycloak over OIDC, and PHI mode | Agreed 2026-12-23: Keycloak is something the site already runs, and bundling one is optional | Done: `--sign-in` connects an existing Keycloak, `--with-keycloak` adds one. Tested against Keycloak in containers, not yet against a site's own |
| 3. A GPU image | Cell detection on the site's own GPUs; workers use only the processor now. Needs a computer with an NVIDIA GPU to test | Not started |
| 4. Postgres behind the storage interface | More than one server, and the backups and failover an IT department already runs | Not started; the [interface](google-cloud.md#the-database) is built |
| 5. Tiles kept on disk | A slide's second viewing is quick after a restart, and several servers can share the tiles | Not started; parts of slides read from a bucket are already kept |

## Two native versions

Both use the same server code and image, and the same tests for the storage
interface. What differs is what they are built on.

| Part | On site | On Google Cloud |
| --- | --- | --- |
| Accounts, projects, annotations | SQLite on a local disk, then Postgres | Firestore |
| Slides | Folders, or a bucket on site | A bucket |
| Tiles people have looked at | The server's memory, then its disk | A bucket |
| Signing in | The site's Keycloak, over OIDC | Not chosen here; any OIDC provider works |
| Jobs | Workers, Slurm | Cloud Run ([#282](https://github.com/jim-bo/patina/issues/282)) |

## Later: combining them

Put off until both versions work. The first question then is where the accounts,
projects and annotations live: on site with the cloud helping, in the cloud with
the site helping, or on two servers with de-identified copies sent across.
