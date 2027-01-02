# Google Cloud

**Goal:** Patina runs on Google Cloud, grows quickly when busy and costs little
when idle.

**Status, 2027-01-02:** the design is written and its overall architecture is
agreed. A whole server passed its trials on Cloud Run, as one copy and as
three, with its records in Firestore and large files in Cloud Storage. A
script sets up a server for anyone to try, and ran once. A server can start one
Cloud Run job for each cell detection; a launcher for queued jobs is paused. The decisions are in
[#298](https://github.com/jim-bo/patina/issues/298).
Tasks: [milestone](https://github.com/jim-bo/patina/milestone/7).

## The design

One container image, run on Cloud Run as three parts:

| Part | What it does | State |
| --- | --- | --- |
| Tiles | Serves slide images | A tiles-only server exists, not yet tried on Cloud Run |
| API | Accounts, projects and annotations | Needs a database other than SQLite |
| Jobs | Detection and other analysis | A server can start [one Cloud Run job for each cell detection](../docs/compute.md). A launcher for queued jobs of every kind is paused ([#282](https://github.com/jim-bo/patina/issues/282)) |

- **The desktop app and a single server keep SQLite.** Cloud Run does not keep
  local files, so only this setup needs another database.
- **patina.bio keeps Cloudflare in front**, because Google charges for traffic
  to the internet.
- **A public site and one with patient data are separate Google projects**, made
  from the same recipe.

- **Two versions, each made for its place.** This page is the one made for
  Google Cloud. The on-premise one is planned apart. Combining the two comes
  later and is not a next step. (Owner, 2026-12-23.)
- **People sign in with their Google accounts**, through Patina's own
  [single sign-on](../docs/sign-in.md), which the on-premise version uses with
  Keycloak. Google sends no groups, so Patina keeps them; sign-in can be limited
  to one Workspace domain. `scripts/gcp-server.mjs` can set it up; nobody has
  signed in with a real Google client yet. (Owner, 2026-12-23.)
- **The server that anyone can set up is an example to try**, not one the project
  runs. So it starts with one login that the script makes, and the Google sign-in
  is a choice. (Owner, 2026-12-24.)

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

### The document version

`crates/patina-server/src/docs/` writes each record as one document, for any
database that can do four things: read by id, find by a field, count, and
change several documents together or not at all.

- **Two changes at once.** Each document has a revision. A change goes through
  only if what it read is still so, and otherwise starts again.
- **Large pieces** (over 256 KB) are files, because Firestore limits a document
  to 16 MB and a set of changes to 10 MB. They go to a Cloud Storage bucket, or
  a folder.
- **Fewer writes.** When a sign-in or a project was last used is noted at most
  once a minute.
- **The access log is one chain**, so its entries are written one after
  another. Firestore managed 18 a second, for all people together, which a busy
  site may pass.
- **A project's slides, datasets and tags are documents of their own**, so two
  people changing different slides don't get in each other's way.
- **`[database]` in the settings file picks it**
  ([how](../docs/server.md#in-a-database-instead-of-files)).
- **All 51 storage tests pass on Firestore itself**, with files in Cloud Storage
  and no key (third run of `scripts/gcp-firestore-test.mjs`, 2026-12-24). The
  runs before it found what MongoDB does not show: outside a transaction,
  Firestore let two changes of the same revision both through
  ([#379](https://github.com/jim-bo/patina/issues/379)).
- **The driver is a build option** (`--features firestore`). The desktop app is
  built without it.

To settle before a server runs on Firestore, and before more than one copy of
the API runs:

- **Dropped requests.** A request whose browser goes away is dropped at its
  next wait. A change that has begun to be saved is finished anyway, but its
  line in the log is a second change, and that one can still be missed.
- **What one copy keeps in memory.** Sign-ins under way, the count of failed
  ones, the lock that keeps two changes to one project apart, and the queue of
  jobs are in the database, tested with two and three servers on one. So are
  the messages that copies send each other, for live updates to open windows and
  for agents that drive a window on another copy.
  [Three copies passed the same trial](#three-copies).
- **The data folder.** Nothing in it is missed when Cloud Run throws it away. The
  DICOM archive is in the database and the bucket. Models and de-identified copies
  are in a folder that `[database] shared` names, for which Cloud Run mounts a
  bucket. [Both passed on Google](#the-files). Cloud Run takes and gives at most
  [32 MB at once over HTTP/1](https://docs.cloud.google.com/run/quotas), so larger
  scans have to go in parts, or over HTTP/2, which is not tried.
- **A server for others to try.** `scripts/gcp-server.mjs` sets one up in one line,
  with a login and three public slides, and deletes it in another
  ([guide](../docs/google-cloud.md)). It ran on Google once (2026-12-25): 6 min 46 s,
  five and a half of them for the indexes; signing in, the slides and the browser
  worked, and `--remove` left nothing, in 26 s. That run used a service account made
  beforehand (`--account`) in a project with the services on, so switching them on
  and making the account are not tried yet, nor is Cloud Shell.

Measured on Firestore in `us-east4`, from Cloud Run in the same region, once:

| What | Time |
| --- | --- |
| A server's first start, which makes the indexes | 5 minutes |
| Later starts, for the database's part | 0.8 s |
| One access log entry | 56 ms |
| Adding a slide | 76 ms |
| Listing 20 slides | 47 ms |

**A whole server passed its trial on Cloud Run** (`scripts/gcp-server-trial.mjs`,
2026-12-24, one run, all removed). Two people shared a project of four public
slides. When both saved annotations at once, exactly one was told to look
again. An empty copy then took the server's place: the people were still signed
in, and the slides, annotations and access log were all there. One copy with 2
CPUs and 4 GB, used from another data centre by 40 viewers for a minute:

| What | Result |
| --- | --- |
| Requests that failed | None of 5,089 |
| Tiles | 77 a second; half within 0.48 s, 95% within 0.69 s |
| Opening a slide | Half within 0.35 s |
| Loading a slide's annotations | Half within 0.28 s |
| Adding a slide | 3.4 s, most of it not the database (76 ms above) |

One copy is slow at tiles for that many people. The tile service
[grows with them](#the-first-test) and is meant to do that part.

<a id="three-copies"></a>**Three copies on one database passed it too**
(`--copies 3`, 2026-12-24, one run, all removed), with the same 40 viewers for
a minute:

| What | One copy | Three copies |
| --- | --- | --- |
| Requests that failed | None of 5,089 | None of 10,431 |
| Tiles a second | 77 | 158 |
| A tile, half within | 0.48 s | 0.23 s |
| Opening a slide, half within | 0.35 s | 0.13 s |
| Loading a slide's annotations, half within | 0.28 s | 0.11 s |
| Adding a slide | 3.4 s | 3.2 s |

Six open windows, each at whichever copy answered, all heard of five changes:
half within 0.13 s, 95% within 0.9 s. An agent's request to a window took 0.4 s
for half of them, 0.6 s for 95%. Not measured: how the copies divided the work,
and starting more of them under load, as all three ran from the start.

<a id="the-files"></a>**The files outlive the copies too** (three copies,
2026-12-24, one run, all removed). A scan sent over DICOMweb, a downloaded model
and a de-identified copy of a slide, the scan and the slide made of noise, were
there on every copy, and on the empty ones that replaced them. None of 9,644
requests by 40 viewers failed.

| What | Time |
| --- | --- |
| Storing a scan of 40 slices, 21 MB | 7.2 s, as slices are stored one by one |
| Finding the scan; getting a slice | Half within 0.17 s; 0.30 s |
| Making a de-identified copy of a 48 MB slide | 4.7 s |
| Opening that copy from the mounted bucket | 0.43 s |
| A tile of it, read for the first time | Half within 0.37 s, 95% within 0.71 s |

| | Firestore (first after SQLite) | Postgres on Cloud SQL (fallback) |
| --- | --- | --- |
| When idle | Sleeps, about $2 a month | Always on, from about $27 a month |
| Harder | Clean-up, moving projects between servers, SQL reports | Paying while nobody uses it |
| To confirm before patient data | That Google's HIPAA agreement covers its MongoDB-compatible form | |

Prices are estimates from 2026-12-23. There is no patient data at the start.

## Caching

Designed, not built, except where the table says so. For a server on Google
Cloud whose viewers may be in a data centre of their own:

| Job | On patina.bio (Cloudflare) | On Google Cloud | When |
| --- | --- | --- | --- |
| Keep every drawn tile | R2 | A private Cloud Storage bucket all copies share | From the start |
| Repeat requests | Edge cache | A small cache in each copy's memory (built) | From the start |
| Tiles near the viewer | Edge cache | An on-premise server, or Cloud CDN for viewers on the internet | When distance slows viewing |
| Faster slide reads for jobs | Not used | Rapid Cache, fast disks in front of a bucket | When many jobs read the same slides |
| Small data shared by copies | Not used | Memorystore, Google's Redis | Optional, later |

- **Tiles can always be drawn again**, so old ones may expire. Deleting a slide
  deletes its tiles too.
- **Jobs read the original slides, not the tiles**, which are compressed for
  viewing. Slides stay in the same region as the jobs. Results that take long
  to make, such as cell outlines, are kept.
- **Cloud CDN does not fit a closed network**: it needs a load balancer that
  faces the internet. With patient data, images would also sit in Google's edge
  caches, so the hospital has to agree first.
- **Rapid Cache is untested with Cloud Run.** Google describes it for virtual
  machines in the same zone.
- **Redis is not where tiles go.** Memory for 213 GB of tiles, the estimate for
  the public catalog zoomed out, lists at about $2,400 a month, against about $4
  in a bucket.

### An on-premise server

A small Patina server inside the site's network, with a tile cache on its disk:

1. A viewer asks it for a tile. If it has the tile, nothing crosses to Google.
2. If not, it fetches the tile once and keeps it. For a slide stored on site it
   draws the tile itself, and nothing leaves the building.
3. When the disk is full, the least used tiles go first.

Cached tiles are still patient images: the disk is encrypted, access checks and
the access log are the same as on the main server, and a deleted slide's tiles
are cleared. Several such servers could share a Redis cache, as an option. Jobs
on slides that may not leave the site run next to them.

Prices are list prices for Iowa from 2026-12-23
([storage](https://cloud.google.com/storage/pricing),
[Memorystore](https://cloud.google.com/memorystore/valkey/pricing)).

The version that needs no cloud is planned in [On premise](on-premise.md).
Combining the two waits until both work.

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

## Preparing the catalog

The zoomed-out views of the 78,976 catalog slides on patina.bio could be made
on Cloud Run instead of on one computer.

**Trial, 2026-12-23: passed.** `scripts/gcp-warm-catalog.mjs` prepared 100
slides on 4 machines of 4 CPUs and 8 GB in `us-east4`, then removed everything.

| Measured | Result |
| --- | --- |
| Slides | 100 of 100 whole, no blank tiles, every tile the same as when made elsewhere |
| Time | 34 s from start to end; 0.6 machine seconds a slide |
| Most memory in use | 1.7 GB |
| Cost | About $0.05, worked out from list prices, not read from a bill |

For all slides that comes to 13.5 machine hours: about $4 of computing and $25
to send 209 GB to Cloudflare. **Decided the same day:** the full run is built on
Cloudflare Containers instead, where that traffic is within the plan's monthly
allowance and the storage needs no key. It ran the same evening: 78,869 slides
in 9 minutes on 40 machines, about $2
([docs](../docs/view-only.md#on-cloudflare)).

## Steps

| Step | Status | Work |
| --- | --- | --- |
| 1. Common interface for places that run jobs | Done | [#222](https://github.com/jim-bo/patina/pull/222) |
| 2. Choose the design and agree the first small test | Done | [#298](https://github.com/jim-bo/patina/issues/298) |
| 3. Small tests on public slides, estimated at under $25 | Tile, storage and whole-server tests passed; running jobs not tested | |
| 3a. The storage interface, with SQLite only | Done | [#319](https://github.com/jim-bo/patina/pull/319), [#337](https://github.com/jim-bo/patina/pull/337) |
| 3b. Firestore: accounts, logs, jobs and reviews | Built, tested on MongoDB | [#347](https://github.com/jim-bo/patina/pull/347) |
| 3c. Firestore: the projects' contents, files in Cloud Storage, and the setting | Built, tested on MongoDB and a stand-in for Cloud Storage | [#360](https://github.com/jim-bo/patina/pull/360) |
| 3d. The same tests on Firestore itself | Done: all 51 passed in the third run | [#375](https://github.com/jim-bo/patina/issues/375), [#379](https://github.com/jim-bo/patina/issues/379) |
| 3e. A whole server on Cloud Run | Done: passed on its first run, and a new, empty copy found everything again | [#402](https://github.com/jim-bo/patina/pull/402) |
| 3f. Tile bucket, then the on-premise server | Designed, not started | [Caching](#caching) |
| 3g. Prepare 100 catalog slides for patina.bio on Cloud Run (`scripts/gcp-warm-catalog.mjs`) | Done; the full run moves to Cloudflare | [#286](https://github.com/jim-bo/patina/issues/286) |
| 4. Run jobs on Cloud Run, then Cloud Batch | One Cloud Run job for each cell detection is built; launchers for queued jobs are paused | [#282](https://github.com/jim-bo/patina/issues/282) |

## Rules

- Nothing that costs money runs without the owner's approval.
- Only public slides go to the cloud during tests.
- The Google key stays in the cloud environment's settings. A check refuses
  any push that holds a private key.
- No patient data in Google services that are still previews.

The [compute handover note](../docs/reference/compute-status.md) has the
details of step 4.
