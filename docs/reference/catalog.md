# Public datasets: catalog, lock files and streaming

Built in Phase 13a and 13b (first part). The design and the inventory of
public sources are in [public-datasets.md](public-datasets.md).

Patina never hosts or re-serves data. It reads public datasets from the
buckets their publishers keep, streams slides from there with range
requests, and keeps only a size-capped block cache on the person's own
computer.

## In the app

**File > Public datasets…** lists the catalog. Choose a dataset, press
**Resolve** to list its source (the lock file is saved in the config folder
under `catalog-locks/`), filter the slides, and press **Open** on one. The
slide streams from the source and joins the slide library like any slide
opened from disk, so its annotations and display settings are kept.

The same works from the command line and for agents:

```sh
patina s3://camelyon-dataset/CAMELYON16/images/normal_001.tif   # stream one slide
patina catalog list
patina catalog show orion-crc
patina catalog resolve camelyon16                     # writes camelyon16@2016.1.lock.tsv
patina catalog resolve camelyon16 --against catalog/locks/camelyon16@2016.1.lock.tsv
patina catalog fetch camelyon16@2016.1.lock.tsv annotations/tumor_001.xml --to data/
```

| Command | What it does |
| --- | --- |
| `catalog.browse` | Show the window (optionally on one dataset) |
| `catalog.list` | Datasets: id, title, licence, terms, slides, size, source |
| `catalog.show` | One dataset, with its file rules and last resolve |
| `catalog.resolve` | List the source, save the lock file, report drift since the last one |
| `catalog.slides` | Slides of a resolved dataset, with a filter |
| `catalog.open` | Stream a slide (`id` and `slide`, or `url`) |
| `catalog.add-to-project` | Add a resolved dataset's slides (all, a `filter`, or named `slides`) to the open project, streamed, with catalog info and a dataset per label |

Resolving only reads the source's listing, so it is safe for agents.

`catalog.add-to-project` (the window's **Add all to project** button) records
what the lock says about each slide on its entry in the project, never in the
image file: key-values `Catalog` (id and version), `Case`, `Label`, `Stain`,
`Licence` and `Source file`, under the metadata source `catalog:<id>`. With
`group` on (the default) each slide also goes into a dataset named after its
label (`normal` becomes **Normal**), reusing a dataset of that name if the
project has one. Download-only slides are skipped and listed. Adding again is
safe: the same URL is the same slide.

Importing a whole dataset as a project with cases (patients) still waits for
the bulk import pipeline (Phase 12a).

## Catalog entries (schema 1)

One TOML file per dataset in [`catalog/`](../../catalog), compiled into the
app. A group can keep its own entries (for example its hospital bucket) in
`<config>/catalog/` or a folder named by `PATINA_CATALOG` or
`patina catalog --catalog DIR`; an entry with the same id replaces the
built-in one.

```toml
schema = 1                      # this format's version; others are refused
id = "camelyon16"               # lower case, digits and -
version = "2016.1"              # the dataset's release, or the date pinned
title = "CAMELYON16: lymph node metastases in breast cancer"
homepage = "https://camelyon16.grand-challenge.org"
citation = "doi:10.1001/jama.2017.14585"
licence = "CC0-1.0"             # SPDX, or NOASSERTION when the publisher states none
licence_note = ""               # what the licence field cannot say
terms = "none"                  # none | accept-on-source | login | request | controlled
modalities = ["brightfield"]
stains = ["H&E"]
slides = 399                    # from the last resolve, for the list
size_bytes = 762_000_000_000
description = "…"

[source]
adapter = "s3"                  # schema 1 resolves s3; the rest are later steps
bucket = "camelyon-dataset"
region = "us-east-1"
prefix = "CAMELYON16/"
anonymous = true                # sources that need sign-in are refused for now
checksums = { file = "checksums.md5", kind = "md5" }   # md5sum/sha256sum list, relative to prefix

[[files]]                       # first matching rule wins; unmatched files are left out
match = "images/{label:normal|tumor|test}_{n:\\d+}.tif"
role = "slide"                  # slide | annotation | mask | sidecar | other
case = "{label}_{n}"
slide = "{label}_{n}"
dataset = "{label}"
stain = "H&E"
action = ""                     # stream | download; default streams TIFF-based slides
```

In `match`, `{name}` matches one path part and `{name:regex}` matches the
regex; the names fill `case`, `slide`, `dataset` and `stain`, along with
`{path}`, `{file}` and `{stem}`. Unknown fields are errors, so a typo is
caught when the entry is read.

This is a narrower, checked version of the entry sketched in the design
(which had `[layout]`, `[[sidecar]]` and `[[annotations]]` tables): those
become rules with a role. Sidecar joins, annotation class maps, `same_as`
links and query adapters (IDC, GDC, Zenodo, Hugging Face) arrive with 13c
and 13d and will bump the schema when they do.

## Lock files

`patina catalog resolve` writes `<id>@<version>.lock.tsv`:

```text
# patina-lock 1
# catalog camelyon16 2016.1
# source s3://camelyon-dataset/CAMELYON16/
# resolved 2026-12-13T03:08:03Z
# checksums md5 from checksums.md5 for 959 of 1358 files; S3 ETags otherwise (etag: = multipart, size check only)
key  url  size  checksum  case  slide  role  dataset  stain  licence  action
```

- `key` is the path under the prefix; `url` is the `s3://` address.
- `checksum` is `md5:` or `sha256:` from the publisher's list, else `md5:`
  from a single-part S3 ETag, else `etag:` (a multipart ETag, which is not a
  content hash: such files are checked by size only).
- `--against OLD` reports files added, removed and changed (size or
  checksum) and exits non-zero when there are any.
- Locks for small datasets are committed under
  [`catalog/locks/`](../../catalog/locks) (decision 6), and a unit test checks
  they still follow their entry's rules.

`patina catalog fetch` downloads a file of a lock into `<name>.part`,
resuming a partial download with a range request, checks the size first (so
a truncated transfer is caught before hashing), then the checksum, and only
then renames it into place.

## Streaming

`patina_slide::open` streams any `s3://`, `gs://` or S3/GCS `https://`
address. Under the readers sits a `ByteSource` (`len`, `read_at`): a local
file, or an `HttpSource` that

- rounds reads out to 256 KiB blocks and fetches the missing neighbouring
  blocks in one range request (range coalescing, up to 16 MiB);
- makes threads that need the same block wait for one fetch;
- keeps 64 MiB of blocks per slide in memory and every block on disk in
  the system cache folder (`~/Library/Caches/Patina/stream` on macOS,
  `$XDG_CACHE_HOME/patina/stream` on Linux), keyed by URL, size and ETag,
  capped at 20 GB (`PATINA_STREAM_CACHE_GB`), least recently used first;
  `PATINA_STREAM_CACHE=DIR` moves it and `PATINA_STREAM_CACHE=off` turns it
  off;
- sends `If-Match` with the ETag seen at open, so a file replaced at the
  source mid-session fails instead of mixing old and new bytes;
- refuses servers that answer a range request with the whole file.

Streamed slides are read with Patina's own TIFF reader (wsi-rs opens by
path only): OME-TIFF as before, and now plain pyramidal TIFF too (main-chain
levels, padded to whole tiles as ASAP writes them; untiled IFDs become
thumbnail, label and macro images). That covers CAMELYON, Orion and other
OME-TIFF, and JPEG SVS. JPEG 2000 SVS, NDPI, MRXS, DICOM and OME-Zarr do not
stream yet: download them.

