# Overnight feature test

The scripts behind the 2026-12-18 overnight test pass: every feature area
driven end to end on public data, record only. Findings N1 to N55 are in the
Claude Doc "Patina overnight test findings"; each script below says which
findings it reproduces. Re-run it after fixes to see what changed.

Everything runs against isolated folders under `test-data/overnight/`
(git-ignored; set `OUT` to use another): `PATINA_CONFIG_DIR` and
`PATINA_DATA_DIR` point there, the test server uses its own data folder and
port 7290, so your own slide library, settings, tokens and the server on
127.0.0.1:7272 are never touched.

## Where to run it

- The app needs a GPU and a window: run `app.sh`, `desktop-mcp.sh`,
  `e2e-bench.sh` and `cargo test` in a normal terminal (or the Claude app's
  Terminal panel). Inside Claude Code's command sandbox there is no GPU
  (`No adapter found`).
- Network steps (`setup.sh`, `cli.sh`, catalog streaming) also need a normal
  terminal: the sandbox's filtering proxy breaks TLS for patina
  (`invalid peer certificate`) and makes `fetch-corpus.py` report sha256
  mismatches.
- `drive.py` and `mcp.py` only talk to localhost and run anywhere.

## 1. Data (about 6 GB, once)

    zsh e2e/overnight/setup.sh
    BIG_ZARR=1 zsh e2e/overnight/setup.sh   # also the 48 GB synthetic 50-channel Zarr

| Data | Source | Used by |
| --- | --- | --- |
| OpenSlide test slides (SVS, JP2K SVS, NDPI, MRXS, TIFF, VMS, DICOM, SCN, VSI, Philips, ZVI) | `scripts/fetch-corpus.py`, core + extended + part of large | viewer, PHI, projects |
| OME-TIFF Leica-1, Leica-2 | same | viewer, PHI |
| MCMICRO CyCIF exemplar-001 cycles 6-8, exemplar-002 cycle 1 | same | multiplex, server, figures |
| Orion CRC01 H&E / IF pairs with ground-truth warps | `scripts/make-registration-pairs.py` | compare, `tre.py` |
| Two TCGA-CHOL frozen slides, CAMELYON16 test_001 | `patina catalog fetch` | viewer, PHI, bulk import |
| OCR models (12 MB) | `patina phi models` | PHI label/macro text |
| Bulk folder: links, a broken file, a truncated SVS, a subfolder | made by `setup.sh` | t05 (N18-N21) |

## 2. Automated tests

    cargo test --workspace --no-fail-fast > test-data/overnight/logs/cargo-test.log 2>&1

On a machine with StarDist installed, `he_tumour` and `mif_immunoprofile`
fail (N8): they read the real model folder and expect no StarDist.

## 3. Command line

    zsh e2e/overnight/cli.sh       # catalog + PHI (N1-N7, bug 38)

## 4. The desktop app, area by area

Start the app, then feed each script to it from a second terminal:

    zsh e2e/overnight/app.sh
    python3 e2e/overnight/drive.py e2e/overnight/t01-viewer.txt

Run the `t*.txt` scripts **in order, on a fresh `test-data/overnight/config`**:
later scripts use slide ids (`"18"`, `"21"`, `"22"`) that t01 and t05 create
in that order. Screenshots go to `test-data/overnight/shots/`.

| Script | Area | Checks |
| --- | --- | --- |
| `t01-viewer.txt` | Open every format, zoom, pan, adjust, pixel readout, bad files | N9 (VSI), N10, bugs 3, 7, 25 |
| `t02-multiplex.txt` | CyCIF channels, lens, gating errors, demo multiplex, 50-channel Zarr | N16, N17 |
| `t03-mx2.txt` | Detect, measure, gates, phenotypes, positivity export, stats, UMAP, density | N11, N12, N14, N15 |
| `t04-annot.txt` | Drawing tools by mouse, wand, full image, GeoJSON export/import | see note below |
| `t05-project.txt` | Project, CSV import, datasets, tags, filter, export, reopen, folder import | N13, N18, N19, N22 |
| `t06-analysis.txt`, `t07-analysis2.txt` | Threshold detection, classify, export round trip, cancel, QC, pixel classifier | N23, N24 |
| `t08-review.txt` | PHI sheet, phi.set, work.list vs review mode | N26, N28, N29 |
| `t09-compare.txt` | Compare 1x2, similarity and non-rigid registration, export | N31, N32 |
| `t10-catalog.txt` | Resolve, search, plan, add CAMELYON16 to a project, stream, contour layer | N34-N36 |
| `t30-recheck.txt` | The main P1s in one go, for re-checking a new build | N11-N13, N26, N27, N29, N31, N9 |

