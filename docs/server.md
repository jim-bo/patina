# The Patina server (optional)

Patina never needs a server: the desktop app works fully on its own. The
server adds what one computer cannot: accounts, groups with permission levels
borrowed from OMERO, shared projects, annotations checked per owner with
every revision kept, and an append-only audit log. A hospital or lab runs it
centrally, or you run it on your own computer with `patina serve`.

This page explains how the server works and every setting. To set one up, start
at [Ways to run Patina](ways-to-run.md).

The desktop app reaches it through `ServerStore` (crate `patina-remote`),
which implements the same `ProjectStore` trait as a local project file, so a
server project opens and behaves like a local one. In the
app, **Sign in to a server…** on Home adds one.

## Run it

```sh
# A server for a lab: data in /srv/patina, slides from /data/slides.
patina-server --data /srv/patina user add alice --admin      # asks for a password
patina-server --data /srv/patina group add pathology --level read-annotate
patina-server --data /srv/patina group member pathology alice --owner
patina-server --data /srv/patina --addr 0.0.0.0:7171 --slides /data/slides \
    --tls-cert cert.pem --tls-key key.pem

# Just me, on this computer: one account that owns everything.
patina serve                      # http://127.0.0.1:7272
```

Passwords come from `PATINA_PASSWORD` or the first line of standard input.
Without `--tls-cert` and `--tls-key` the server speaks plain HTTP and warns
if it listens beyond this computer; put it behind an HTTPS proxy or give it
a certificate. The client checks certificates against the operating system's
trust store, so a hospital's own certificate authority works once IT has
installed it.

`patina serve` keeps its data in Patina's settings folder (`server/`) and
writes a sign-in token to `server/local-token`, readable only by you, which
the desktop app on the same computer uses instead of a password. Agents get
a token of their own in `server/mcp-token`. Both stay the same across
restarts, so `claude mcp add` is needed once; delete a file for a new token.

### Started by the desktop app

