# A view-only site

This is how [patina.bio](https://patina.bio) runs. [Ways to run
Patina](ways-to-run.md) compares it with the others.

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

### On your own domain

The **Deploy view-only site** workflow serves the site on `view.patina.bio`
in place of its `workers.dev` address (the `domain` input; empty for
`workers.dev` only), so that what is set up for the domain holds for every
way in. Cloudflare creates the DNS record itself, so the zone
must be in the same account, the hostname must have no CNAME already, and
the API token needs **Zone: Read**, **Workers Routes: Edit** and
**DNS: Edit** on that zone. Give several hostnames separated by commas,
such as `patina.bio,view.patina.bio`, to serve the front page (below) on
the bare domain too; a full demo server (`docs/deploy.md`) then needs a
hostname of its own, such as `demo.patina.bio`.

### The front page

`public/index.html` is the site's front page, for people who have never
seen Patina. It shows one of the published slides live at the top (the
`patina:hero` meta tag names it; else the first brightfield slide), then a
gallery of every published slide, read from `/api/v1/projects` when the
page loads, so a new snapshot changes it with no edit. Each card is titled
with its project's name and description (what the example shows); where a
project has several slides, the title names the slide's part of the project
name ("ORION colorectal cancer: H&E"). A multiplex slide's picture is drawn
from its channels. The live slide zooms with Ctrl or ⌘ and the scroll wheel
(or a trackpad pinch), so plain scrolling moves the page past it. A card opens its
slide in the web viewer, `/app/#/projects/ID/slides/ID`, on a laptop or a
phone alike.

### Guided tours

