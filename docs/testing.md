# Testing Patina

Three layers, from fastest to most realistic. All run in CI, but not all on
every pull request: see [CI](#ci-quick-checks-full-checks-and-auto-merge).

## 1. Unit tests

`cargo test --workspace`. Viewport maths, the tile cache, prefetching,
display adjustments (including a check that the WGSL shader formula matches
the Rust reference), channel compositing, the automation script parser, and a
round trip through the prototype server and HTTP client.

## 2. UI tests with snapshots

`crates/patina-app/tests/ui.rs` (viewer), `tests/annotations.rs` (drawing
tools, undo, the move tool, GeoJSON round trips) and `tests/projects.rs` (the
project browser, project commands, and annotations and display settings that
survive closing and reopening a project) run the real `ViewerApp` inside
[egui_kittest](https://crates.io/crates/egui_kittest) with a wgpu renderer, so
the slide canvas (a custom wgpu paint callback) is drawn exactly as in the app.

- Widgets are found through AccessKit, the accessibility tree:
  `h.get_by_label("File").click()`, `h.query_by_label("CD8")`.
- Input is real egui events: key presses, pointer drags over several frames.
- Tiles load on worker threads, so tests call `settle()`, which steps frames
  until `ViewerApp::is_settled()` (every visible tile, the overview and the
  label images loaded).
- `snapshot(&mut h, "name")` compares the frame with
  `tests/snapshots/name.png`. The tolerance allows small per-pixel
  differences on up to 0.2% of pixels, because software rasterisers differ a
  little between Mesa versions. A failure writes `name.new.png` and
  `name.diff.png` beside the snapshot; CI uploads them as `snapshot-diffs-*`.
- Accept intended changes with `UPDATE_SNAPSHOTS=1 cargo test -p patina-app
  --test app -- ui::`, then look at the new PNGs before committing them.
- Build harnesses with `.wgpu_setup(common::shared_gpu())`
  (`tests/common/mod.rs`), never `.wgpu()`. Every harness in a test binary
  then renders on one wgpu device made once per process. `.wgpu()` makes a
  device per harness, and with tests on parallel threads that crashed Mesa
  lavapipe (SIGSEGV) and Windows (access violation) at random in CI.
- If the app's tests crash in CI with no Rust panic, the step "Where it
  crashed, if it did" prints what every thread was doing
  (`scripts/crash-report.sh`). Add it to the issue
  ([#1003](https://github.com/jim-bo/patina/issues/1003)).

Snapshots are compared on Linux only, where they were made (Mesa lavapipe).
macOS and Windows run the same interactions and render, but skip the image
comparison. Set `PATINA_SKIP_SNAPSHOTS=1` to skip it on Linux too, for example
on a machine with a different GPU.

### Behaviour files

`tests/behaviour.rs` holds the app to the rules in
[How Patina should behave](design.md). Each file in `tests/behaviour/` is one
expected behaviour, played with a real pointer on the real app:

```toml
rule = "PANE-2"
title = "Clicking a slide that is already showing makes its pane the active one"
issue = 308
start = "compare-both"

[[steps]]
click = "Demo multiplex"
expect = { "compare.active" = 0 }
only = ["compare.active"]
```

- `start`: `multiplex` (one slide open), `compare-one` or `compare-both` (one
  or both panes filled), each in a project with two demo slides. Or `nothing`
  (no project, no slide), or `damaged-slide` (a file whose tiles can't be read).
- `size`: the window's width and height in points, 1280 × 800 unless given.
- Each step does one thing:
  - `click`, `double_click` or `right_click` a control by the name a screen
    reader says. `Compare #2` is the second of that name from the top.
  - `hover` a control, greyed out or not, long enough for its tooltip.
  - `drag` a control `by` some points or onto a `pane`.
  - `click_pane`, `click_slide` or `drag_slide` on the slide itself.
  - `type` text into the field that has the keyboard, as a person would after a click.
  - `key`, such as `Escape`, `Cmd+Z`, `Cmd+Shift+Z` or `Alt+3`; `drop` a file; `wait` some seconds.
  - `run` a command where a pointer can't reach, with `agent = true` to do it
    as an AI agent would, and `refused` where it must be.
- `expect` is what must be so afterwards, by its path in the state: what
  `state.get` returns, plus `place`, `compare`, `slides` (the project's, by name)
  and `open` (the one in the main pane). `see` and
  `not_see` are words on screen.
- `meanwhile = true` looks while the work a step starts is still going, such as
  a cell detection. Otherwise the test waits for it to end.
- `agents_ask = true`, beside `start`, starts with Follow off and someone at the
  window, as the app does.
  A `run` with `agent = true` then goes through the agents' queue, and `told` has
  words of the answer the agent got, or `""` while it must still be waiting.
- `only` lists all that may change. Anything else that does fails the test,
  which is how a click that quietly does more than it says is caught. Use it
  wherever the step has no wider effect.

Where the app doesn't keep to the rule yet, the file says so:

```toml
issue = 327
gap = { step = 2, today = "What the app does instead" }
```

That step must then fail, and earlier ones must not. A gap needs an `issue`.
When the rule is met the test fails until the `gap` is taken out, along with the
one in `design.md`.

`every_control_has_its_own_name_and_place`, in the same file, goes over every
screen but Review and checks CTRL-3 and CTRL-4 for each control there, in a
laptop's window, the smallest one the app allows and a large screen. It lists
what breaks them today, and fails on anything new. It doesn't press the
controls. The `every_menu_...` tests open each menu, look for items past the
window's edge or there twice, and rest on each grey one to read why.
`every_dialog_names_its_controls` looks for controls with no name in six dialogs.

A new file goes in the list in `behaviour.rs`. For a bug, write the file first
and see it fail. A control that can't be found by name breaks CTRL-3: give it a
name rather than a position.

The browser's side is `e2e/shell/behaviour.mjs`, played in headless Chromium
against `patina serve`, at laptop and phone size. Its behaviours name the same
rules, and a `gap` there works the same way. It runs in the full checks. To play
some of them, end the command with a pattern of their titles:

```sh
node e2e/shell/behaviour.mjs target/debug/patina crates/patina-app/dist web-shell/dist "Undo|Esc"
```

`e2e/shell/multiplex-qc.mjs` does the same against `patina-server` for a lab's
[check of the multiplex QC](multiplex-qc.md), from setting it up to the everyday run,
on two made-up slides.

## 3. End to end with `--automation`

The release binary takes scripted commands, either from a file or a local
socket. Input commands inject real pointer and keyboard events, so they go
through the same code as a person using the app.

```sh
patina --automation e2e/viewer.txt           # run a script, then quit
patina --demo --automation-port 7878 &       # or listen on a socket
printf 'zoom 4\nstate\nscreenshot /tmp/a.png\n' | nc 127.0.0.1 7878
```

Each socket command gets one line of JSON back: `{"ok":true,"result":...}` or
`{"ok":false,"error":"..."}`. A failing script step stops the script and
`patina` exits with status 1.

| Command | What it does |
| --- | --- |
| `open PATH-OR-URL`, `demo`, `demo-multiplex` | Open a slide |
| `fit`, `zoom-native`, `zoom F`, `zoom-by F` | Zoom (`zoom F` is F times the fit zoom) |
| `center X Y`, `pan DX DY` | Move to level-0 pixels, or by screen points |
| `adjust B C G` | Brightness, contrast, gamma |
| `channel I on\|off\|toggle` | Show or hide a channel of a multichannel slide |
| `channel-range I MIN MAX` | Set a channel's display range, in the image's own units |
| `channel-color I RRGGBB` | Set a channel's colour (no `#`, which starts a comment) |
| `range auto\|min-max\|full [I]` | Apply a range preset to every channel, or to channel I |
| `hover X Y` | Move the pointer, for the pixel readout |
| `pixel X Y` | Raw values at level-0 pixel X Y, one per channel, as JSON |
| `layer overview\|scale-bar\|slide-panel\|adjust-panel on\|off` | Show or hide a part of the UI |
| `run COMMAND-ID [JSON]` | Run a registered command, such as `view.zoom-in`, with optional JSON arguments: `run objects.add {"rectangle": [0, 0, 500, 300], "class": "Tumor"}`. The reply carries the command's result |
| `capture window` | The whole window as base64 PNG in the JSON reply, as it is now: also while something runs, when `screenshot` would wait for its end |
| `capture [X0 Y0 X1 Y1]` | The canvas as base64 PNG in the JSON reply; with a region, fit it first and restore the view after |
| `key NAME [ctrl\|shift\|alt\|cmd]...` | Press a key, such as `key Plus` or `key O cmd` |
| `click X Y`, `drag X0 Y0 X1 Y1`, `scroll X Y DY` | Pointer input in window points |
| `wait`, `sleep MS` | Wait until everything visible has loaded, or a fixed time |
| `window W H` | Resize the window to W x H points (not with `--headless`, which uses `--size`) |
| `screenshot OUT.png` | Wait, then save the window |
| `state` | The view as JSON: slide, viewport, level, channels (colour, range, visibility), channel statistics, the pixel under the pointer, layers |
| `commands` | Every registered command as JSON: id, label, description, menu, shortcuts, enabled |
| `quit` | Close the app |

This protocol is what the MCP server (`patina --mcp`, see [mcp.md](mcp.md))
runs on: `commands` lists what the registry can do, `run` calls any of it with
arguments, and `state` is the structured read. New features add registry
commands rather than UI-only actions, so agents get them for free. Socket
clients are logged as `agent` in the action log, scripts as `script`.

The project store itself is tested without a window in
`crates/patina-project/tests/store.rs`, including the Phase 3 gate: a
100-slide project with a 100-row CSV is imported, 20 slides are tagged in one
call and filtered by tag plus a numeric key in under 200 ms.

The full checks' `e2e` job starts `patina-server --demo`, runs
[e2e/viewer.txt](https://github.com/jim-bo/patina/blob/main/e2e/viewer.txt) and
[e2e/project.txt](https://github.com/jim-bo/patina/blob/main/e2e/project.txt) (create a project, add slides, import
CSV metadata, filter, annotate, close and reopen) under Xvfb with Mesa's software Vulkan,
and uploads the screenshots as `e2e-screenshots`. The same job prints the
`--bench` pan benchmark; on software rendering those numbers are only a smoke
test. On a multichannel slide `--bench` also times channel toggles and pans
with every channel shown; see the performance gate in
[multiplex.md](multiplex.md#performance-gate).

## Testing in a cloud session

A cloud session (Claude Code on the web, a CI runner) has a few CPU cores,
no GPU and a fresh checkout. Three pieces make it ready to test the app's
layout and function in minutes:

**Set-up.** `bash scripts/dev-setup.sh` installs what is missing (the Rust
toolchain named by `rust-version`, with wasm32, rustfmt and clippy; trunk;
Mesa's software Vulkan and Xvfb; Playwright if Node cannot load it; the
Python packages for the OME fixtures), then builds the app, the server and
the browser bundle without debug info, and makes the synthetic data. It is
idempotent; `--tools` stops after the tools. Used as a cloud environment's
setup script, its result is cached, so new sessions start with warm builds.

**Synthetic data.** `node scripts/make-synthetic-data.mjs` fills a server
data folder in `test-data/synthetic/` with data at the size and mess of
real use, through the server's API: a 100,000 x 70,000 20-channel slide with
about 490,000 cells (ORION scale) and 300 annotations, a 50,000 x 50,000 H&E
slide with 150,000 cells, 60 more slides with long names, tags and
metadata, and 41 projects whose names run from one letter to several lines,
with accents and CJK, over two groups and two users. It takes about ten
seconds and is cached: it runs again only when the plan or the generator
changes. `seed.json` beside it has the logins and ids.

The slides are `patina:synthetic?size=WxH[&channels=N][&tile=T]` URIs,
which the app and server open like files: every pixel is computed, so they
take no disk and need no download. The cells and annotations come from
`SyntheticSource::detections` and `::annotations` (written by
`cargo run -p patina-core --example synthetic_data`), and the cells sit
exactly where the picture draws nuclei.

**On-premise run.** `node e2e/on-premise.mjs` sets up `deploy/on-premise` with
Docker Compose the way a site would: server, worker, a slide in a bucket, a
worker alone, and a backup restored on a network with no way out. A second part
signs people in through a Keycloak that the setup runs, in PHI mode, and then
connects another server to that Keycloak, as one that was already there. A
third keeps the records in PostgreSQL, restarts it, and restores a backup into
another one. Each part takes a minute or two (`--part site`, `patient-data` or
`postgres` for one). They use the published server image unless `--image` names
another; `--server target/release/patina-server` puts your own build in it.

**Public server run.** `node e2e/public-server.mjs` starts the two containers of
`deploy/docker-compose.yml`, with `curl` in the place of `cloudflared`, and
checks that each visitor is counted under their own address. It takes seconds
and needs Docker.

**Layout run.** `node e2e/layout/run.mjs` starts `patina-server` on a copy of
that data with the browser build and walks the key screens at laptop and
phone sizes (`--sizes laptop,wide,tablet,phone`): landing, sign-in, Home,
the project browser, the viewer on both big slides with every side panel
shut and then open, and the HTML shell at `/app/shell/` when the build has
one. On every HTML screen it runs [e2e/layout/lint.mjs](https://github.com/jim-bo/patina/blob/main/e2e/layout/lint.mjs),
which reports sideways scrolling and text that is clipped, off-screen or
drawn over other text as errors, and small tap targets and ellipses as
warnings. The wasm canvas cannot be read that way, so viewer screens are
checked through `window.patina` and a screenshot. Then it runs a few flows
once: open the 490,000-cell slide, hide and show a channel, annotate and
see it saved on the server, the address bar and reload, what a group
member can see, and sign out. `--quick` skips the big slide.

Results go to `e2e-out/layout/`: a PNG per screen and size, `report.md`,
`report.json` and `index.html`, a contact sheet of every screenshot with its
problems. It exits 1 on any layout error or failed flow. With a debug build
(`target/debug`, `trunk build`) the whole run takes about two minutes.
`node e2e/layout/lint.mjs` alone runs the lint's self-test in a second.

The full checks run it on the release build (not yet blocking: see
full.yml). Frame rates and pan timings on software rendering mean little;
measure those on real hardware ([multiplex.md](multiplex.md#performance-gate)).

## Agent reviews

Checks tell whether a feature works as meant. An agent that didn't build it, and
is told only who it is and what it wants, tells whether people can use it and
trust what they see. Do this before calling a feature that people see done.

```sh
node e2e/tryout/ui.mjs NAME phone open https://patina.bio   # then click, pinch, type, look, ...
```

The [guide](https://github.com/jim-bo/patina/blob/main/e2e/tryout/README.md) has
the brief to start from, what to keep out of it, and where the report goes.

## A whole workflow on a real server

A test script that plays every part can't tell whether a workflow works for the
people in it. This does: a real server on the internet for a few hours, an agent
that sets the workflow up and runs it over [MCP](mcp.md) as someone's own agent
would, and a person who does the person's steps on their phone. Do it once a
workflow is offered, and again after a large change to it.

1. **Check that a person can do every one of their steps where they will be.** A
   step that only the Mac app has can't be done on a phone.
2. **Practise on a local server first**, which is free. Start `patina-server`,
   connect with nothing but its address and a login, and go from an empty project
   to the last answer. Fix what stops you.
3. **Choose public slides**, a few of them with known problems, and write down
   beforehand what you expect of each. Never use patient data.
4. **Start the server**: `node scripts/gcp-server.mjs --run --name NAME`
   ([Google Cloud](google-cloud.md)). It costs money until it is removed, so agree
   on a limit with the project's owner first. `--bundle` runs a build of the
   branch, if the test needs something that isn't released.
5. **Drive it over MCP only:** make the project, register the slides, create the
   workflow with the person as its reviewer, run the automatic steps, poll the
   jobs and read the results. Note each time a tool's answer leaves you guessing.
   Try a person's step too: it must be refused. Leave a job alone for a minute
   as well: it has to go on while nobody asks after it.
6. **Walk the person's way in yourself**, at phone size and with their login: sign
   in, open the first item, and stop before you answer.
7. **Hand over** the address and a login of the person's own, privately, with how
   many slides wait and how long the server stays. Don't tell them what to
   answer.
8. **Read their answers over MCP** and compare them with what you expected.
9. **Remove the server**, look that nothing is left, and file each bug.

Report what ran, how long each step took, what it cost, and where the person or
the agent got stuck.

## 4. Pixel comparison with OpenSlide

[scripts/compare-openslide.py](https://github.com/jim-bo/patina/blob/main/scripts/compare-openslide.py) reads the
same regions of every pyramid level through OpenSlide and through Patina (the
`dump_region` example of patina-slide) and reports the mean and 99.9th
percentile difference per level, so a decoder or pyramid bug shows up as a
number rather than a squint at two screenshots:

    pip install openslide-python openslide-bin
    cargo build --release -p patina-slide --example dump_region
    python3 scripts/compare-openslide.py                # every corpus slide OpenSlide reads
    python3 scripts/compare-openslide.py SLIDE ...      # or given slides

The weekly workflow's `openslide-parity` job runs it on the extended corpus
and puts the table in the job summary. Multichannel slides are skipped:
OpenSlide reads them as RGB.

## CI: quick checks, full checks and auto-merge

**Every pull request and every push to main** runs
[ci.yml](https://github.com/jim-bo/patina/blob/main/.github/workflows/ci.yml), Linux only, no GPU and no release
build: fmt and clippy over the whole workspace, dependency licences, the
wasm32 check, the web shell, the view-only Worker, and the tests of every
crate except patina-app (its tests are mostly UI/GPU, and building it for
tests is the slowest compile in the workspace; clippy still compiles it).
Registration's tests need as much computing as all the other crates'
together, so they have a machine of their own. The last job,
**`checks passed`**, is the one check required on main and the one
auto-merge waits for. The tests run with
[cargo-nextest](https://nexte.st), all crates side by side and each test in
its own process; `cargo test` runs the same tests, more slowly. Orthanc,
Slurm, MongoDB and PostgreSQL, which a few tests need, are installed while the tests
compile (`scripts/ci-test-services.sh`). `scripts/slurm-test-cluster.sh` sets up Slurm alone;
with `PATINA_TEST_SLURM=1`, `--test launchers` and `--test clusters` (over SSH) use it. To run the tests of the records on a
MongoDB of your own, which has to be a replica set, or on a PostgreSQL:

```sh
PATINA_TEST_MONGODB='mongodb://127.0.0.1:27017/?replicaSet=rs0' \
  cargo test -p patina-server --features firestore --test all records::
PATINA_TEST_POSTGRES='postgres://postgres:test@127.0.0.1:5432/postgres?sslmode=disable' \
  cargo test -p patina-server --features postgres --test all records::
```

`scripts/gcp-firestore-test.mjs` runs the same tests on Firestore and Cloud
Storage themselves. That costs money, so it only says what it would do until
you add `--run`.

`scripts/gcp-server-trial.mjs` does the same for a whole server: it starts one
on Cloud Run, lets made-up people use it with public slides, replaces it with
an empty copy and checks that nothing is lost. With `--url` it uses a server
that already runs, such as one on your own machine.

`scripts/gcp-accounts.mjs` and `scripts/gcp-server.mjs` are not tests: what they
set up stays until it is removed, and costs money ([accounts](view-only.md#accounts),
[a server on Google Cloud](google-cloud.md)).

**No private key may reach the repository**, which is public. A hook refuses
a push whose commits hold one, as text or in base64, and the `no private
keys` check looks again on every pull request. `scripts/dev-setup.sh` turns
the hook on; without it, run `git config core.hooksPath .githooks` once per
checkout. If the check on GitHub finds a key, it is already public: revoke
it, because deleting it is not enough.

    node scripts/check-secrets.mjs          # look through the files now

**A pull request runs only the checks its files can affect**; main runs all
of them. `scripts/test-plan.mjs` picks: a crate's tests run when the change
touches that crate or one it is built on, as `cargo metadata` reports them.
Files outside the crates follow the rules at the top of the script, and a
file no rule knows runs everything. So does any change to `Cargo.lock`, the
root `Cargo.toml` or `.github/`. The run's page on GitHub shows what was
picked and because of which file. To see it before pushing:

    node scripts/test-plan.mjs              # this branch against origin/main
    node --test scripts/test-plan.test.mjs  # the script's own tests

When a crate starts reading a file outside its folder, the script's tests
fail until that file has a rule that runs the crate's tests. They find
files named by a relative path in the Rust code (`include_str!`,
`CARGO_MANIFEST_DIR`), not paths put together some other way.

A pull request that changes `crates/patina-app`, `crates/patina-core`,
`crates/patina-types` or `crates/patina-api` also gets the **app tests** job: all of patina-app's
tests on Linux, with Mesa's software Vulkan. Other pull requests skip it.
Most test files compile into one program (`tests/app.rs`, alongside a few
process-isolated binaries in `Cargo.toml`), and four machines share the
modules and standalone binaries by the seconds each took before, in
`.github/app-test-times.json`. A new file listed in `tests/app.rs` needs nothing else added: it runs, and
counts as an average file until its time is entered in
`.github/app-test-times.json` by hand (measured with
`cargo test --profile ci -p patina-app --test app -- <file>::`).
Run one file's tests locally with `cargo test -p patina-app --test app analysis::`.
It is part of `checks passed`, so a failing app test blocks the merge.

A picture in these tests must not depend on how fast the machine is. The
test clock moves a quarter of a second with every step, and a slower
machine takes more steps to settle, so anything shown for a few seconds (a
message, the status bar's "Saved", an agent's "looking here" box) is in the
picture on one machine and gone on another. Step past it before the picture
(`h.run_steps(20)` is five seconds), and set `StartOptions::user` when a
picture shows who did something.

**Faster machines, by date.** While the repository variable
`NAMESPACE_UNTIL` (Settings > Secrets and variables > Actions > Variables)
holds a date such as `2027-01-20`, a pull request's core and app tests run on
[Namespace](https://namespace.so)'s machines up to and including that day.
Delete the variable to go back to GitHub's at once. Main, the full checks,
deploys and everything with a secret always stay on GitHub.
`scripts/runners.mjs` holds the machines' sizes. Each keeps its compiled
`target/` on a disk of its own, and `scripts/source-times.sh` lets cargo reuse
Patina's own crates from it. A job may still get an empty disk, or
one whose build an older Rust made; it then starts from main's saved build, as
on GitHub. Namespace bills by the minute, and on its
smallest plan a second pull request at the same moment waits for the first.

**The full checks**, [full.yml](https://github.com/jim-bo/patina/blob/main/.github/workflows/full.yml), run every
quick check for everything, whatever changed, and add the slow ones: all
tests on macOS, single sign-on against Keycloak, the core corpus,
real-window screenshots, the end-to-end run (release app under Xvfb, browser
build in Chromium) and the layout check at laptop, tablet and phone sizes.
Each is split over machines where it was slow; the macOS shares come from
`node scripts/test-plan.mjs --mac`. The layout check reports without
blocking: its findings are on the run's page. The
extended corpus, OpenSlide parity and the tile benchmarks are in
[weekly.yml](https://github.com/jim-bo/patina/blob/main/.github/workflows/weekly.yml), which also runs weekly
and checks that Patina still builds with the minimum Rust (`rust-version` in `Cargo.toml`).
They run:

- on a staging or release tag: `git tag staging-2026-12-14 && git push origin staging-2026-12-14`,
  or a release candidate `v0.2.0-rc.1` (which release.yml also builds);
- by hand: `gh workflow run full.yml --ref <branch>` (or Actions > Full
  checks > Run workflow), and the same for `weekly.yml`;
- on a pull request with the **`full-ci`** label (full.yml only), **only
  when the owner asks for full checks on that PR**. Do not add the label on
  your own judgement, even for UI or rendering changes.

**The catalog health check**,
[catalog.yml](https://github.com/jim-bo/patina/blob/main/.github/workflows/catalog.yml),
runs every night and by hand (`gh workflow run catalog.yml`): it checks that
every public dataset in `catalog/` is still reachable and unchanged
([catalog.md](reference/catalog.md#keeping-the-catalog-healthy)). A red run
means a publisher moved or removed something, not that a PR broke.

full.yml has no schedule. Which tags count as staging or release
candidates is not settled yet; the triggers above are placeholders.

Run the UI snapshot tests locally with `cargo test -p patina-app`.

**Auto-merge.** Once the owner has said a PR may merge, turn on auto-merge
and GitHub merges it when `checks passed` succeeds:

    gh pr merge <number> --auto --squash

(Over the REST API only: `gh api -X PUT repos/jim-bo/patina/pulls/<number>/ccr/auto_merge -f merge_method=squash`.)
It needs the repository setting "Allow auto-merge" and a branch rule on main
that requires the `checks passed` status check.

**Test slides.** [slides.yml](https://github.com/jim-bo/patina/blob/main/.github/workflows/slides.yml)
keeps the core corpus as an artifact of its run on main, and
[.github/actions/corpus](https://github.com/jim-bo/patina/blob/main/.github/actions/corpus/action.yml)
reads it where it is needed. It is not in the Actions cache, which the builds
fill and which then drops whatever was read longest ago. The workflow runs
daily, downloads only what is missing, and saves the slides again when there is
a new one or the copy is 30 days old (GitHub keeps it for 90). When a slide site
is down and a slide is not saved, the run shows a warning ("slides not tested,
their site is down") and checks the rest; a slide that is gone or has changed
still fails. The slides are never committed. Anyone signed in to GitHub can
download the artifact; all of them are public files that may be passed on.

**Build cache.** Only runs on main save rust-cache caches, and only for
ci.yml's three Rust jobs, the site's deploy and the full checks. The last come
from [full-cache.yml](https://github.com/jim-bo/patina/blob/main/.github/workflows/full-cache.yml),
which compiles the dependencies on main when a manifest changes; full and
weekly runs themselves save none. The repository
has 10 GB of Actions cache, and when every job saved one they evicted each
other and PRs built from cold (about 14 min instead of 2). After each CI
run on main, [cache-tidy.yml](https://github.com/jim-bo/patina/blob/main/.github/workflows/cache-tidy.yml)
deletes the build caches a newer one has replaced.


**The benchmarks**, [benchmarks.yml](https://github.com/jim-bo/patina/blob/main/.github/workflows/benchmarks.yml), score
registration and slide QC against known answers, by hand only (Actions >
Benchmarks > Run workflow). Several machines each fetch, make and score a
share, and the last job puts the scores on the run's page. See
`e2e/registration-benchmark` and `e2e/qc-benchmark`. A third one, for multiplex
slides, is run on your own machine: `e2e/mxif-qc-benchmark`.

## 5. The documentation site

`docs/` is also a book: `mdbook build` (mdBook 0.5) writes it to
`target/book/`, and the Docs workflow fails on a build warning or a broken
link between pages (`lychee --offline`). A page added to `docs/` must be
listed in `docs/SUMMARY.md` to appear in the book. Link to
files outside `docs/` with their GitHub address, since the book has only
`docs/`.