Bulk import with cases (N20, N21) is one `project.register-slides` call over
`test-data/overnight/bulk/`; see the command in the findings doc or:

    B=$PWD/test-data/overnight/bulk
    printf 'run project.register-slides {"slides":[{"path":"%s/CMU-1.svs","case":"C1"},{"path":"%s/OS-2.ndpi","case":"C2"},{"path":"%s/Leica-2.ome.tiff","case":"C2"},{"path":"%s/broken.svs","case":"C3"},{"path":"%s/truncated.svs","case":"C3"},{"path":"%s/sub/JP2K-33003-1.svs","case":"C4"},{"path":"%s/nope.svs","case":"C5"}],"dataset":"Bulk","tags":["needs-review"]}\n' $B $B $B $B $B $B $B | python3 e2e/overnight/drive.py -

**Steps done by hand.** Answering and signing off a PHI sheet is a person's
step: agents and scripts are refused. In the run it was done with `click X Y`
lines (window points) on the sheet after `run work.enter`, scrolling with
`scroll 900 600 -400`; the positions depend on the window size, so take a
`screenshot` first. After sign-off, `run review.make-copy {"slide":"18"}`
reproduces N27. Mouse drawing in `t04` also depends on where the canvas is:
check `state`'s `canvas` rectangle first, since leftover panels can shrink
it (N14).

To check registration against the ground truth after `t09`:

    python3 e2e/overnight/tre.py test-data/overnight/reg.json \
        test-data/registration/orion-crc01-tile/landmarks.csv

### Starting view when a slide opens

What a person sees first, checked at four window sizes (1280x800,
1024x768, 1600x1000 and a tall narrow window) in both the desktop app and
the browser:

- both side panels start collapsed to their slim rails, each with a button
  that opens it again, so the canvas has almost the whole window;
- the whole slide is on screen, fitted along its limiting side and centred
  in the canvas that is actually visible;
- the overview map sits inside the canvas, in its corner, and stays small;
- resizing the window before touching the view fits the slide again, and a
  view the person zoomed or panned is left alone.

With `app.sh` running (any slides as arguments, else the demo plus CMU-1 and
OS-2 from the corpus):

    python3 e2e/overnight/start_view.py

For the browser (starts its own throwaway server; needs `trunk build` first):

    node e2e/overnight/start-view-web.mjs target/release/patina crates/patina-app/dist

Screenshots go to `test-data/overnight/shots/start-view-*.png`; look at them
as well as the pass/fail lines.

## 5. Server, browser and the two MCPs

    zsh e2e/overnight/server.sh                       # terminal 1: build web, start server on 7290
    zsh e2e/overnight/server-mcp.sh                   # terminal 2: N37-N42, N50
    zsh e2e/overnight/figures-relay.sh <project id>   # figures and viewer relay: N51-N53
    zsh e2e/overnight/desktop-mcp.sh                  # patina-desktop over HTTP, headless: N47-N49

For the browser checks (N43-N46, N54, N55) open the sign-in link
`server.sh` prints, open the "Server overnight" project, and drive the page
with `window.patina.run(command, args)` from the browser console. The relay
part of `figures-relay.sh` needs Settings > Agents > "Let AI agents drive
this tab" ticked in that tab (off by default).

The desktop app only joins the server on 127.0.0.1:7272 by itself, so
review mode against a server, reader studies and the desktop relay were not
covered; they need a desktop signed in to the test server.

## 6. Repository end to end and benchmarks

    zsh e2e/overnight/e2e-bench.sh   # e2e/*.txt, headless input (bug 8), --bench

## Files

| File | What |
| --- | --- |
| `setup.sh` | Fetches the data and lays out the bulk and server folders |
| `drive.py` | Sends automation lines to `--automation-port`, prints replies |
| `mcp.py` | Minimal MCP-over-HTTP client for both servers |
| `tre.py` | Registration error against ground-truth landmarks |
| `start_view.py`, `start-view-web.mjs` | The starting view on slide open, desktop and browser |
| `app.sh`, `server.sh` | Start the isolated app and server |
| `cli.sh`, `server-mcp.sh`, `figures-relay.sh`, `desktop-mcp.sh`, `e2e-bench.sh` | Area runs, each logging to `test-data/overnight/logs/` |
| `t*.txt` | Automation scripts for the desktop app |
| `meta.csv` | CSV metadata for t05, with one row that matches no slide |

The test server gets a non-admin account, `reader1`, with the password
`overnight-reader-1`: a throwaway for the isolated server only.