### Measured (2026-12-13, from the cloud container)

`cargo run --release -p patina-slide --example stream-probe -- URL [--compare FILE]`,
cold cache:

| Slide | Open | 36 full-resolution tiles | Fetched |
| --- | --- | --- | --- |
| CAMELYON16 `normal_001.tif` (1.26 GB, 97,792 × 221,184) | 2.7 s | 1.0 s, 22 requests | 7.0 MB (0.56%) |
| Orion CRC01 H&E (1.03 GB) | 1.8 s | 0.8 s, 16 requests | 4.8 MB (0.47%) |
| Orion CRC01 19-channel IF (112.8 GB) | 4.5 s | 21 s, every channel, 220 requests | 220 MB (0.20%) |

A warm cache opens the same slide in 0.2 s with no requests. In the app,
`catalog.open` on CAMELYON16 `normal_108` showed its first screen of tiles
in 1.0 s. Streamed tiles of `normal_108` match a downloaded copy read by
wsi-rs to within JPEG decoder rounding (largest difference 4 to 5 of 255,
mean 0.1 to 0.2) on every level both readers store; the two smallest
overview levels differ because wsi-rs builds them another way.

### Tests

- `crates/patina-slide/src/stream.rs`: coalescing, the disk cache and its
  cap, one fetch shared by threads.
- `crates/patina-slide/tests/stream.rs`: a local range server on 127.0.0.1
  serves a pyramidal TIFF written by the test; the streamed slide must read
  the same pixels as the file. Offline, so it runs in CI.
- `crates/patina-catalog`: entries, patterns, S3 listing pages, lock round
  trips and drift, size-then-checksum, the committed locks.
- `crates/patina-app/tests/catalog.rs`: the commands and the window offline;
  with `PATINA_NETWORK_TESTS=1` it resolves CAMELYON16 and streams a slide.

## Not built yet

- **The test corpus on the catalog.** `test-corpus/corpus.toml` still uses
  `scripts/fetch-corpus.py`. Moving it needs an `https` file-list adapter,
  zip unpacking, OME-Zarr folders copied over HTTP, generated files and the
  `expect` field, which is more than this step; it fits with 13c's adapters.
  The size-then-checksum rule it needs (the BIF and LuCa truncations) is in
  `patina catalog fetch` already.
- **Other adapters**: GCS listing, plain HTTPS lists, Zenodo, IDC, GDC,
  Hugging Face (13c). `gs://` slides already stream; only listing is missing.
- **Streaming other formats**: DICOM WSI (IDC), OME-Zarr over HTTP, NDPI and
  JPEG 2000 SVS.
- **Quick fingerprint and pin**: the bulk import fingerprint by two range
  reads and "keep this slide offline" both come with Phase 12a.
- **Pixel size from the catalog**: CAMELYON16 TIFFs carry none, so measured
  lengths show in pixels; an entry-level `mpp` override would fix it.
- **The browser build** does not stream public slides (no CORS on S3).
