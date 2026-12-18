# A view-only site

A view-only site shows chosen projects to anyone, with no sign-in, no
editing and no analysis. It is meant to run without a Patina server at all:
a Cloudflare Worker answers the viewer's requests from a snapshot kept in
R2, and slide tiles come from the edge cache or straight from the public
datasets. The plan is in the "Cloudflare view-only" tab of the hosting
plan; this page covers the part built so far, the snapshot.

## Making a snapshot

Load the showcase datasets into projects on an ordinary `patina-server`
(your own computer is fine), then:

```sh
patina-server --data DIR publish-static --out site/ \
    --project 3f2c... --project 9a71... \
    --catalog camelyon16 --catalog tcga-chol
```

`publish-static` reads every response a visitor's viewer could need from
the server's own `/api/v1` routes and writes them to `site/`:

| Path | What it holds |
| --- | --- |
| `blobs/<sha256>` | One response body, stored once however many paths share it |
| `manifests/<version>.json` | Every published request path, with its blob, content type and status |
| `current.json` | Which manifest is live; written last |

Copy the folder to an R2 bucket, for example
`rclone sync site/ r2:patina-public/`. A new publish adds new blobs and a
new manifest and then switches `current.json`, so the old version keeps
answering until you delete its manifest.

What a snapshot holds:

- `/api/v1/server`, with `read_only` and `anonymous` set and no sign-in
  methods, so the apps skip sign-in and hide editing.
- `/api/v1/projects` listing only the published projects, each with a
  visitor's access (read-only, not an administrator).
- For each project: the project, its access, slides, datasets, tags and PHI
  states; for each slide: the slide, its info, display settings,
  annotations, detections and thumbnail.
- For each image: `/api/v1/images/{id}/info` and its thumbnail. Label and
  macro images are left out unless you add `--associated all`, since labels
  can carry names.
- For each `--catalog` entry: the entry and its slide table, and
  `/api/v1/catalog` searching only those entries.

Every other response is byte for byte what the server answers, and a test
compares the two, so the site keeps the server's paths, response shapes and
image ids.

## What may be published

Only images that cannot hold patient data: slides streamed from a public
dataset whose PHI state is `public_source` (under the server's
`[slides] allowed_prefixes`, when it has any), and Patina's generated demo
slides. If a project named holds any other slide, `publish-static` stops
before writing anything and lists the slides it refused. Slide files are
never copied, and tiles are not part of the snapshot.

## Opening the site in the apps

The browser build served from the site opens it straight away, with no
sign-in page: `/api/v1/server` says `anonymous`, so the viewer connects as
a visitor. In the desktop app, type the site's address in **Sign in to a
server**; it shows **Open** instead of sign-in fields, and the site is
remembered like any server. Agents use `server.open-view-only`.

A visitor is a member of a read-only group on every published project, so
the apps' own permission checks grey out drawing, editing, organising and
analysis. Finding slides by tag, dataset or key-value works too: the
snapshot holds every slide's record (`GET .../slides/query`, which a live
server answers as the query with no filter) and the app filters it
itself. A live server with `[server] read_only` now also lets
`POST .../slides/query` through, since it changes nothing.

## The Worker

`deploy/cloudflare/` holds the Worker that serves a snapshot:

| Request | Answer |
| --- | --- |
| `GET /api/v1/...` | The snapshot's response for that path, with an ETag; `cache-control: public, max-age=60` |
| `GET /api/v1/catalog?q=...` | The published catalog entries whose text holds every word of the query |
| `GET /api/v1/images/{id}/tiles/{level}/{col}/{row}` | The tile from the edge cache, else from R2 under `tiles/`, else (when `TILE_ORIGIN` is set) from that server, then kept in R2 |
| `GET /api/v1/me`, `/api/v1/terms` | 401: nobody signs in |
| `POST`, `PUT`, `PATCH`, `DELETE` | 405 `read_only` |
| Anything else under `/api/` | 404 in the server's error shape |
| Every other path | A static file from `public/` |

It reads `current.json` again at most every 30 seconds, so a new publish
is live within half a minute. Tiles are served only for images in the
snapshot.

To deploy:

1. Create an R2 bucket named `patina-public` (or change the names in
   `wrangler.jsonc`) and copy a snapshot into it.
2. Fill `deploy/cloudflare/public/`: the web build in `app/`
   (`packaging/server/build-server.sh` makes it), the docs site in `docs/`
   (`mdbook build`), and edit the landing page `index.html`.
3. Optionally set `TILE_ORIGIN` to a `patina-server` with
   `[slides] public_tiles = true`, so tiles the cache lacks are fetched
   once and kept. Without it only cached tiles are served.
4. `npx wrangler deploy` from `deploy/cloudflare/`.
5. In the Cloudflare dashboard, set a Workers spending limit and a rate
   limiting rule on `/api/*`.

`npm test` in that folder runs the Worker's tests with Node alone. With
`SNAPSHOT_DIR` pointing at a `publish-static` folder they also serve every
path in it and compare the bytes; `PATINA_SNAPSHOT_OUT=DIR cargo test -p
patina-server --test publish` writes one.

## Not built yet

- Filling the tile cache without a server: per-image tile indexes for
  passing JPEG tiles through from the public buckets, and cache warming
  (V4).
- Per-image tile indexes for passing JPEG tiles through from the public
  buckets (V4).
- Splitting very large detection sets into spatial chunks.