`/app/#/tours/alignment` walks a visitor through a [guided
demo](guided-demos.md#in-a-browser) in the viewer. The front page leads with
it. Every demo with a `web` table in `guides/` gets one.

A tour costs nothing to serve: `guides.py` (below) writes its steps, its
prepared result and its slides' tile packs into `/guides/tours/` and
`/guides/packs/`, and the Worker (`src/guides.js`) answers for them as a
read-only project, `guide.alignment`, without asking R2, the tile server or
the month's budget. `node e2e/shell/tour.mjs` plays it as a visitor would and
fails if anything else is asked for.

### Recordings of the guided demos

`/guides/` shows the [guided demos](guided-demos.md) as videos to watch, with
each step to read below. `deploy/cloudflare/scripts/guides.py` makes the page
when the site is built: the words from `guides/*.toml`, the videos from the
recordings in `docs/img`. A new demo has to be added to `ORDER` there, and
needs its recording; the build says so if either is missing. To see it on your
computer (needs ffmpeg):

```sh
python3 deploy/cloudflare/scripts/guides.py deploy/cloudflare/public/guides
```

### The viewer on the site

`/app/` on the site is the HTML shell around the wasm viewer (see [the
browser build](web.md)), laid out by `deploy/cloudflare/scripts/app.sh`:
the shell's page is `/app/index.html`, and trunk's page, the classic
viewer drawn wholly in egui, moves to `/app/classic.html` (the shell's
menu links to it). On a view-only site the shell asks nobody to sign in
and offers only what changes nothing: the Look, Cells and Compare tasks,
without Annotate, Review, the cell detector, or renaming and deleting
annotations. Every page says **View only**: at the foot of the rail, or on a
phone in the header and by the slide's name. Press it to read what you can do
here, and where to do the rest: the Patina app or, on a site with accounts,
signing in. Someone signed in doesn't see it in their own projects, where they
can change things. Links made for the classic viewer
(`/app/#project=ID&slide=ID&view=X,Y,ZOOM`) open the same slide in the
shell. `e2e/shell/view-only.mjs` checks all of this against a local copy of
the site: a published snapshot served by the Worker itself.

### A visitor's AI agent

In a browser with [WebMCP](web.md#webmcp), a visitor's AI agent can use the
site without signing in. It is offered what the visitor can do and nothing
else: `find_slides` and `open_slide`, moving the view, channels and colours,
the published annotations and cells, Compare, scans, `screenshot` and `wait`.
The list is `VISITOR` in `crates/patina-app/src/mcp.rs`; a new command is left
out until it is added there. The front page, which has no viewer, offers
`find_slides` alone, and its answers link to the app.

`find_slides` (`crates/patina-app/web/find.js`) searches the showcase, its
scans and the data catalog's lists. `open_slide` opens what it found, after the
same card as any agent's ([AI-4](design.md#agents)): the person presses **Go
there** or **Keep following**.

Chrome and Edge have WebMCP only as an origin trial, on sites whose pages
carry a token. Chrome's for `https://patina.bio` is in the front page's
`origin-trial` meta tag, and `scripts/app.sh` copies it to `/app/`. It ends on
25 May 2027: register again on
[Chrome's trial page](https://developer.chrome.com/origintrials/) before then
and replace it, or the tools disappear without an error. There is none for Edge
or for `view.patina.bio`. To try WebMCP on another address, start Chromium with
`--enable-features=WebMCP`, or turn on `chrome://flags/#enable-webmcp-testing`.

The quick look (`public/look/`, `/look/#PROJECT/SLIDE`), which the front
page gave phones before the viewer had a phone layout, still answers its
old links: a small pan-and-zoom viewer with
no dependencies, with buttons for the project's other slides. It reads the
same tiles as the web viewer and draws a coarser level where a finer tile
is not on the site. A multiplex slide shows up to four channels, picked by
name (nuclei blue, then epithelium green, immune cells magenta and
stroma or vessels orange), each scaled between levels read from its
coarsest tile; the channel tiles come from the tile server. The quick look
draws the slide's annotations and, for a slide with detections, a density
map of where the cells are: `publish-static` writes
`{slide}/detections/density` (cell counts on a grid of about 200 squares
across), since a phone cannot load a whole detections file. One button
hides them.

### Scans beside slides

Under the gallery the front page shows patients with a radiology scan as
well as a slide, listed in `public/radiology/studies.json`. The site has no
server to decode DICOM, so the viewer reads the scans itself: it fetches
the files from the Imaging Data Commons' public bucket and decodes them in
the page (`patina_radiology::IdcSource`). Nothing is re-hosted. A button on
a card opens `/app/#radiology=idc:SERIES&slice=N`, where `SERIES` is IDC's
CRDC series UUID and `N` the slice to start at, from 0. `&window=W,L` sets
the window's width and centre to start with, for a series whose own window
is a poor one. The slides
themselves are ordinary rows of `showcase.tsv` (the `tcga-rad-path`
dataset); a patient's card shows only once their slide is published.

Beside the list, each series has `SERIES.json`, its slices' positions and
sizes and nothing about the patient, so the first slice shows without
reading every file's header (about 0.24 s against 2.4 s for a 132-slice CT
at 50 Mbit/s), and `SERIES.jpg`, the card's picture. To add a series:

```sh
cargo run -p patina-radiology --example idc_index -- SERIES \
    > deploy/cloudflare/public/radiology/SERIES.json
cargo build --release -p patina-radiology --example idc_digest
cargo build --release -p patina-radiology --example idc_browser \
    --target wasm32-unknown-unknown
node e2e/radiology/idc-browser.mjs SERIES
```

The last step decodes every slice in Chromium, compares each with the
desktop decoders, and times the loading. `node e2e/radiology/site.mjs
SNAPSHOT` then runs the whole site from a snapshot folder: every card at a
laptop and a phone size, the pixels against the desktop app, and fast
scrolling. Pick series stored uncompressed or
as RLE or 8-bit JPEG, which the browser build decodes, with a licence that
allows reuse. Leave out scans that show a face: one can be rebuilt from the
slices.

A series can also list `outlines`: DICOM Segmentation files others published
for that very series, by their CRDC series UUID, with who made them (`by`,
`made`, `doi`, `licence`). The viewer reads them from the same bucket and lists
them under **Published outlines**. Say in `made` whether a person checked them,
going by the publisher's own record: the file's own label can be out of date.
`node e2e/radiology/outlines.mjs SNAPSHOT` checks them.

### Without a computer of your own

`deploy/cloudflare/showcase.tsv` lists the showcase: which public slides go
into which project. The **Publish view-only snapshot** workflow (run it from
the Actions tab) builds Patina, loads those slides on a scratch server from
the data catalog, with the dataset's annotation layers
(`deploy/cloudflare/scripts/showcase.sh` and `showcase.mjs`, over the
server's REST API), runs `publish-static --tiles` and copies the result to
the R2 bucket, the pointer last.

Each row of `showcase.tsv` names a dataset, a project and its id, a filter
(a slide name or case), the slides it adds with their ids and, optionally, which annotation layers to add (blank for
all, `none`, or layer ids), a GeoJSON file of annotations to add to the
row's slides (`tour/normal_108.geojson` is the annotation tour: one of
each drawing tool, labelled as a demonstration), and the project's
description. Multiplex slides are saved with the quick look's four
channels as their display, so the web viewer opens them the same way
rather than with every channel on. Brightfield slides get
[slide QC](workflows.md#slide-qc)'s outlines, so visitors can hide the
background. The outlines themselves stay hidden until a visitor switches on
**Slide QC**. The annotation tour is left out, to show only its own shapes.

Shared links (`/app/#/projects/ID/slides/ID`, the older
`/app/#project=ID&slide=ID`, `/look/#ID/ID`) hold those
ids, so they keep working from one publish to the next. The project is
made with the id in the list; a slide's id is its place in the order the
project's slides were added, and the run stops before publishing if a
slide does not get the id listed for it. Rename or redescribe a project
freely, but keep its id, and add new slides after the old ones.

Detection layers are large (the ORION cell table is 443,514 cells, about
99 MB as Patina stores them), and the web viewer reads a slide's
detections whole when it opens the slide; the Worker sends them gzipped
(about 73 MB for ORION) to browsers that accept it. It uses the deploy's secrets; R2's S3 keys are derived from
the API token, so the token needs **Workers R2 Storage: Edit**. Edit the
list and run it again to change what the site shows.

## Tiles

A Patina server re-tiles every slide to its own 512-pixel grid and
re-encodes each tile as JPEG, whatever the file stores (an SVS has 240 or
256-pixel tiles), so the site cannot pass a file's own tiles through: they
would not match the addresses the viewer asks for. Instead, `--tiles`
renders them ahead, with the same code the server uses, so each is byte
for byte what the server would answer:

```sh
patina-server --data DIR publish-static --out site/ --project 3f2c... \
    --tiles --tile-levels 6
```

They go to `site/tiles/<image>/<level>/<col>/<row>`, which is where the
Worker looks. `--tile-levels N` renders only the N coarsest levels (enough
to look around a slide; deeper zooms then come from `TILE_ORIGIN`, or not
at all). `--max-tiles` (200,000 by default) stops a run that would render
more, before it starts; a whole CAMELYON16 slide is about 100,000 tiles
and 3 to 5 GB. Tiles already in the folder are kept, so an interrupted run
picks up where it stopped and later publishes reuse them. Multichannel
images are rendered as view tiles (see [web.md](web.md)), one file per
channel named `<row>.c<channel>.view`, and only their 5 coarsest levels at
most, since each level holds a file per channel; deeper zooms come from
the tile server, which takes a few seconds to make a tile nobody has
viewed yet (the Worker keeps each one in R2 after that).
`--multichannel-levels N` sets their own limit instead (`all` for every
level: ORION CRC33_01 is about 190,000 files, some 5 GB; to fill in deep
levels, warming up, below, is the better way). The "Publish
view-only snapshot" workflow takes it as an input. The Worker keeps view tiles apart from raw ones in R2 and
in the edge cache (the `enc=view` query is part of the key).

### Warming up the tiles

The **Warm up view-only tiles** workflow makes every tile the live slides
still lack, down to full resolution and for every channel, and stores them
in R2, so visitors never wait for the tile server on those slides. It runs
only when someone starts it from the Actions tab; publishing and deploying
never start it. The site stays up while it runs and its snapshot is not
touched.

Tick **dry_run** first to see how many tiles each slide lacks. The five
showcase slides have about 254,000 tiles, some 6 to 7 GB, of which a
publish renders about 7,400. Tiles already in R2 are skipped, and new ones
are uploaded 2,000 at a time, so a run that is cancelled or reaches GitHub's
6-hour limit is finished by running it again. A tile that fails four times
is left out and listed at the end, and the run is marked failed; running it
again makes only those. Run it again too after the showcase gains a slide.

It fills R2, which every visitor's tiles come from, and not the copies each
Cloudflare data centre keeps for its own visitors: those fill as people
look. `deploy/cloudflare/scripts/warm.mjs` does the work, with the same
server image as the site's tile server.

## The catalog

Besides its own examples, the site shows the slides of every dataset in the
[data catalog](datasets.md) under CC0 or CC BY: 78,976 slides in 74 datasets
(December 2026). Datasets for non-commercial use only and those that state no
licence [do not open here](#datasets-that-dont-open-on-the-site). Scans are not listed; someone signed in can add
[those of a slide's patient](#scans-of-the-catalogs-patients) to a project of their own.
`/app/#/catalog` lists the datasets, and a
dataset's page its slides, with its licence and citation. Both have filters
(slide type, scans of the same patients, annotations, stain, organ), kept in
the address so a filtered list can be shared.

Tumour outlines that a dataset's publisher drew (210 slides of CAMELYON16 and
17) are drawn on the slides, with their class, maker and licence. Nothing is
stored for them: when such a slide is opened, the Worker (`src/outlines.js`)
reads the published file from the dataset's bucket and answers with the same
features the apps make. Masks and slide labels are only listed.

Nothing about the slides is in the snapshot. `scripts/catalog.py` writes the lists
from `catalog/` into `public/catalog-data/` when the site is deployed (33 MB
of static files, a second's work), and the Worker (`src/catalog.js`) answers
the viewer from those: a page of 60 slides is a read-only project with the id
`catalog.DATASET.PAGE`, and a slide's id is its image id. An image that is in
neither the snapshot nor those lists is refused, so taking a dataset out of
the catalog, or changing its licence, takes its slides off the site with the
next deploy. An `s3` dataset needs its lock in `catalog/locks/`.

A catalog slide's tiles come from its tile pack, else from single tiles kept
in R2, else from the tile server, within the limits below. A slide that has
no pack yet still opens, but its first view waits for the tile server.

### Datasets that don't open on the site

The catalog also lists the other slide datasets that the desktop app opens: 114 in
December 2026. They come after the ones that open here, under **For the desktop
app**, and a filter tells them apart:

- **Download required**: the slides are inside zip files, are sent only by IBM Aspera,
  are of a kind that can't be read in parts, or are Xenium or Visium HD runs that were
  not prepared for the site. ACROBAT is one.
- **Desktop app only**: the app reads them from the publisher, but this site does not.
  Their licence is for non-commercial use only or not stated, or the archive that
  keeps them limits how often it may be read.

Such a dataset's page has its description, licence and citation, says why it doesn't
open and how large it is, and gives the steps to get it with Patina on a computer. The
first is a link, `patina://catalog/ID`, that shows the dataset in the desktop app's Data
catalog. It downloads nothing. It needs version 0.2.5 or later. On
a phone, **Send this page** passes the link on. Nothing of these datasets is stored
or shown: `scripts/catalog.py` writes only what the catalog says about them, under
`elsewhere` in `datasets.json`. An agent's `find_slides` gives them as
`desktop_app_only`. Datasets that hold only scans are not listed yet
([#951](https://github.com/jim-bo/patina/issues/951)).

### Scans of the catalog's patients

Someone signed in can add the CT, MRI and PET of a slide's patient to a project
of their own. The rule is the owner's (December 2026): a scan is offered if
anyone can get it without an approval step. Having to register would be fine;
an approval, such as dbGaP's, is not.

`deploy/cloudflare/scans.tsv` lists the series, 15,161 of 1,799 patients in
December 2026; one that is not in it can't be added. `scripts/make-scan-list.py`
writes the list and holds its rules. Every series has an open licence of its own
and lies in one of the archive's two open buckets, from which a file of each
collection was read without an account. Positioning images, projections,
uncorrected PET and files the browser can't read are left out.

**Some of these scans show a face.** One CT of each of 102 PET visits was looked
at in December 2026, and 65 showed a whole one, all in TCGA and CPTAC
collections, while those looked at in the CMB collections stop at the neck. The archives'
[terms](https://www.cancerimagingarchive.net/data-usage-policies-and-restrictions/)
forbid trying to find out who a patient is, also from a reconstruction, so don't
offer a surface view of the head.

Nothing is copied. A project keeps the series id, name and patient, and the
browser reads the images from the public archive. That goes for the small
pictures in a project too: the browser reads one slice near the middle of each
scan on screen, about half a megabyte, and draws it small
(`web-shell/src/lib/scanpicture.js`). The site keeps and serves none.

### Xenium and Visium HD runs

The site shows the [Xenium runs](xenium.md) in `deploy/cloudflare/xenium.tsv` and the Space Ranger 4+
[Visium HD runs](visium-hd.md) in `deploy/cloudflare/visium-hd.tsv`: their image (multiplex fluorescence
for Xenium, full-size H&E for Visium HD), the outlines of their cells, and the cells coloured by any gene.
The dataset's page in the catalog says how many of its runs open here. The others open in the desktop app.

A run is not read when somebody looks at it, because its publisher offers archives of up to 40 GB.
`patina-server pack-tiles` prepares it beforehand and writes two files, which are kept in R2:

- `packs/overview/VERSION/IMAGE.pack`: its tiles, as for any slide, but of every level
- `packs/cells/1/IMAGE.cells`: the outlines, the measurements, the list of genes and the counts of
  each gene, each of them compressed on its own (`crates/patina-server/src/cell_packs.rs`
  describes the file).

The Worker (`src/cells.js`) answers each request with one range of that file, passed on as it is stored.
The tile server is never asked, so a run costs storage and nothing per look. The browser colours the
cells itself: choosing a gene fetches that gene's counts only (2 to 4 KB for a typical Xenium gene;
about 5 KB on average and at most 65 KB on the 38,993-cell Visium HD breast cancer run).

To add a run:

1. Put its line in `deploy/cloudflare/xenium.tsv` or `deploy/cloudflare/visium-hd.tsv`. Its dataset has to be under CC0 or CC BY.
2. Start the workflow *Prepare spatial runs (Xenium and Visium HD)* from the Actions tab with **run** ticked, or run
   `node deploy/cloudflare/scripts/prepare-xenium.mjs --bucket NAME --run` with R2's keys
   ([Preparing the catalog](#preparing-the-catalog)). Pass `--dataset visium-hd-10x` to prepare only Visium HD runs.
   Without `run` it lists what is missing.
3. Deploy the site.

The Xenium lung run has 150,365 cells. Its tiles take 118 MB of storage and its cells and genes 15 MB, where the publisher's
files take 1.1 GB. On a phone-sized screen at 10 Mbit/s, with the viewer already loaded, the image is there
after 2.5 seconds and the cells after 10 (7.7 MB). A gene takes 0.6 seconds (at most 0.1 MB).

The Visium HD fresh-frozen breast cancer run (`Visium_HD_FF_Human_Breast_Cancer`) has 38,993 cells and
18,132 genes. Its H&E tiles (6 levels, 1,253 tiles) take 160 MB of storage and its cells and all 18,132
genes 99 MB (3.0 MB outlines, 0.32 MB measurements, 0.25 MB gene list, 85 KB header fitting in one initial
range read), where the publisher's files take 3.1 GB. On a phone-sized screen at 10 Mbit/s, with the viewer
already loaded, the H&E image is there after 1.5 seconds (0.19 MB), the cells and gene list after 7.2 seconds
(6.2 MB), and EPCAM's counts are 10 KB. These were measured in Chromium on a computer with four processor
cores, against a local copy of the site (December 2026). `e2e/shell/xenium.mjs` and `e2e/shell/visium-hd.mjs`
measure them and check the counts of small made-up runs (including Visium HD's uncounted outlines).

The daily clean-up leaves these files alone. A run can't be added to a project of one's own yet,
and single transcripts are not on the site.

### Tile packs

`patina-server pack-tiles` writes one file per slide with the slide's info,
thumbnail and tiles (`crates/patina-server/src/packs.rs` describes it). The
Worker reads small packs whole and tiles of large ones with range requests.
One object instead of a hundred or more makes a slide cheap to upload, list
and delete. They are kept in R2 as

- `packs/overview/VERSION/IMAGE.pack`: the coarsest levels that hold at most
  32 megapixels together, usually down to 1/16 of the scanned size;
- `packs/full/VERSION/IMAGE.pack`: every level, for slides many people open.

`VERSION` is the renderer version (`src/renderer.js`), a number for each kind
of slide (single file or DICOM folder, with channels or without). After a
change to how one kind's tiles look, raise its number: the next preparation
run redoes those slides and no others, and the site shows the old tiles until
then.

### Preparing the catalog

`scripts/warm-catalog.mjs` makes the packs on your own computer and uploads
them, so the cloud renders nothing for them. Only you start it. It needs Node
22, Python 3.11, a release build of `patina-server`, and an R2 API token with
**Object Read & Write** on the bucket:

```sh
cargo build --release -p patina-server
export R2_ENDPOINT=https://ACCOUNT.r2.cloudflarestorage.com
export AWS_ACCESS_KEY_ID=... AWS_SECRET_ACCESS_KEY=...
cd deploy/cloudflare
node scripts/warm-catalog.mjs --bucket patina-public --dry-run
node scripts/warm-catalog.mjs --bucket patina-public --limit 100
node scripts/warm-catalog.mjs --bucket patina-public
```

It asks R2 what is there and makes the rest in a mixed order, so it can be
stopped with Ctrl+C, with some of every large dataset done, and started
again. It stops at the storage limit. A trial on 105 slides (December 2026, 4
cores) took 59 seconds and downloaded 1.4 GB; for the whole catalog that
comes to about 213 GB of packs, 1 TB of downloads and 11 hours. A full pack
is far larger, about 370 MB for one breast cancer slide. Slides that fail, and
those with a few blank tiles because the file could not be read there, are listed in
`warm-catalog-failed.log`. `--list FILE --redo` makes chosen slides again.
`--popular 20` instead makes full packs of the 20 catalog slides opened most
in the last 30 days, from the usage counts.

### On a server

`deploy/cloudflare/warm-server/warm.sh` makes the same packs on a Linux
server, into a folder, with no key for the bucket. It needs bash, internet
access and about 220 GB of disk; no admin rights, no other software.
`scripts/warm-bundle.sh OUT_DIR` builds the archive to copy there: the script,
the list of slides, and a `patina-server` that runs on glibc 2.17 or newer.

```sh
tar xzf patina-warm-linux-x86_64.tar.gz && cd patina-warm
./warm.sh test     # 100 slides, and what all of them would take
./warm.sh start    # in the background; you can log out
./warm.sh status
./warm.sh stop     # start goes on from there
```

It waits out a lost connection and stops when 10 GB of disk is left.
`WARM_DIR=/big/disk/packs` puts the packs elsewhere. Under Slurm, use
`./warm.sh run` as the job's command; `PART=1/4` to `PART=4/4` let four jobs
that share the folder split the work.

Later, from any computer that sees the folder and has the bucket's key (Node
22, Python 3.11 and this repository):

```sh
node scripts/warm-catalog.mjs --bucket patina-public --from /big/disk/packs
```

It uploads only what R2 does not have, and only whole packs of the current
renderer that belong to slides the site shows, up to the storage limit.

### On Cloudflare

The workflow **Prepare the catalog's slides**
(`.github/workflows/view-only-catalog.yml`) makes the same packs on Cloudflare
Containers, beside the storage they go to. Start it by hand from the Actions
tab. As it stands it only counts and estimates; its boxes choose more:

| `run` | `live` | What happens |
| --- | --- | --- |
| | | Says what a trial would do and cost |
| x | | A trial: 100 slides on 4 machines into a bucket of its own, checked and deleted again |
| | x | Counts the slides the site has no pack of, and what they would cost |
| x | x | Makes those on 40 machines and stores them where the site reads them |

It costs money, and with `live` it changes the site, so ask the owner before
each run. It puts up a Worker of its own (`warm-containers/`, `patina-warm`),
which answers only that run, and removes it at the end; the site and its tile
server are not redeployed. `scripts/warm-containers.mjs` hands the slides out,
tries failures again, checks what is stored and reports the time and cost.
Packs are stored as they are made, so a run that stops loses nothing and the
next one goes on from there. It starts no more slides after 10 minutes for a
trial or an hour with `live`, and stops at 290 GB.

The whole catalog was prepared this way on 2026-12-23: 78,869 of 78,877 slides
in 9 minutes, 227 GB, about $2 at list prices (traffic is within the plan's
1,000 GB a month). The other eight cannot be: five have no small enough
zoomed-out level, two are incomplete or damaged as published, and one is
[#295](https://github.com/jim-bo/patina/issues/295). Every later run tries them
again and names them.

### On Google Cloud

`scripts/gcp-warm-catalog.mjs` tries the same work on Google Cloud Run: many
machines at once, each making its share of the slides
(`deploy/cloudflare/warm-cloud-run/task.sh`) into a private bucket. It is
only a trial of 100 slides that measures the time and works out the cost of all
of them. It then removes everything it made, and uploads nothing to the site.
For the site itself Cloudflare is cheaper: Google charges about $25 to send the
packs there.

```sh
node scripts/gcp-warm-catalog.mjs          # what it would do and cost
node scripts/gcp-warm-catalog.mjs --run    # costs money: ask the owner first
```

### Limits

Set in `wrangler.jsonc`:

| Limit | Default | What happens there |
| --- | --- | --- |
| `RENDER_USD` | $10 a month | No tile server starts until the next month (UTC). Stored tiles still show, and the viewer says why close-ups are missing |
| `RENDER_AT_ONCE` | 8 | More slides needing the tile server at one time are told to try again |
| `OVERVIEW_GB` | 300 | The daily clean-up deletes the packs of the slides viewed least |
| `CLOSEUP_GB` | 100 | The same, for full packs and single tiles |
| `RENDER_LIMIT` | 600 a minute | A visitor's requests for tiles to be made; more get 429 |
| `TILE_LIMIT` | 3,000 a minute | The same for all tiles their data centre has not cached |
| `ASK_LIMIT` | 120 a minute | A visitor's searches of the catalog (more get 429) and usage counts (more are not counted) |

The money limit is the Worker's own arithmetic, not Cloudflare's bill. A
Durable Object (`src/ledger.js`) charges each slide's tile server from its
start until it would fall asleep, at the full rate of its size and without the
plan's included hours (`tiles/cost.js`), so it should stop early rather than
late. It covers tile servers only: storage has the limits above, and requests
have none but the visitor's. Set a budget alert in the Cloudflare dashboard as
well. The example slides are under the money limit too, but the clean-up never
deletes their tiles or counts them, nor those of the Xenium and Visium HD runs.

## The tile server

`patina-server tiles-only` serves `/api/v1/images/{id}/info`, `/tiles/...`
and `/associated/...` with no database and no accounts, with the same code
and so the same bytes as a full server. The Worker tells it each image's
slide URI in an `X-Patina-Uri` header, from the manifest's `image_uris`;
it refuses a URI that is not the image's own (the id is a hash of it) or
not from a public dataset. It is meant to sit where only the Worker can
reach it.

On Cloudflare it runs as a Container in a Worker of its own, `patina-tiles`
(`deploy/cloudflare/tiles/`), which has no address and is reached only
through the site Worker's `TILE_SERVER` binding. It is apart so that
deploying the site leaves it running: a deploy restarts a Worker's Durable
Objects, and tiles not made yet fail until their containers answer again.
There is one instance per image id so each keeps its slide
open, asleep after 3 minutes without a request. The first tile after a
quiet spell waits a few seconds while it starts; every tile it makes is
kept in R2, so each is made once. `TILE_INSTANCE` picks its size
(`standard-1` is half a vCPU and 4 GiB). This is what serves multichannel
slides and the zoom levels not rendered ahead.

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
| `GET /api/v1/projects/catalog.DATASET.PAGE/...` | A page of the data catalog, as a read-only project |
| `GET /api/v1/images/{id}/ready` | For a catalog slide: whether its zoomed-out and full packs are there, and whether close-ups are paused |
| `GET /api/v1/images/{id}/tiles/{level}/{col}/{row}` | The tile from the edge cache, else from R2 (`tiles/` or the slide's pack), else from the tile server (the image's container, or `TILE_ORIGIN`), then kept in R2 |
| `GET /api/v1/me`, `/api/v1/terms` | 401: nobody signs in (or see [Accounts](#accounts)) |
| `POST /api/v1/events` | 204; a usage count from the front page, the quick look or the web viewer (below) |
| `POST /api/v1/projects/{p}/slides/{s}/opened` | 204; counted as the web viewer opening that slide |
| `POST`, `PUT`, `PATCH`, `DELETE` | 405 `read_only` |
| Anything else under `/api/` | 404 in the server's error shape |
| Every other path | A static file from `public/` |

It reads `current.json` again at most every 30 seconds, so a new publish
is live within half a minute. Tiles are served only for images in the
snapshot or the catalog lists.

To deploy:

1. Create an R2 bucket named `patina-public` (or change the names in
   `wrangler.jsonc`) and copy a snapshot into it.
2. Fill `deploy/cloudflare/public/`: the web build in `app/`
   (`packaging/server/build-server.sh` makes it), the docs site in `docs/`
   (`mdbook build`), the catalog lists in `catalog-data/`
   (`scripts/catalog.py`), and edit the landing page `index.html`.
3. Tiles in neither cache come from the tile server container (below),
   which needs Docker on the machine that deploys and the
   `ghcr.io/jim-bo/patina-server` image published (a release tag) and
   public. Or set `TILE_ORIGIN` to a `patina-server` with
   `[slides] public_tiles = true` instead, or remove the
   `durable_objects` block from `wrangler.jsonc` to serve rendered tiles
   only.
4. `node scripts/tiles.mjs` (the tile server, when it changed), then
   `npx wrangler deploy`, both from `deploy/cloudflare/`.
5. In the Cloudflare dashboard, set a Workers spending limit and a rate
   limiting rule on `/api/*`.

`node scripts/config.mjs [--no-tiles] [--bucket NAME]` writes
`wrangler.generated.json` from `wrangler.jsonc`, with or without the tile
server container; deploy with `npx wrangler deploy --config
wrangler.generated.json`.

Or let GitHub do steps 2 to 4: the **Deploy view-only site** workflow
(Actions tab, run by hand) runs the Worker's tests, builds the web viewer
and the docs into `public/`, and deploys. It needs two repository secrets,
`CLOUDFLARE_API_TOKEN` (with Workers Scripts, Workers R2 Storage and
Containers edit rights) and `CLOUDFLARE_ACCOUNT_ID`. Tick **tile_server**
once a release has published the `ghcr.io/jim-bo/patina-server` image.

It is quick because it skips what has not changed. The compiled web viewer
is kept under a hash of the code it is built from
(`scripts/wasm-inputs.sh`), and compiled dependencies are kept between
runs. The tile server is deployed only when its image or the files in
`tiles/` changed (`scripts/tiles.mjs` compares a fingerprint with the live
one). It ends by checking the live site (`scripts/check-live.mjs`): the new
pages are served, people can sign in, and the tile server makes a tile.

Cloudflare can take GitHub's machine for a bot and answer every request in
place of the site (403 with `cf-mitigated: challenge`). The check can't see the
site then. It asks Cloudflare whether the Worker deployed just now serves
everyone and has its `ACCOUNTS_SECRET`, passes if so, and leaves a warning that
names what nobody has looked at. Open the site in a browser after such a run.

### Headers

Every answer tells the browser to take the content type as given, to show the
site in no other site's frame, to send other sites only the site's address as
the referrer, and to come back over HTTPS for a year. The Worker adds these to
what it answers itself (`HEADERS` in `src/worker.js`); `public/_headers` holds
the same for the files Cloudflare serves without it. Change the two together:
a test compares them. To show the viewer in a frame on a site of your own,
take `X-Frame-Options` out and name that site in `frame-ancestors`.

`public/_headers` also has browsers keep the viewer and the shell's scripts for a
year, as their names change with their content. The Worker takes that back for a
file that isn't there: Cloudflare would let browsers remember the absence as long.

### Setting it up, start to finish

1. Cloudflare: add the domain, create the R2 bucket `patina-public`, and
   an API token as above.
2. GitHub: add the two secrets.
3. On your computer: load the showcase into projects on a `patina-server`,
   run `publish-static --out site/ --project ... --tiles --tile-levels 6`,
   and `rclone sync site/ r2:patina-public/`.
4. Run the workflow; then in the Worker's settings add the domain as a
   custom domain, and set the spending limit and the rate limiting rule.

`npm test` in that folder runs the Worker's tests with Node alone. With
`SNAPSHOT_DIR` pointing at a `publish-static` folder they also serve every
path in it and compare the bytes; `PATINA_SNAPSHOT_OUT=DIR cargo test -p
patina-server --test all publish::` writes one.

## Accounts

The Worker can let people sign in and keep projects of their own, on a
`patina-server` behind it. patina.bio does, for the few people on its list. It is off while
`ACCOUNTS_ORIGIN` in `wrangler.jsonc` is empty or the Worker has no
`ACCOUNTS_SECRET`, and the site is then as described above.

| Setting | What |
| --- | --- |
| `ACCOUNTS_ORIGIN` | The server's address. Its `public_url` must be the site's, so that people sign in and come back there |
| `ACCOUNTS_SECRET` | The secret in the server's `proxy_secret_file` (`npx wrangler secret put ACCOUNTS_SECRET`) |
| `ACCOUNTS_PROVIDER` | The id of the server's sign-in provider (default `auth0`) |

The server runs with `trusted_proxy = "worker"`, so it answers the Worker
only ([server.md](server.md#a-server-open-to-the-public)), and with
`--https-proxy`, so its cookie is Secure. `src/accounts.js` sends on these
requests and no others:

- signing in with the provider, and signing out;
- with a session: `/me`, `/home`, `/my-work`, `/terms`, and the person's own projects:
  everything in them can be read, and `CHANGES` lists what can be changed
  (annotations, notes, findings, tags, display, cells). The project list has their
  own first, marked `mine`, then the published ones;
- `POST /projects/{p}/slides/from-catalog` with `{"images": [...]}`, which
  adds slides of the data catalog to a project. The Worker looks up their
  addresses, so no other slide can be added. The outlines published with a
  slide come along (`src/outlines.js`): locked, credited to their maker, and
  thinned if one has more points than the server takes. Adding the slide again
  brings only those that are missing;
- `POST /projects/{p}/scans/from-catalog` and `/scans/remove` with
  `{"dataset": "...", "scans": [...]}` (series ids), which add scans of the
  catalog's patients to a project and take them out. Only those the site
  offers can be added (below);
- `/analysis/detectors`, and `/jobs/{id}` with its `/cancel`, for the cell
  detection they started;
- `/server`, which without a session answers as published, plus
  `sign_in_url`, where the page's button goes. Both ways it says
  `public_site`;
- `/theme/`, for the page that says why a sign-in was refused.

`e2e/accounts/two-people.mjs` signs two people in on a real server behind the
real Worker and has one ask for everything of the other's: every address the
server describes under a project, and each change the site passes on. Run it
after changing what `src/accounts.js` sends on, or who may do what on the
server.

`scripts/gcp-accounts.mjs` sets such a server up on Google Cloud, and brings
it up to date: one copy on Cloud Run that stops when nobody uses it, records in
Firestore, files in a private bucket, secrets in Secret Manager. The server runs
as an account of its own, `NAME-run`, which is given its own secrets, database,
cells job and the folder of people's files, and can read but not change its
program and settings. If the key you set up with may not make that account, the
script prints the commands for the project's owner to run once. It also goes
on when the key may not ask whether the account is there, as in a project with
the IAM API switched off. It says what
it would do and cost until you add `--run`. People's projects are deleted after
90 days unopened, which is checked each time the server starts and hourly while
it runs. With `"detection"` in its settings people can
[find cells](compute.md#a-machine-for-each-run-on-cloud-run), each run on a
machine of its own that is there for about a minute. Who may sign in is in a settings file kept outside the repository; to
change it, edit the file and run the script again.

A visitor gets a **Sign in** button, on the front page and in the app, and on an
open image in its menu. Someone signed in has **My projects** on Home, where they make one. They tick slides in the data catalog,
which remembers the project they came from, or pick *Add to my project* on an
open one. They organise their projects as on any server: names, datasets, tags,
and removing slides, with a trash. Where a slide's patient has scans, the slide
says so, a filter finds such slides, and adding them asks which of the scans to
add too; the project shows them together, patient by patient. Slides are added one by one while they go on
with something else: a card says how far it is, and the project shows them
before they are in. In their own projects they draw and write notes, and save a
slide's annotations as GeoJSON, which QuPath reads. If the server allows it,
**Cells** finds the cells in an area they draw, and says how large it may be and
how many runs are left today. It can also find those of a whole slide, if the
server allows that: it says how much tissue there is and how long it takes, and
starts when they agree. The examples and the
catalog stay to look at only.

Published projects, the catalog and slide images are still answered here,
signed in or not. When the server can't be reached, only a person's own
projects are missing. Adding a slide by its address, uploads, measuring,
workflows, passwords, agents (`/mcp`), the desktop app's sign-in
and waiting for others' notes are not sent on.

## Staging

Web work can be looked at on Cloudflare before patina.bio changes. The
**Staging** workflow (`.github/workflows/staging.yml`) puts up copies of the
site:

- `main`'s copy follows `main`, so it shows what the next deploy would.
- A pull request gets a copy of its own when it has the **`staging`** label:
  add it when somebody wants to try the change. The copy is behind **View
  deployment** on the pull request. Every push renews it; removing the label
  or closing the pull request deletes it. Other pull requests skip all this.

A copy is a [Worker preview](https://developers.cloudflare.com/workers/previews/)
of `patina-staging`, a Worker apart from the live one, at
`NAME-patina-staging.SUBDOMAIN.workers.dev`. Anyone with the address can open
it; search engines are told not to list it. Without accounts (below) it needs no
secrets beyond the live deploy's. The live site changes only when somebody runs **Deploy
view-only site**.

A copy shows the live site's slides, because it reads the same bucket
(`scripts/config.mjs --staging` writes its settings):

| | On a copy |
| --- | --- |
| The bucket | Read only: `src/staging.js` drops every write and delete |
| Tiles not made yet | Asked of patina.bio, which makes them within its monthly limit |
| Books and rate limits | Its own |
| Usage counts, the daily clean-up | None |
| Accounts | None, or `main`'s copy those of a server of its own |

So a copy cannot test a change to the snapshot's format, the tile server or
the clean-up. Nor can it test signing in or saving, unless it has an accounts
server.

Only `main`'s copy can have one, because the server sends people back to one
address after signing in. The live site's server is never used. To set one up,
run `scripts/gcp-accounts.mjs` with `--name patina-accounts-staging` and the
copy's address as `site`, then follow what it prints: the server's address
goes in the GitHub variable `STAGING_ACCOUNTS_ORIGIN`, and its secret in
`main`'s copy alone. To switch accounts off again, delete the variable and run
the workflow.

## Usage counts

Two things count visitors, and neither sets a cookie, keeps an IP address
or gives anyone an id. The site tells visitors what is counted, and what is
kept for people who sign in, at `/privacy/` (`public/privacy/index.html`),
and its terms at `/terms/`; the front page, the quick look and the web viewer
link to them. Change those pages in the same commit as anything counted here,
and as anything [accounts](#accounts) keep, set in the browser or pass to
another company (`test/privacy.test.js` checks the main ones). The words are a draft
that no lawyer has read, and whether a notice is enough, without asking
first, depends on where visitors are: check before relying on it. **If you
deploy this site yourself, rewrite both pages**: they speak for patina.bio.

- **Cloudflare Web Analytics** counts page views, visits, referrers,
  countries and page speed. Turn it on for the zone in the dashboard
  (Analytics & Logs > Web Analytics, automatic setup): Cloudflare then adds
  its beacon to every HTML page the site serves, the front page, `/look/`,
  `/app/` and `/docs/` included, so the pages carry no snippet of their
  own. The site sends no Content-Security-Policy; one added later must
  allow `static.cloudflareinsights.com` (script) and
  `cloudflareinsights.com` (connect).
- **Usage events** count what Web Analytics cannot: which example slides
  are opened, and how. `public/track.js` sends them with `sendBeacon` to
  `POST /api/v1/events`, and the Worker writes one row each to the
  Workers Analytics Engine dataset `patina_usage` (the `EVENTS` binding in
  `wrangler.jsonc`; remove it to count nothing). A row holds the event,
  the project and slide, the page (`front`, `look` or `app`), a detail,
  the visitor's country and `phone` or `desktop`; nothing else from the
  request is kept. Browsers that send Do Not Track or Global Privacy
  Control are not counted, by the pages or the Worker, and robots and
  scripts are skipped.

| Event | When |
| --- | --- |
| `showcase_open` | A gallery card on the front page is opened (detail: `look` on phones, `app` elsewhere) |
| `hero_open` | The front page hero's open button |
| `tour_open` | A guided tour is opened from the front page (detail: `hero` or `section`) |
| `hero_zoom` | The hero slide is zoomed in (once a page) |
| `download` | A download button (detail: `app`; `mac` in older rows) |
| `quicklook_open` | The quick look shows a slide (detail: `first`, or `next` for the arrows) |
| `deep_zoom` | The quick look or the hero is zoomed to half the scanned size or closer (once a slide) |
| `view_pick` | A channel view button in the quick look |
| `full_viewer` | The quick look's "open the full viewer" link |
| `viewer_open` | The web viewer opens a slide (from its `opened` note) |
| `look` | Seconds spent on areas of a slide, from any viewer but the classic one (below) |
| `full_res_tile` | A full-resolution tile is served, to any page (detail: `edge`, `stored` or `rendered` by the tile server) |

### Where people look

`trackLooks` in `public/track.js` looks at the view once a second and adds
up seconds per *area*: the 512 by 512 pixel square, at the zoom on screen,
that the middle of the view is in. Zoom is in halvings of the scanned size
(0 is full resolution), so area `zoom, col, row` starts at slide pixel
`col * 512 * 2^zoom`, and at a level with that downsample it is a tile. A
second counts only when the view has rested, the visitor has moved it
since the slide opened (the opening view is the same for everyone), and
they did something in the last 30 seconds.

The totals go out about once a minute, on changing slide and on leaving,
at most 40 areas at a time and sorted by area, so the order is not sent.
The Worker writes one row per area: the project, slide, page and channels
shown (`blob7`), then zoom, column, row and seconds (`double2` to
`double5`), with no country or device. Rows of one report share a
timestamp, so on a day with one visitor their areas can be told from the
rest: these are counts without names, not proof against every inference.

The shell counts only where its page has the `patina:usage` line that
`scripts/app.sh` adds for this site. A Patina server's pages have none, so
nothing is counted there, nor in the desktop app.

`scripts/usage.sh 30 area` lists the areas looked at longest on each slide.

### Leaving a browser out

Open `https://patina.bio/privacy/#do-not-count` once in a browser, or press
"Turn counting off" on `/privacy/`, and nothing it does is counted from
then on: not by the pages, the Worker or Web Analytics. The choice is in
that browser's `localStorage`, so it takes one visit per browser, private
windows and browsers inside other apps have their own, and Safari may
forget it after a week without a visit. Counts from before stay: nothing
says whose they were.

Browsers driven by a program (`navigator.webdriver`: Playwright, and so our
tests) are left out without being told. A person's own browser that an
agent works in is not, so open the link there.

`scripts/not-counted.js` does it, and `scripts/stamp.mjs` puts that into the
head of every page as the last step of laying out the site. In a browser
left out it adds a Content-Security-Policy that keeps Cloudflare's script
from running, and puts `x-patina-not-counted` on requests to `/api/`, which
the Worker does not count or keep.

### Reading the counts

Analytics Engine keeps rows for three months. To read them, make an API
token with **Account Analytics: Read** and run

```sh
CLOUDFLARE_ACCOUNT_ID=... CLOUDFLARE_API_TOKEN=... deploy/cloudflare/scripts/usage.sh 7 slide
```

for the last 7 days by slide (or by `day`, `page`, `country`, `device`
or `detail`; `area` as above).

`scripts/stats.mjs OUT_DIR` writes both counts as rows, `visits.json` from
Web Analytics without its robots and `events.json` with slides' names, for
a statistics page. `--since DAY` leaves out what came before our own visits
were left out. The files are for the site's owner: don't publish them.

## Not built yet

- A read-only `/mcp` on the Worker (V6, optional).
- Splitting very large detection sets into spatial chunks. Until then all outlines of a slide's cells
  are downloaded at once, so a Xenium run of 700,000 cells is too much for a phone.
