# Google Cloud

**Goal:** Patina runs on Google Cloud, grows quickly when busy and costs little
when idle.

**Status, 2026-12-23:** the design is written and its overall architecture is
agreed. The database is not decided, and nothing is being built. The open
decisions are listed in [#298](https://github.com/jim-bo/patina/issues/298).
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

## Undecided: the database

| | Firestore (suggested first) | Postgres on Cloud SQL (fallback) |
| --- | --- | --- |
| When idle | Sleeps, about $2 a month | Always on, from about $27 a month |
| Harder | Clean-up, moving projects between servers, SQL reports | Paying while nobody uses it |
| To confirm | That Google's HIPAA agreement covers its MongoDB-compatible form | |

Prices are estimates from 2026-12-23.

**Proposed, not agreed:** one storage interface in the server, so each server
picks SQLite, Firestore or Postgres when it is set up. The SQLite code stays.
One new version that stores documents would serve both Firestore and Postgres
through small drivers. Build order: the interface with SQLite only, then
Firestore, then Postgres, all passing the same tests.

## Steps

| Step | Status | Work |
| --- | --- | --- |
| 1. Common interface for places that run jobs | Done | [#222](https://github.com/jim-bo/patina/pull/222) |
| 2. Choose the design and agree the first small test | Waiting for decisions | [#298](https://github.com/jim-bo/patina/issues/298) |
| 3. Small tests on public slides, estimated at under $25 | Not agreed | |
| 4. Run jobs on Cloud Run, then Cloud Batch | Paused | [#282](https://github.com/jim-bo/patina/issues/282) |

## Rules

- Nothing that costs money runs without the owner's approval.
- Only public slides go to the cloud during tests.
- No patient data in Google services that are still previews.

The [compute handover note](../docs/reference/compute-status.md) has the
details of step 4.
