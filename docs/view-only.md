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

## Not built yet

- The Worker that serves the snapshot and the tiles (V2, V4).
- The apps reading `read_only` and `anonymous` (V3). The live server
  already reports `read_only` from `[server] read_only`.
- Per-image tile indexes for passing JPEG tiles through from the public
  buckets (V4).
- Splitting very large detection sets into spatial chunks.
- `POST /slides/query`, which a static snapshot cannot answer; V3 has the
  viewer filter the slide list itself on a read-only site.
