# Google Cloud

**Goal:** Patina runs on Google Cloud, grows quickly when busy and costs little
when idle.

**Status, 2026-12-23:** the design is written and its overall architecture is
agreed. The first test on Cloud Run passed, and all the server's records go
through the storage interface. Firestore is next. The decisions are in
[#298](https://github.com/jim-bo/patina/issues/298).
Tasks: [milestone](https://github.com/jim-bo/patina/milestone/7).

## The design

One container image, run on Cloud Run as three parts:

| Part | What it does | State |
| --- | --- | --- |
| Tiles | Serves slide images | A tiles-only server exists, not yet tried on Cloud Run |
| API | Accounts, projects and annotations | Needs a database other than SQLite |
| Jobs | Detection and other analysis | The [launcher interface](../docs/compute.md) exists; the Google launcher does not |

- **The desktop app and a single server keep SQLite.** Cloud Run does not keep
  local files, so only this setup needs another database.
- **patina.bio keeps Cloudflare in front**, because Google charges for traffic
  to the internet.
- **A public site and one with patient data are separate Google projects**, made
  from the same recipe.

## The database

**Agreed:** one storage interface in the server, so each server picks its
database when it is set up. The SQLite code stays. One new version that stores
documents would serve both Firestore and Postgres through small drivers. All
of them pass the same tests. Build order: the interface with SQLite only, then
Firestore, then Postgres.

The interface is `crates/patina-server/src/records.rs`, and the tests are
`crates/patina-server/tests/records.rs`. A new database has to supply four
parts:

| Part | What it holds | SQLite file |
| --- | --- | --- |
| Accounts and records | Sign-ins, groups, the list of projects, annotation history, reviews, the log of changes | `server.db` |
| Project contents | Slides, datasets, tags, annotations and detections; who made a change goes with each change | One file a project |
| Job list | Jobs, how far they got and how they ended | `jobs.db` |
| Access log | Who looked at what | `access.db` |

To settle before Firestore, and before more than one copy of the API runs:

- **Dropped requests.** A request whose browser goes away is dropped at its
  next wait. SQLite answers without waiting, so nothing is dropped today. With
  a database across the network, a change and its line in the log must still
  both happen.
- **What one copy keeps in memory.** The queue of jobs and which worker has
  which job, the lock that keeps two changes to one project apart, and one-time
  sign-in codes are in the server's memory. Several copies have to share them.

| | Firestore (first after SQLite) | Postgres on Cloud SQL (fallback) |
| --- | --- | --- |
| When idle | Sleeps, about $2 a month | Always on, from about $27 a month |
| Harder | Clean-up, moving projects between servers, SQL reports | Paying while nobody uses it |
| To confirm before patient data | That Google's HIPAA agreement covers its MongoDB-compatible form | |

Prices are estimates from 2026-12-23. There is no patient data at the start.

## The first test

`scripts/gcp-tile-test.mjs` runs the tiles-only server on Cloud Run, sends it
400 visitors looking at public slides, watches it grow and go back to nothing,
and removes everything. It costs at most about $2 at list prices. It passes if:

- the first tile, with nothing running, comes in under 6 seconds;
- later tiles come in under 1 second;
- no copy is left once the visitors are gone.

**Result, 2026-12-23: passed.** One run in `us-east4`, at most 100 copies of
2 CPUs and 4 GB, four requests at a time each.

| Measured | Result |
| --- | --- |
| First tile, with nothing running | 4.6 s (3.9 s to start and open the slide, 0.6 s for the tile) |
| Tiles sent in two minutes | 182,693, none failed; 1,522 a second, 7.1 GB |
| Time per tile | Half under 0.23 s, 95% under 0.39 s |
| Most copies at once | 93 |
| Back to no copies | About 16 minutes after the last visitor; idle copies are not billed |
| Cost | About $1.50, worked out from list prices, not read from a bill; more than half is traffic |

All visitors ran on one machine, and the first tile was timed once, so
neither says what a visitor far away or on a bad day would see.

## Steps

| Step | Status | Work |
| --- | --- | --- |
| 1. Common interface for places that run jobs | Done | [#222](https://github.com/jim-bo/patina/pull/222) |
| 2. Choose the design and agree the first small test | Done | [#298](https://github.com/jim-bo/patina/issues/298) |
| 3. Small tests on public slides, estimated at under $25 | First test passed; the others not started | |
| 3a. The storage interface, with SQLite only | Done | [#319](https://github.com/jim-bo/patina/pull/319), PR_LINK |
| 3b. Firestore behind the interface | Not started | |
| 4. Run jobs on Cloud Run, then Cloud Batch | Paused | [#282](https://github.com/jim-bo/patina/issues/282) |

## Rules

- Nothing that costs money runs without the owner's approval.
- Only public slides go to the cloud during tests.
- The Google key stays in the cloud environment's settings. A check refuses
  any push that holds a private key.
- No patient data in Google services that are still previews.

The [compute handover note](../docs/reference/compute-status.md) has the
details of step 4.