When the desktop app opens and no server answers on 127.0.0.1:7272 (or its
profile's port, below), it
starts `patina serve` as its own process, with no terminal (output in
`server/serve.log`). The server keeps running after you quit Patina, so
agents can reach your projects with no window open. Settings has two
switches: **Start it with Patina when it is not running** (on) and **Stop it
when I quit Patina** (off), and the `claude mcp add` line with a Copy button.
If something else holds the port, a warning beside Home's title says so and
the app carries on without it.

The app leaves the server alone when it runs `--headless`, with another
settings folder (tests), or with `PATINA_NO_LOCAL_SERVER=1` set. From a
terminal:

```sh
patina serve --background         # start it as its own process, and return
patina serve --stop               # stop it
```

### Two profiles side by side

`PATINA_CONFIG_DIR` gives Patina another settings folder, like Claude Code's
`CLAUDE_CONFIG_DIR`: its own projects, preferences, server folder, token and
agents. Use one for PHI work and one for open data, each registered with its
own Claude Code configuration. The usual folder's server keeps
127.0.0.1:7272; another folder's server takes a port of its own from
7274-7299 the first time, and keeps it in `server/port` (edit it to choose).
Its windows say "Profile: NAME" in the bar and only join that profile's
server, and `start_viewer` opens Patina with that profile.

```sh
# Start Patina with the open-data profile (on a Mac, the program inside
# Patina.app/Contents/MacOS/)
PATINA_CONFIG_DIR="$HOME/Patina-open" patina
# Its server's line for Claude Code (it prints the port and token file)
PATINA_CONFIG_DIR="$HOME/Patina-open" patina serve --background
CLAUDE_CONFIG_DIR=~/.claude claude mcp add --transport http patina-server \
  http://127.0.0.1:PORT/mcp --header "Authorization: Bearer $(cat "$HOME/Patina-open/server/mcp-token")"
PATINA_CONFIG_DIR="$HOME/Patina-open" patina serve --stop
```

`patina serve --data DIR` with no `--addr` still listens on 7272.

`patina-server --demo SLIDE...` with no `--data` still runs the Phase 1
prototype: the named files, open to anyone at `/slides/<id>`.

## Groups and permission levels

Every project belongs to one group and one owner. Users belong to groups as
members or owners. The group's level decides what members may do with other
members' projects, as in [OMERO](reference/omero/):

| Level | See others' projects | Add annotations, tags, key-values | Edit others' annotations | Change the project (datasets, slides, display) |
| --- | --- | --- | --- | --- |
| Private | no | no | no | no |
| Read-only | yes | no | no | no |
| Read-annotate | yes | yes | no | no |
| Read-write | yes | yes | yes | yes |

- A project's owner may do everything in it except edit other people's
  annotations, which follows the level like everyone else's.
- Group owners and server administrators may do everything in the group.
- Deleting a project, moving it to another group and reading its audit log
  need the project's owner, a group owner or an administrator.
- A project you may not see answers "not found", as if it did not exist.

### Sharing one project

A project can also be shared, with one person or with a whole group, to
**view**, to **annotate** or to **edit** (the read-only, read-annotate and
read-write columns above). Someone it is shared with sees that project and
nothing else of its group's. A member of the group gets whichever allows more,
the group's level or the share.

- The project's owner, a group owner or an administrator shares it, in the
  browser with **Share** on the project's page, and in the Mac app with
  **Share…** in the project's details. An agent can't.
- People find each other by name or login. You can share with a group you are
  in, the project's own group among them: in a private group that opens one
  project to everyone.
- Someone with a link to a project they can't open can **ask for access**. The
  answer is the same whether or not there is such a project. Who may share it
  sees the request on its card and in the Share box.
- Someone it is shared with may leave it. Sharing goes with the project when it
  moves to another group, and is deleted with it.
- Every share, end of one, request and refusal is in the audit log
  (`project_share`, `project_unshare`, `access_asked`, `access_declined`).

An administrator can keep projects inside their groups:

```toml
[sharing]
outside_group = false             # share only with members of the project's group
```

What was shared outside the group before then stops working, and works again
when it is turned back on. Not set, it is on, except in
[PHI mode](phi-mode.md), on a server with guests and on one for public datasets
only.

A group's owners add and remove its members in the browser too, under **People
and groups** in the account menu.

The rules live in one place, `patina_core::access`. The server checks every
request with it, and the desktop app will call the same function to grey out
what is forbidden and show why, such as "You cannot annotate alice's project:
the group lab is read-only."

## Annotations

Clients save a slide's whole GeoJSON collection with the revision they
started from, as with a local project. The server compares it with the
stored one by feature `id`:

- a new feature needs the right to annotate, and the server stamps the user
  as its author and owner;
- a changed or deleted feature needs the right to edit its owner's
  annotations;
- author, owner and creation time are kept from the stored copy, so a client
  cannot take over someone else's annotation by rewriting its fields;
- a save based on an older revision is a conflict, never a silent overwrite.

Every saved revision is kept (`GET .../annotations/revisions` and
`.../revisions/{n}`), so any earlier state can be read back. Each lists
who saved it and, when automation made the changes on their behalf (an
agent driving their window over the viewer relay, or the server's own
MCP tools), `via: "agent"` (or `"script"`).

### Whose shapes are whose

When more than one person has drawn on a slide, the list of annotations also
lists the people, in the browser and in the Mac app:

- **By person** gives each one's shapes a colour of their own; **By class**
  goes back. What a dataset, slide QC or Trident outlined keeps its colours.
- The eye beside a name hides or shows that person's shapes.
- **Show where they differ** compares two people, once only two are shown. What
  only one of them outlined is filled in, in their colour. The overlap is the
  Dice coefficient: twice the area both outlined, over the sum of what each
  did. It says how far they agree, not who is right. Shapes of one person that
  overlap count once, and lines and points are not compared.

The browser also lists the areas only one of them outlined, the largest first:
click one to go there, or **Discuss** it in a note. Thin strips along an edge
that both drew count in the numbers but are not listed. **Compare** limits it
to one class.

Agents have `objects.people` and `objects.differences` for the same, and
`view.color-by`, `view.person` and `view.differences` for the screen.

### Reading independently

To compare what two people outline, each should first read the slide without
seeing the other's work. Whoever owns a project, and the owners of its group,
turn this on under **Share**, in the browser or the Mac app. From then on:

- Someone who may annotate sees only their own new outlines and notes, and
  what was there before. The owner is no exception.
- Once they are done with a slide they press **I've finished this slide**, in
  **Annotate** or beside the notes. They then see the work of everyone else who has
  finished it, and those people see theirs. This can't be taken back.
- The project's page shows who has finished which slide.
- People who can only view see everything, so give someone who will annotate
  that access from the start.
- What a dataset, slide QC or Trident outlined is always shown.

The server does the hiding, so no app, script or agent is sent the hidden
outlines or notes. It leaves them out of counts, history, mentions, exports
of findings and what is new, too. An agent sees what the person it works for
sees, and can neither turn this on nor finish a slide. The Mac app follows the
same rules.

This is a light form of blinding. Tags, workflow answers and detected cells
are not hidden, and people can still change their outlines after they have
seen the others'. For a study that needs strict blinding, use a
[reader study](studies.md).

Turning it off shows everyone everything and forgets who had finished.

### On a slide together

In the browser and in the Mac app, the faces of everyone else who has the slide
on screen show at the top right. You also see where they point, each in the colour of their face.

- Press the faces and then **Follow** to see what someone sees: your view
  follows theirs until you press **Stop** or move the view yourself. It fits
  what they see into your window, whatever its size. If they open another
  slide, you stay on this one and following ends.
- Turn off **Let them see where I look and point** to keep your view and
  pointer to yourself, in this browser or in the app on this computer. Your
  face still shows.
- An agent that has notes open on the slide stands in the same row, marked AI.

A pointer that rests for ten seconds goes, and a phone shows none. In a project
that is read [independently](#reading-independently), you see where someone
looks and points only once you have both finished the slide, because it says
what they are outlining.

None of this is stored or written to the access log. It needs a WebSocket
(`/api/v1/projects/{p}/slides/{s}/here`), so a proxy in front of the server has to pass
those on. Without one no faces show, and everything else works. Guests are not
part of it. With slides side by side in the Mac app, your face shows but not
where you look or point.

### Working on the same slide at once (live sync)

When several people (or agents) have the same slide open, each window
keeps up with the others:

- After every save of a slide's annotations or detections, the server
  tells the open desktop windows of everyone who can see the project, over
  the viewer relay, and they fetch the new version straight away. Windows
  not in a relay, and the browser build, check every 10 seconds.
- Saved cells and measurements show within seconds in every window that has the
  slide open, also in the browser and outside a relay, over the connection that
  shows who is here. A word on screen says that they changed. The classic
  viewer (`/app/classic.html`) shows them when the slide is opened again.
- A window with no unsaved changes simply takes the new version in. One
  with changes of its own merges by shape: changes on either side are kept.
- A shape changed in two places at once keeps both versions. Yours keeps
  its id; the other comes in beside it with "(other version)" added to its
  name, and both are marked as a conflict. Delete the one you don't want
  (or use Annotate > Mark conflicts settled to keep both) and the mark goes.
- Undo takes back only your own changes; shapes that came in from
  elsewhere stay. If someone else has changed the slide's gates or
  populations since, Patina says so and leaves them as they are.
- A note at the bottom left shows where the slide stands: Saving…, Saved, Offline
  with how many changes wait (they stay in the window and are saved when
  the server answers again), or how many shapes are in conflict (click to
  select them). `state_json` has the same under `sync`.
- Agent notes are changed one at a time on the server, so they never
  conflict; windows take in the newest notes ([notes.md](notes.md)).
- A detection run, on the server or on this computer, replaces the cells in its
  own area and keeps the others, also those someone else found since the window
  opened. Other changes to the cells (importing, classifying, measuring) save
  the whole set, and the newest wins. A window showing an older set takes the
  newer one in and says so; a window with a change not saved yet replaces the
  other set when it saves, and says that.

## What is stored where

The data folder holds `server.db` (users, hashed passwords, sign-in tokens,
groups, the project index, images and their links to project slides, annotation
history, slide flags and the audit log)
and `projects/`, one Patina project file per project, the same SQLite format
the desktop app writes. Slide files stay where they are; members may add
slides only from the `--slides` folders and the storage locations set up in
`server.toml` ([storage.md](storage.md)) (administrators from anywhere the
server can read), and the server opens each one when it is added. Clients
see a slide's URL on the server, never its path. Deleted projects move to
`trash/`. Radiology studies sent over DICOMweb go to `dicom/`, the server's
DICOM archive ([dicom-server.md](dicom-server.md)).

### In a database instead of files

A server can keep all of its records in Firestore, MongoDB or PostgreSQL instead: the
people and projects, the projects' contents, the job list and the access log.
It is meant for places that keep no files, such as Google Cloud Run, and for
institutions that run their databases centrally
([on premise](on-premise.md#where-the-records-are-kept)). The desktop app and
most servers do not need it. It is new: the storage tests pass on all three, and
servers on Firestore passed short trials on Google Cloud, but **none has been in
use there yet**, so do not keep anything in it that you can't lose.
[A script](google-cloud.md) sets one up.

Build the server with it, and add the section to `server.toml`:

```sh
cargo build --release -p patina-server --features firestore    # or postgres
```

The published server image has both in it.

```toml
[database]
backend = "firestore"              # or "mongodb" or "postgres"; without the section: files
address_env = "PATINA_DATABASE"    # the environment variable with the address
name = "patina"                    # Firestore: the database's id
files = "gs://my-bucket/patina"    # where large pieces go, or a folder
shared = "/shared"                 # models and de-identified copies; without it: the data folder
```

- **Address.** Use `address` instead of `address_env` if it holds no password.
  For Firestore's MongoDB-compatible form, signing in as the service account
  the server runs as, it ends in `retryWrites=false&authMechanism=MONGODB-OIDC&authMechanismProperties=ENVIRONMENT:gcp,TOKEN_RESOURCE:FIRESTORE`.
  A MongoDB has to be a replica set.
- **PostgreSQL**, 13 or later: `postgres://USER:PASSWORD@HOST/DATABASE`.
  `address_file` names a file that holds it. The connection is encrypted and the
  certificate checked, against the authority in `ca_file` if there is one, unless
  the address ends in `?sslmode=disable`. `name` is the schema that the tables
  are in; Patina makes both. If the connection breaks at the moment a change is
  saved, the server reports an error although the change may have been made.
- **Large pieces**, over 256 KB, are files. In a bucket, the server signs in as
  its service account, which has to be allowed to read, write and delete there.
  Keep the bucket private.
- **`user`, `group`, `ai` and `access-log`** work on that database too, with the
  same `--data` or `--config`.
- **The first start on Firestore takes about five minutes**, while it makes the
  indexes.
- **A slow page.** With Firestore or MongoDB, the server's log names every
  database command and connection that took over two seconds or failed, never
  what it carried.
- **Several copies of the server** may use one database. They share sign-ins,
  the count of failed ones, the lock on a project being changed, and the list of
  jobs: a worker may ask any copy, and when a copy stops, another starts its
  jobs again within about a minute and a half. A change reaches open windows on
  any copy, and an agent can drive a window on another one, a second or two
  slower. What the window answers, pictures included, is in the database until
  it is read, for two minutes at most. Keep the copies' clocks right.
  `[limits.rate]` counts in each copy; `[limits.detection]` counts across them.
- **The DICOM archive** is there too: its files with the large pieces, and what
  searches need in the database. A server that already has an archive in its
  data folder goes on using that one.
- **Models and de-identified copies** are opened by their path, so they are in a
  folder: the data folder, or the one that `shared` names. Several copies of the
  server need it to be the same one, at the same path: a network share, or on
  Cloud Run [a bucket mounted as a folder](https://docs.cloud.google.com/run/docs/configuring/services/cloud-storage-volume-mounts).
  Mount a bucket, or a folder of one, that holds nothing else, and keep it
  private. `deploy/backup.sh` copies the data folder only,
  so back up a `shared` folder outside it as well.
- **Slides stay where they are.** One that is de-identified has to be a file that
  the server can open, such as in a mounted bucket.
- **Safe to lose** with the rest of the data folder: the search index of the
  Imaging Data Commons and local copies of public studies are fetched again.
- **Nothing is moved.** A server given a `[database]` starts empty.

### Images: one record per file, shared by projects

The server keeps one **image** per slide file or URL in `server.db`, as
OMERO keeps one Image however many datasets link to it. A project's slide
stays the project's own (its name in the project, case, key-values,
annotations, review decisions) and links to the image for everything about
the pixels:

- **One URL per file.** Clients get `/api/v1/images/{id}` as a linked
  slide's URL, the same in every project that holds the file, so tiles are
  fetched, cached and (on a public server) edge-cached once. The id is a hash
  of the file's path or URL. Anyone who can see a project linking the image
  may read it; to everyone else it does not exist. The older
  `/api/v1/projects/{p}/slides/{s}/...` pixel routes still work.
- **Opened once.** The image keeps the slide's info, so adding a file that
  another project already uses needs no open; adding a 110-slide study that
  is already on the server takes as long as writing its rows.
- **One PHI status.** A slide's PHI status is its image's, so one check
  serves every project. A file whose image was already checked is not checked
  again when another project adds it. Anyone who may tighten the status in
  one project tightens it for all; putting it back to `unknown`, or a
  `contains_phi` back to `flagged` (never by an agent), needs the
  right to organise every project that uses the file (or a server
  administrator).
- **Upgrading.** A server from before images links every project's slides
  on its first start, and a PHI status recorded for a project slide becomes
  its image's; where two projects disagree, the more careful one stays
  (`contains_phi`, then `flagged`, then `unknown`).

Passwords are hashed with Argon2id. Sign-in returns a random 256-bit token;
only its SHA-256 is stored. The audit log is append-only: the database
refuses updates and deletes of its rows. A second log records reads: who
opened, searched, downloaded or exported what ([access-log.md](access-log.md)).

## A server open to the public

A server anyone can sign in to (a demo, a teaching server) needs a few
switches that a lab server does not. [Running a public server](deploy.md) sets one up
on a small VM behind Cloudflare. All are off unless `server.toml` turns
them on; a zero means no limit.

```toml
[server]
# Behind Cloudflare Tunnel every request arrives from 127.0.0.1; take the
# caller's address from CF-Connecting-IP instead (only from loopback).
trusted_proxy = "cloudflare"
# Or "worker": the server sits behind another site, and answers only requests
# that carry the secret in this file (its first line, 32 characters or more).
# proxy_secret_file = "/etc/patina/proxy.secret"
# Refuse every change (503) while signing in still works: for upgrades,
# backups or an incident.
read_only = false

[slides]
# "catalog": slides come only from public datasets, never from server
# folders, and only from these URL prefixes. Applies to administrators too.
sources = "catalog"
allowed_prefixes = ["s3://camelyon-dataset/", "s3://tcga-2-open/", "s3://idc-open-data/"]
# Anyone may read the pixels of public-dataset images, without signing in,
# and shared caches (Cloudflare) may keep them.
public_tiles = true

[guests]
enabled = true                    # "Try it as a guest" on the sign-in page
per_hour = 100                    # new guests an hour, from everyone
per_address_per_day = 5           # new guests a day from one address

[limits]
max_request_mb = 8                # request bodies (default 256)
max_features_per_slide = 20000
max_vertices_per_feature = 5000
max_annotation_mb_per_user = 50   # across all of a person's projects
max_projects_per_user = 5         # administrators are exempt
max_revisions_per_slide = 50       # older saved versions are dropped
personal_groups = true            # each person gets a private group "personal-<login>"
idle_days = 14                    # personal projects unused this long are deleted
analysis_admins_only = true       # cell detection and other jobs

[limits.detection]                # cell detection for everyone, within bounds
max_area_mm2 = 2                  # the rectangle around the region of a run
runs_per_day = 10                 # by one person
runs_per_day_everyone = 50        # by all of them together

[limits.detection.whole_slide]    # whole slides too; needs [jobs.cloud_run]
max_tissue_mm2 = 100              # glass is not counted
runs_per_day = 2                  # counted apart from the others
runs_per_day_everyone = 3

[limits.rate]                     # per caller: token, session or address
api_per_sec = 20
api_burst = 60
tiles_per_sec = 200
tiles_burst = 400
mcp_per_minute = 60
```

- **Behind another site.** With `trusted_proxy = "worker"`, the site in
  front sends each request on with two headers of its own:
  `X-Patina-Proxy-Secret`, the secret, and `X-Patina-Visitor`, the visitor's
  address, which the limits count by. A request without the secret gets a 403
  whatever it asks for, so nobody can use the server's own address to go
  around the site. The site must drop both headers from what visitors send.
- **Cell detection.** With `[limits.detection]`, everybody who may annotate
  a project can find cells in it, whatever `analysis_admins_only` says;
  measuring stays with administrators. The limits hold for administrators too,
  0 leaves one off, and a day is a day in UTC. A run that is refused, or that no
  machine could be started for, doesn't count. With SQLite the counts are in
  memory, so a restart forgets them. Runs can have
  [a machine each on Cloud Run](compute.md#a-machine-for-each-run-on-cloud-run),
  and there [several can share a whole slide](compute.md#a-whole-slide-shared-by-several).
- **Personal projects.** With `personal_groups`, a project made without
  naming a group goes to the person's own group. Administrators have none:
  what they make is shared and kept. Opening, reading or changing a project
  counts as use; the project list shows `expires_at` for each personal
  project. Once an hour the server moves expired ones to the trash and
  writes `project_expired` to the audit log.
- **Guests.** "Try it as a guest" (or `POST /api/v1/auth/guest` for apps
  and agents, which returns a token) makes an account named `guest-…` with
  no password and signs it in. Guests are ordinary members: the limits
  apply, and with `personal_groups` their projects are their own and
  expire. Once a guest's sign-ins have all ended the hourly sweep closes the
  account, since nobody can sign in to it again. Terms of use, when the
  server has them, are asked of guests too.
- **Public tiles.** With `public_tiles`, an image whose PHI status is
  `public_source` and whose URL starts with an allowed prefix is served at
  `/api/v1/images/{id}/...` to anyone, with
  `Cache-Control: public, max-age=86400, immutable`. Every other image
  still needs a sign-in and gets `private`. Cloudflare caches only some file
  extensions by default, so add a Cache Rule that makes
  `/api/v1/images/*` eligible for cache.
- **The notice.** `[site] notice` puts a line on every page (for a demo:
  "Testing only. No patient data. Usage is logged."), and `[site.terms]` asks
  everyone, guests included, to accept the full text before going on.
- **Over a limit** a request gets 403 with the reason, or 429 with
  `Retry-After` when it comes too fast.
- `GET /api/v1/server` reports `slide_sources` (`files` or `catalog`) so
  clients can hide the server-folder browser, and `max_request_bytes`, so they
  can say that something is too big before it is downloaded or sent.

## Slides that need each person's own account

Some public datasets, such as HEST-1k, are given only to people who accept the
publisher's terms with their own Hugging Face account. A server refuses their
slides unless you turn this on. It covers Hugging Face; slides on Synapse are
refused either way for now.

```toml
[slides]
own_accounts = true
# The key that encrypts people's tokens. Left out, the server makes one in its
# data folder (account-tokens.key). Needed when [database] is shared by several
# copies of the server: the same file on each.
# account_key_file = "/etc/patina/account-tokens.key"
```

Each person then connects their own account on the server's web page: the menu
under their name, **Hugging Face account…**. They accept the terms on Hugging
Face and paste a token that can only read. In a project with such slides, those
who can't see them yet get a **Get access…** button. People who use the desktop
app with the server connect on the web page too: the account they connected in
the app is for slides on their own computer.

- **Who sees a slide**: a member of the project whose own account has access.
  The server asks Hugging Face with that person's token before it shows
  anything, and again every 5 minutes, so access that is taken away on Hugging
  Face ends here within 5 minutes. For anyone else the slide's name is listed
  and its picture is not.
- **What is kept**: nothing of the slide on disk. Parts of it stay in memory for
  a while, behind the same check.
- **What does not work on these slides**: cell detection, workflows, figures,
  the PHI check and copies on the server. Their results would be open to
  everyone in the project.
- **What the check does not cover**: outlines, cells and notes that people add
  are shared with the project, like those on any slide.
- **Tokens**: encrypted in the server's records, sent to Hugging Face only, and
  never shown again, to the person or to an administrator. Someone who can read
  both the records and the key file could decrypt them, so ask people for
  read-only tokens. Keep the key file out of the backups of the records. Without
  it, people connect again.
- **Agents** read these slides as the person they work for. They cannot connect
  or disconnect an account.
- It can't be combined with guests, `public_tiles` or `sources = "catalog"`,
  and the server does not start if it is.

## In the desktop app

Home's title says where the projects below it are, and clicking it lists the
places to choose from: *This computer* (the slide library and its projects) and
each server you have signed in to, with `patina serve`'s server added
automatically when it is running on this computer. **Sign in to a server…**, at
the end of that menu, asks for the address, then offers the server's single
sign-on providers and a login and password ([sign-in.md](sign-in.md)); the
server is remembered in `servers.json` in the settings folder and its
sign-in token in the system's credential store, the password is not. Choosing a server shows the projects you may see as
cards, with a picture, the number of slides and what you may do in each
(point at one for its group, level and owner), and lets you create one. A new project goes
in your group if you are in one. An administrator in no group gets the
server's only group, or on a fresh server with no groups, a private group
of their own (named after their login) that they own; with several groups
they are asked to name one. Anyone else in no group is told to ask an
administrator.

A server project opens in the same browser and viewer as a local one. What
your level does not allow is greyed out, and hovering shows why ("You cannot
organise alice's project: the group lab is read-annotate."); the same reason
comes back to agents that run the command over MCP (`project.access` lists
it all). In a read-annotate group you can draw and edit your own
annotations; a change to someone else's is put back at once with the reason
in a notice, and the server refuses it anyway. Add slides on a server
project picks files from the server's slide folders, not this computer.
Members who may not change the project still see thumbnails, made on their
computer and not stored.

Agent commands: `server.sign-in`, `server.sign-in-methods`,
`server.sign-in-sso`, `server.sign-in-device`, `server.sign-out`, `server.list`,
`server.projects`, `server.new-project`, `server.open-project`,
`project.access`.

## The HTTP API

The [API reference](api.md) describes the main endpoints in OpenAPI form;
each server also shows it at `/api/docs`.

Everything is JSON under `/api/v1`, with `Authorization: Bearer <token>`.
The browser version signs in with an HttpOnly session cookie instead, and
must send an `x-patina-csrf` header on anything that changes data (see
[web.md](web.md)). Errors are
`{"error": "<kind>", "message": "..."}` with status 400, 401, 403, 404, 409
(with `expected` and `actual` revisions) or 501.

| Route | What |
| --- | --- |
| `GET /server` | name, version, sign-in methods (no token needed) |
| `POST /auth/login`, `POST /auth/logout`, `GET /me` | sign in and out; the user and their groups |
| `POST, DELETE /auth/session` | browser sign-in (password or one-time code) and sign-out, with an HttpOnly cookie |
| `POST /auth/sign-in-link` | a new one-time sign-in code for the caller (`patina serve` run again uses it) |
| `POST /server/stop` | stop a `patina serve` server; only its own account, and only on `patina serve` (`--stop` and the app's "Stop it when I quit Patina" use it) |
| `GET /viewers/connect` | WebSocket: an open window joins the viewer relay ([mcp.md](mcp.md#driving-your-open-windows-through-patina-server)) |
| `GET /viewers`, `GET /viewers/{v}` | your connected viewers; one with its tools (`-` for your only one) |
| `POST /viewers/call` | run a tool in one of your viewers; the reply is its MCP result |
| `POST /viewers/open` | open one of this server's slides in your viewer, at a region |
| `POST /viewers/start` | open Patina on this computer if none of your windows is connected (the desktop app's own server only) |
| `GET /auth/oidc/{provider}/authorize`, `GET /auth/oidc/callback`, `POST /auth/token`, `POST /auth/device` | single sign-on and device codes ([sign-in.md](sign-in.md)) |
| `GET, POST /users`, `PATCH /users/{login}` | accounts (administrators; anyone may change their own password) |
| `GET, POST /groups`, `PATCH /groups/{id}`, `GET /groups/{id}/members`, `PUT, DELETE /groups/{id}/members/{login}` | groups and membership |
| `GET /people?q=...` | find people by name, for sharing a project (`project`) or adding to a group (`group`) |
| `GET, PUT /projects/{p}/shares`, `POST .../shares/remove`, `POST .../access-request` | who can open a project and why; share it, stop, ask for access ([above](#sharing-one-project)) |
| `GET, POST /projects`, `GET, PATCH, DELETE /projects/{p}`, `GET /projects/{p}/access` | projects, and what you may do in one; an administrator may give a new project its `id` (a lower-case UUID), so one made again keeps its links |
| `GET, POST /projects/{p}/slides`, `POST .../slides/query`, `POST .../slides/remove`, `GET, PATCH .../slides/{s}` | slides |
| `POST /projects/{p}/slides/register` | add up to 200 server files (or, for administrators, streamed `s3://` / `gs://` URLs) at once, each with its case (the `Case` key-value) and key-values, into a dataset and under tags; `source` names the key-values' metadata source (`user`, or `catalog:<id>`); files already in the project are reused, failures reported per file; the registration finishes even if the client stops waiting |
| `GET, PUT /projects/{p}/phi` | each slide's PHI status; set `flagged` or `contains_phi` (annotate), or `unknown` (organise); `no_findings`, `deidentified` and `public_source` are refused by hand |
| `GET .../slides/{s}/info`, `.../tiles/{level}/{col}/{row}`, `.../associated/{name}` | pixels (JPEG tiles, cached in memory; multichannel tiles as `application/x-patina-channels`, `?c=0,3` for some channels) |
| `POST .../slides/{s}/region`, `GET .../slides/{s}/views` | any region as one picture, and what was looked at ([below](#pictures-of-regions-and-what-was-looked-at)) |
| `GET /images/{i}/info`, `.../tiles/{level}/{col}/{row}`, `.../associated/{name}` | the same pixels by image, the URL clients get for a linked slide; readable by anyone who can see a project that uses the image |
| `GET, PUT .../slides/{s}/annotations`, `GET .../annotations/revisions[/{n}]` | annotations and their history |
| `GET .../slides/{s}/display`, `PUT /projects/{p}/display`, `GET, PUT .../slides/{s}/thumbnail` | display settings and thumbnails |
| `GET, POST /projects/{p}/datasets`, `PATCH, DELETE .../datasets/{d}`, `POST .../datasets/{d}/link`, `.../unlink` | datasets |
| `GET /projects/{p}/tags`, `POST .../tags/apply`, `PATCH, DELETE .../tags/{tag}` | tags |
| `POST /projects/{p}/metadata/set`, `.../remove`, `PUT .../metadata/sources/{source}` | key-value pairs; who signed what in a PHI review (`review.*`) changes only through the review calls |
| `GET /projects/{p}/clinical`, `PUT, DELETE .../clinical/{id}` | tables of patients and samples ([format](reference/clinical.md)); changing them needs the right to organise |
| `GET /projects/{p}/review?tag=`, `POST .../review/start`, `.../review/decide`, `GET .../review/export`, `POST .../review/candidates` | review queues: status, order, decisions, CSV and Redact export, candidate boxes ([review.md](review.md#on-a-patina-server)) |
| `GET /news`, `POST .../slides/{s}/opened`, `POST .../slides/{s}/left` | what others changed since you last had each slide open ([notes.md](notes.md#talking-about-a-slide)) |
| `GET /my-work`, `GET, POST /projects/{p}/workflows`, `GET, PATCH, DELETE .../workflows/{w}`, `POST .../workflows/{w}/assign`, `.../distribute` | review workflows: who reviews which case, and each person's My work ([workflows.md](workflows.md)) |
| `GET /projects/{p}/trash`, `POST /projects/{p}/trash/{entry}/restore`, `POST /projects/{p}/relink` | trash; put something back; relink moved files (administrators) |
| `GET /files?dir=...` | browse the slide folders to pick files to add |
| `GET /audit?project=...&before=...&limit=...` | the audit log, newest first |
| `GET /analysis/detectors`, `GET /analysis/models`, `POST /analysis/models/download` | detectors the server can run; models on offer; download them (administrators) |
| `POST .../slides/{s}/analysis` | start cell detection (`kind: detect`, `detector`, `params`, and `region`, `rect`, `whole_slide` or `annotation`) or compartment measuring (`kind: measure`) as a background job |
| `POST /patient-data/find`, `/patient-data/summary` | find and count the patients of [every project you may see](reference/clinical.md#across-projects) |
| `POST /patient-data/export` | save those patients as CSV, with [measured numbers](reference/clinical.md#measured-numbers) |
| `GET .../slides/{s}/detections`, `PUT`, `DELETE`, `GET .../detections/summary` | stored detections (the app's binary format), and their summary as JSON |
| `GET /jobs?project=&slide=&active=`, `GET /jobs/{id}`, `POST /jobs/{id}/cancel` | the caller's jobs (administrators: all), one job's progress, cancel |
| `GET /workers`, `POST /worker/claim`, `POST /worker/jobs/{id}/report`, `.../detections`, `.../fail` | workers next to the data take jobs, report progress and send results ([storage.md](storage.md#jobs-next-to-the-data)) |
| `GET /catalog?q=`, `GET /catalog/{id}`, `GET /catalog/{id}/slides`, `POST /projects/{p}/catalog/{id}/plan`, `.../load` | the public data catalog: search, a dataset and its slides, plan a load, and load slides and annotation layers as a job ([catalog.md](reference/catalog.md#on-a-server-the-catalog-over-mcp)) |
| `/studies/...` | reader studies, with blinding enforced here; see [studies.md](studies.md) |

Outside `/api/v1`: `POST /mcp` is remote MCP for agents (it names itself
`patina-server`; the desktop app's own MCP is `patina-desktop`), acting as the
signed-in user through these same routes, and `/` serves the browser
version when the server has one ([web.md](web.md)).

### Pictures of regions, and what was looked at

`POST /projects/{p}/slides/{s}/region` (MCP `get_region`) draws any part of
a slide as one JPEG or PNG on the server, so an agent can look at slides
with no Patina window open. It works on every format the server reads.

- **Where**: `region` (`[x, y, width, height]` in level-0 pixels) or
  `annotation` (its id; shown with a margin); the whole slide when both are
  left out. A region that runs past the slide is clipped.
- **Size**: `max_size` is the longest side in pixels: 1024 unless given, at
  most 1932, the largest square Claude's vision takes without shrinking it.
  A small region is not enlarged beyond the scan.
- **Channels** (multichannel slides): names or indices, or
  `{"channel": "CD8", "min": 200, "max": 4000, "color": "#ff0000"}`.
- **Contrast**: `saved` (default) uses the slide's saved display settings,
  or `auto` when there are none; `auto` ranges each channel over the slide;
  `region` stretches each channel to the values inside the region, which
  brings out faint marks. On an RGB slide `auto` shows it as scanned.

Shrinking averages every pixel of the pyramid level it reads, so a thin pen
line stays in an overview. The reply has the region shown, the level it was
read from, `downsample`, `um_per_px` (microns per pixel of the picture; null
when the scan's pixel size is not known) and each channel's range. On a
multichannel slide `channels_not_shown` names the channels left out: unless
`channels` names them, that is every channel the slide opens with switched
off, such as autofluorescence and blank ones. Writing can be in one of those
only, so an agent looking for it must ask for them too; `channels_never_shown`
in the views below says which nobody has looked at.

Every region is recorded before it is sent (table `slide_view` in
`server.db`, append-only) and audited as `slide_region`: who, when, where,
at what zoom, and which channels with which ranges. Tiles an agent reads
with `get_tile` are recorded too. `GET .../slides/{s}/views` (MCP
`viewed_regions`) lists them, newest first, with the fraction of the slide,
and of a band along its edge (5% of the shorter side, where writing often
is), that was seen at each zoom or finer. `um_per_px` or `downsample` asks
for one zoom, `channel` counts only views that showed that channel, and
`since` (a time with `Z` or an offset) only later ones. Looking at a slide in the desktop app or a browser
is not recorded, so this measures what an agent was shown, not what a
person has seen.

On a [read-only](#a-server-open-to-the-public) server regions still draw,
and are still recorded.

## Not yet

- **GPU inference.** Jobs survive a restart and can run on a worker next to
  the data ([storage.md](storage.md#jobs-next-to-the-data)). Cell
  detection and measuring on the server are in
  [analysis.md](analysis.md#on-a-patina-server); the browser version,
  WebMCP and remote MCP are in [web.md](web.md).
- **PHI status gates.** Each slide has a `phi` flag in `server.db` (default
  `unknown`). The PHI check sets it to `flagged` or `no_findings` when a
  slide is added ([phi.md](phi.md#on-a-server)), and people and agents
  tighten it through `/projects/{p}/phi` and the `phi_status` and `set_phi`
  MCP tools. It is not enforced yet: who may certify `deidentified` and what
  each state gates (sharing, export, cloud AI) are Phase 10b. A proposal is
  in [reference/phi-checks.md](reference/phi-checks.md).
- **Other databases.** The server's records, projects' contents, job list and
  access log are SQLite files, read and written through one storage interface
  (`crates/patina-server/src/records.rs`). A second version keeps them as
  documents (`crates/patina-server/src/docs/`) in Firestore's
  MongoDB-compatible form, in MongoDB or in PostgreSQL, and passes the same tests
  (`crates/patina-server/tests/records.rs`). A server picks it with
  [`[database]`](#in-a-database-instead-of-files). Runs on Firestore itself
  and several copies of one server are still to come; the order of
  work is in the repository's `planning/google-cloud.md`.
- **Bulk import** (uploads, import jobs, in-place registration with path
  mapping, publishing a desktop project). A proposal is in
  [reference/bulk-import.md](reference/bulk-import.md).
- Multichannel tiles over the wire (with the multiplex phase), filesets
  that move together, and server-side search.
