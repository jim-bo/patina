# Patina in the browser

The browser version is the same egui viewer as the desktop app, compiled to
WebAssembly and served by a Patina server. It opens the server's projects in
the same project browser and viewer, with the same tools, the same greyed-out
controls and reasons, and the same command registry. Every slide comes from
the server: a browser cannot read files on your computer.

```sh
# Build it once (needs the wasm32 target and trunk).
rustup target add wasm32-unknown-unknown
cargo install trunk --locked           # or download a release binary
cd crates/patina-app && trunk build --release && cd ../..

# Serve it. patina serve prints a one-time link that signs the browser in.
patina serve --web crates/patina-app/dist
#   Open Patina in a browser: http://127.0.0.1:7272/app/#sign-in=...

# A shared server serves it the same way; people sign in on its sign-in page.
patina-server --data /srv/patina --web /opt/patina/web --tls-cert cert.pem --tls-key key.pem ...
```

The viewer is at `/app/`. An HTML shell around it is at `/app/shell/`
(see below). The server's own pages are around it: a landing
page at `/` and a sign-in page at `/sign-in`, which a deployer brands from
`server.toml` and a theme folder ([site.md](site.md)). A link from before
the viewer moved (`/#sign-in=...`) is forwarded to `/app/`.

Without `--web`, the server looks for `PATINA_WEB_DIR`, then a `web/` folder
next to its own binary; `--no-web` turns the browser version off. During
development `trunk serve` is not needed: rebuild with `trunk build` and
reload.

## The HTML shell (`/app/`)

Patina is moving the browser version's outer UI to HTML: sign-in, the
terms of use, Home, the project pages, the toolbar and the side panels are
a Svelte app in `web-shell/`, and the slide canvas stays the Rust viewer.
These pages need no WebAssembly, so they show at once; the viewer
downloads in the background from the first page, starts on the first slide
and keeps running while you browse.

A rail on the left goes between Home, Projects, Viewer, Work and Help (and
Catalog on a site that has one), as in the Mac app; on a phone it is a bar
along the bottom. Each place comes back as you left it: Projects at the
open project, and Viewer at the same slide and view. **Work** lists the
notes that mention you and the cases handed to you, and opens their slides. A check that a workflow asks for, such
as [slide QC](workflows.md#slide-qc)'s accept, rescan or exclude, is answered there,
under **Review**; PHI decision sheets are signed off in the Mac app. On a slide that
is marked for patient information (PHI), **Look**, **Review** and **Find anything**
say what kind of thing the check found, never the value, and that it is
decided there.

People who may change a project organise it on its page, as in the Mac app:
its name, description and group; datasets and tags, which also choose what
is shown; and, for the slides they tick, putting them in a dataset, tagging,
renaming and removing them. What is removed goes to the project's **Trash**,
to put back. Undo and Redo (Ctrl+Z or ⌘Z) take back every one of these
changes for as long as the page is open; only deleting the whole project
asks first. **Share** on the same page shows who can open the project, shares
it with people and groups, answers requests for access and copies the link; over
a slide it is in the account menu, and its link leads to the exact view
([Sharing one project](server.md#sharing-one-project)). Its **Summary** and
**Patients** tabs count, filter and list its patients once it has a table about
them ([Patient and sample data](reference/clinical.md#on-screen)), and **Patients in
all projects** under **Projects** does it for every project you may see. New projects are made under **Projects**, in the group you
choose if you are in several. Adding slides from files, and changing a
slide's case, values or pixel size, is done in the Mac app.

The shell signs in on its own page, with the methods the server offers
(`GET /api/v1/server`): its single sign-on providers, a password, and "Try
it as a guest" where `[guests]` is on (`POST /api/v1/auth/session` with
`"guest": true` sets the session cookie). A server with terms of use asks
for them next, once per version. The account menu at the top right signs
out.

In the viewer the slide fills the window and everything else floats on
it. Five task tabs sit at the top: **Look** (the annotations, the cells by
class, and the channels or colour), **Annotate** (the drawing tools under
the tabs, the class new shapes get, and what has been drawn), **Cells**
(the cells by class, marker gating with histograms and phenotypes, a plot
of two measurements to pick cells from, the measurement table, classifying
by one measurement, and finding cells with a detector), **Compare** (a
second slide beside or above this one, moving together or on its own, each
with its own channels or colour, and a lens that shows either slide over the
other) and
**Review** (what a workflow asks about the slide, stepping through the annotations, and deciding the slide when
a slide review is running). The task's contents are in one card on the
left; the selected annotation's name, class, size and the cells inside it
float on the right. Beside that count stands what it leaves out or was warned
of: that cells were looked for in only part of the outline, and any
[caution](analysis.md) of the run that found them. **In view** finds cells in
the part of the slide that no card covers. The project's slides run along the bottom, the
overview and zoom sit bottom right, and **Find anything** (Ctrl+K or ⌘K)
at the top right searches slides, annotations and every command that works
here; what needs the Mac app is grey and says so. **Undo** and **Redo** are
beside it in every task, and say what they will undo. The canvas
is told which edges the cards cover (`view.insets`), so fitting and going
to an annotation centre in the part you can see.

On a phone, upright or held sideways, the slide gets the screen: the five tasks are along the bottom,
each opening a sheet over the lower part of the slide; tap the task again
to close it. The other places are in the menu under the slide's name, and
Undo and Redo show below the top buttons once there is something to undo.
The canvas runs in shell mode (`<canvas data-shell="html">`),
drawing the slide and nothing else, and every button runs a registry
command through `window.patina`. `/app/` is the shell wherever the build
has one (`scripts/build-web.sh` makes both); the classic version, drawn
wholly in egui, is `/app/classic.html`, linked from the account menu, and
`/app/shell/` still works. In the classic version, menu items and buttons for
what a browser can't do are grey and say **Needs the desktop app**: opening and
saving files on your computer, adding slides, the slide library, guided demos
and registration. On a view-only site such as patina.bio nobody
signs in, and only Look, Cells and Compare are offered (see [A view-only
site](view-only.md)).

The bars at the top of Review count the annotations you have looked at since
you opened the page; that an annotation has a class says nothing about it. A
published outline is locked, so Review asks for a note if it is wrong.

The Review task also holds the slide's notes. You can write one about the
selected annotations, or about the part of the slide in view, reply to one,
mention someone and resolve it ([how](notes.md#talking-about-a-slide)). An agent's are
there too: what it said and found while reading the slide through Patina's MCP tools, with findings to
accept, reject, put in your own words or make into an annotation,
questions to answer, and Pause and Stop for a running agent. Compare
moves two slides through a registration the project holds, lays one over
the other with a see-through slider, and shows it through a lens; making
a registration, the PHI decision sheet, slide QC and figures are in the
Patina app only, not in the browser build.

While the viewer is on its way (about 6 MB, on a first visit), a still preview of the
image is in its place: a slide's small picture, then a few of its own tiles
at the place and size at which the viewer will draw them (`web-shell/src/parts/Still.svelte`).
A public example scan has its card's picture, unless the link names a slice. The
page says **Preview** and how far along the viewer is. The browser build has its own
profile in `Cargo.toml` (`web`), made for size except where pixels are worked on.

`scripts/build-web.sh` builds both into `crates/patina-app/dist` (the shell
under `shell/`); it needs Node 22 besides trunk. See
[web-shell/README.md](https://github.com/jim-bo/patina/blob/main/web-shell/README.md) for working on the shell and
`e2e/shell/shell.mjs`, `e2e/shell/sign-in.mjs`,
`e2e/shell/view-only.mjs` and `e2e/shell/unstyled.mjs` (a missing stylesheet, a
very wide window) for its end-to-end checks.

## Signing in

The browser never holds a credential that page scripts can read:

- Opening the viewer without a session sends the page to the server's
  sign-in page (`/sign-in?next=...`), a plain HTML form that password
  managers fill, with the single sign-on buttons beside it
  ([site.md](site.md)). Once signed in it comes back to the same address,
  slide and view included. Signing out goes to the front page.
- Signing in (the sign-in page's form, or `POST /api/v1/auth/session` with a
  password or a one-time code from
  a sign-in link) answers with an **HttpOnly, SameSite=Strict** session
  cookie. The token is not in the reply body. Over HTTPS (`--tls-cert`, or
  `--https-proxy` behind a proxy) the cookie is `__Host-patina_session` and
  `Secure`; over plain HTTP on this computer it is `patina_session`.
- Sessions end after **12 hours unused** or **7 days** after sign-in,
  whichever comes first (`SessionPolicy` in `patina_server::server`). These
  are the defaults the single sign-on plan proposed and are still open for
  review.
- Requests the cookie authenticates must carry an `x-patina-csrf` header if
  they change anything (and sign-in itself must too). Browsers will not send
  a custom header to another site without CORS consent, which the server
  never gives, so another site's page cannot act as you.
- `patina serve` has one account with no password, so it prints a link with
  a one-time code in the `#` fragment (never sent to the server or written to
  its logs). The code works once, within ten minutes, and the page removes it
  from the address bar. **For another link, run `patina serve` again** (in a
  second terminal): it finds the server already running, asks it for a new
  code (`POST /api/v1/auth/sign-in-link` with the `local-token`), prints the
  link and exits. A spent or expired link says so on the page, and a link
  pasted into a tab that is already open works too.
- Pages are sent with `X-Frame-Options: DENY`, `nosniff` and
  `Referrer-Policy: same-origin`. Tiles of project slides are
  `Cache-Control: private`.

Single sign-on ([sign-in.md](sign-in.md)) ends in exactly this kind of
cookie session: the sign-in page lists the server's providers, a button
sends the page to the provider, and the server sets the cookie when the
provider sends the browser back to where it started (`next`). The page never
holds a token.

## Agents in the page

### `window.patina`

```js
await patina.ready;
patina.tools();                                   // MCP tool list
await patina.call("view_set", { region: [0, 0, 5000, 4000] });  // MCP tools/call result
await patina.run("objects.add", { rectangle: [100, 100, 600, 400], class: "Tumor" });
await patina.state();                             // state.get
await patina.call("screenshot", { max_size: 512 }); // image content
```

Every call runs on the viewer's UI thread through the queue `patina --mcp`
uses, so it lands in the undo history and the action log as an agent's, and
the person watching sees it happen. The tools are the desktop's MCP tools
([mcp.md](mcp.md)) less those that need this computer's files
(`file.open-path`, `project.new`, model downloads and so on; the list is
`DESKTOP_ONLY` in `crates/patina-app/src/mcp.rs`) and sign-in.

`patina.act("notes.review", { id, decision: "accept" })` runs a command by
its id as the person instead: the HTML shell's buttons use it, so what
they do is recorded as the person's and may do what only a person does,
such as accepting an agent's finding or pausing an agent. Agents use
`call` and `run`.

### WebMCP

When the browser offers [WebMCP](https://developer.chrome.com/docs/ai/webmcp/imperative-api)
(`document.modelContext`, or `navigator.modelContext` in older builds and
polyfills), `web/patina.js` registers every tool with `registerTool`, with
its description, input schema and read-only hint. A browser agent then sees
Patina's tools directly. `execute` returns the tool's text, or the MCP
result object when it holds an image (screenshots). A call that fails
returns `Failed: ` and the reason, since Chrome tells an agent nothing of an
error that is thrown. In a browser with WebMCP the shell starts the viewer as
soon as the page opens, so the tools are there before a slide is. Without
WebMCP nothing is registered and `window.patina` still works.

On a [view-only site](view-only.md#a-visitors-ai-agent) the tools, WebMCP's
and `window.patina.tools()`, are the few a visitor can use.

### Remote MCP on the server

`POST /mcp` serves MCP (Streamable HTTP, JSON replies) for agents that work
on the server's data without a viewer:

```sh
claude mcp add --transport http patina-server https://patina.example.org/mcp \
    --header "Authorization: Bearer $TOKEN"
```

It names itself `patina-server`, and the desktop app's `patina --mcp` names
itself `patina-desktop` ([mcp.md](mcp.md#patina-desktop-and-patina-server)
compares them). `patina serve` prints this command for its own address and
token file.

Tools: `whoami`, `list_projects`, `project_access`, `list_slides`,
`get_slide`, `slide_info`, `get_tile` (an image), `get_region` (any
area as an image), `viewed_regions`, `get_annotations`,
`save_annotations`, `annotation_revisions`, `list_datasets`, `list_tags`,
`tag_slides`, `set_metadata`, `audit_log`; for setting up a study
`create_project`, `list_server_files`, `register_slides`, `create_dataset`,
`link_slides`, `unlink_slides`, `phi_check`, `phi_status` and `set_phi`; for
working through a review queue `review_status`, `review_start`,
`review_decide`, `review_sheet`, `suggest_answers`, `suggest_triage`,
`review_export` and `review_import_candidates`
([review.md](review.md#on-a-patina-server)); and for analysis
on the server `list_detectors`, `list_models`, `download_models`
(administrators), `detect_cells`, `measure_cells`, `job_status`, `list_jobs`,
`cancel_job` and `detections_summary`; for [anatomy on CT](anatomy.md#on-a-server)
`outline_anatomy`, `list_anatomy`, `anatomy_volumes` and `remove_anatomy`; for [features of outlines](features.md)
`measure_features` and `scan_features`; and for multipanel figures kept in the
project `list_figures`, `create_figure`, `get_figure`, `set_figure`,
`add_figure_panel`, `update_figure_panel`, `remove_figure_panel`,
`preview_figure` (an image), `export_figure` and `delete_figure`
([figures.md](figures.md#on-a-server-patina-server)). Each call is replayed as a
request to the server's own `/api/v1` routes with the caller's credentials,
so an agent can see and change exactly what its user can: the same group
levels, the same per-owner annotation rules, the same "not found" for
projects it may not see, and every change in the audit log under the user's
name. Tools that list every slide or case of a project (`list_slides`,
`phi_status`, `phi_triage`, `phi_certificate`, `review_status`,
`workflow_status`) answer with the first rows only when there are many; `page`
then gives the total and the `offset` to ask for next, `limit` sets how many,
and counts always cover them all. Requests from another site's page (an `Origin` that is not the server)
are refused. A per-slide PHI rule, once designed, is enforced in the routes
that read pixels and associated images, so it covers the desktop, the
browser and agents alike.

#### Setting up a study from an agent

An agent can turn a set of cases on the server into a project ready for
people to review:

1. `create_project` in one of the user's groups (the user owns it).
2. `list_server_files` to find the files in the server's slide folders
   (`patina serve --slides <folder>`).
3. `register_slides` with every file's `path` and `case`, plus optional
   `name`, `description` and key-values (`metadata`), a `dataset` (an id, or a
   name that is created if missing) and `tags`. Each file is opened first, so
   a project never holds a slide the server cannot read; a file already in
   the project is reused, so a retry is safe; one bad file is reported and
   the rest go in. The case is kept as the `Case` key-value (the key the
   catalog writes) until cases become records; at most 200 files go in one
   call, and a large study is an import plan's job, started by a person.
   Tagging slides `needs-review` queues them for the review queue.
4. Each registered slide is checked for PHI in a background job
   ([phi.md](phi.md#on-a-server)): its status becomes `flagged` or
   `no_findings`, flagged slides are tagged `needs-review`, and `phi_check`
   runs the check again. `phi_status` lists each slide's PHI status.
   `set_phi` lets an agent tighten it (`flagged`, with what it saw in
   `reason`, or `contains_phi`) but never clear it: `no_findings` comes only
   from the PHI check and `deidentified` only from a person who certifies it
   ([reference/phi-checks.md](reference/phi-checks.md)). Over the API,
   `PUT /projects/{p}/phi` also lets someone who may organise the project put
   a slide back to `unknown`.
5. `review_start` fixes the review queue's order, `review_import_candidates`
   adds a detector's boxes, and `review_decide` records a decision on each
   slide; `review_export` returns the decisions as CSV and the `Redact`
   regions as GeoJSON. People can finish the same queue in the desktop
   viewer ([review.md](review.md#on-a-patina-server)).

Registering needs the rights to organise and annotate in the project; every
step is in the audit log (`project_create`, `dataset_create`,
`slides_register`, `phi_set` with the old and new state and the reason).

## Accessibility

The viewer is a canvas, which screen readers cannot see into, so the page
keeps an accessible layer beside it (`#patina-a11y`):

- every command without required arguments as a real `<button>`, grouped by
  menu in `<details>`, which runs it as the menu item would;
- each button carries the state the desktop menus show: commands that
  cannot run now (Zoom in with no slide, a write the group level forbids)
  are `aria-disabled` with the reason as their title and announcement, and
  toggles (layers, tools) have `aria-pressed`;
- "What is open": project, slide, size, pixel size, how much of the slide is
  on screen and where, zoom, visible channels, tool and annotation count, in
  words, refreshed every few seconds;
- a polite live region announcing what each button did.

The layer is off screen until it has focus. **F6** moves between the viewer
and the layer (the canvas keeps Tab for its own controls), and a skip link
comes first in the page.

## How it works

- `patina-remote` builds for wasm32. Its HTTP calls use the page's own
  `XMLHttpRequest` (so the cookie rides along); tiles are fetched with
  `fetch`, up to twelve at a time, decoded when they arrive, and cached by
  the browser. Store calls (project lists, annotations, display settings)
  are still synchronous, as on the desktop's UI thread; moving them to
  background jobs is a follow-up that will help slow networks.
- `crates/patina-app/src/web.rs` starts eframe's web runner on
  `<canvas id="patina">` and exports `patina_tools`, `patina_call` and
  `patina_instructions` to `web/patina.js`.
- The start screen shows the page's server only: its projects, Sign in and
  Sign out.
- The address bar follows the viewer: `#project=ID&slide=ID&view=X,Y,ZOOM`.
  Opening a project or slide adds a history entry (Back returns to it);
  so does a change of task (Look, Annotate, ...) in the new viewer;
  panning and zooming update the current one. Reloading, or opening a copied
  link, comes back to the same place once signed in. `web.rs` exports
  `patina_page_state`, a JSON snapshot the UI thread keeps current (the
  place and every command's state), which `patina.js` reads four times a
  second.
- On a view-only site the address also carries the channels someone chose,
  `channels=0:0000ff,5:12ab9f` (number and colour, or `none`), once they
  differ from what the slide opened with: nothing is saved there, so the link
  and a reload are what keeps them. Brightness ranges are not in it.
- Changes are saved a second after they are made. A page that goes sends what
  is not saved yet as it leaves (`patina_leave`, a `fetch` with `keepalive`),
  and one that goes out of sight saves at once (`patina_save_now`). Browsers
  take only 64 KiB from a page that is leaving: with more, or after a save
  that failed, the browser asks before it goes (`patina_may_leave`).
- Multichannel tiles travel as `application/x-patina-channels`
  (`patina_core::wire`) with only the visible channels: tile URLs carry
  `?c=0,3,5`, which the server passes to `TileSource::tile_channels`.
  Raw 16-bit planes are big (2 MB for four channels of a 512 x 512 tile)
  and noisy, so the browser asks for *view tiles* instead, one request per
  channel: `?c=3&enc=view` answers `application/x-patina-view`, the
  channel scaled to 8 bits on a square-root curve and sent as a greyscale
  JPEG, 20 to 70 KB rather than 512 KB. The curve's top is fixed per image
  and channel (twice the brightest pixel of the coarsest level), so tiles
  meet without seams, and the viewer maps codes back to raw units, so
  ranges, colours and the GPU blend work unchanged. Values read off the
  screen are then approximate; analysis reads raw planes. A channel shown
  later fetches only that channel, and colour or range changes fetch
  nothing. Tiles are decoded within a time budget per frame. Older servers
  ignore `enc` and send raw planes, which the browser still reads.
- `e2e/perf/` measures zooming: `orion-server.sh` starts a server with the
  ORION 19-channel slide and its 443,514 cells; `zoom-bench.mjs` zooms
  through every level in headless Chromium at a laptop's screen size on a
  throttled network and reports time to settle, bytes, frame times and
  main-thread time; `zoom-bench.js` is the in-page part, which also runs
  in a real browser (paste it, then `await patinaZoomBench()`).
  `pan-bench.js` / `pan-bench.mjs` measure panning the same way: at each
  zoom the view moves at hand speed over new ground, then over the same
  ground again, then with cells hidden, and every frame is timed, so a
  stutter can be put down to tiles arriving or to the cell layer. Run
  `pan-bench.js` in a real browser for frame times
  (`await patinaPanBench({ zooms: [0.02, 0.04, 0.12] })`); headless
  Chromium draws on a software GPU.
- Slides with no detections answer `204 No Content`, not 404, so the
  browser console stays clean.

## Tests

- `crates/patina-server/tests/web.rs`: cookie flags, CSRF refusals, sign-in
  links working once, new links for signed-in callers, idle and absolute
  expiry, the schema upgrade, the web bundle's headers, channel-subset
  tiles, 204 for missing detections, and remote MCP acting with the
  caller's permissions.
- `e2e/web.mjs` (CI's end-to-end job): `patina serve` with the release
  bundle in headless Chromium (SwiftShader WebGL). It signs in with the link,
  checks the cookie is HttpOnly and unreadable from script, lists and calls
  tools through `window.patina` and a stand-in `document.modelContext`, opens
  a project slide and a 16-bit multiplex slide (and fails if it stays dark or
  any tile request fails), presses every menu item that isn't grey in an empty
  project and on a slide (and fails if one can't be done there), checks the
  address bar, reload and Back, takes
  screenshots, draws an annotation and finds it on the server, checks a
  forged write is refused, uses the accessible layer from the keyboard
  (disabled and pressed states included), signs out, opens a spent link,
  gets a new one from a second `patina serve` and pastes it into the open
  tab. It fails on any page error or unexpected failed request.
  Screenshots land in `e2e-out/web-*.png`.

```sh
npm install --no-save playwright@1 && npx playwright install chromium
node e2e/web.mjs target/release/patina crates/patina-app/dist
```

## Not yet

- Analysis runs on the server ([analysis.md](analysis.md#on-a-patina-server)),
  so a slide on this computer opened in the browser cannot be analysed.
- Store calls off the UI thread (see above).
- A real HTML sign-in form, so password managers can fill it on shared
  servers; it will come with single sign-on's provider buttons.
- A Content Security Policy: trunk's loader is an inline module script, so
  a strict policy needs its hash; worth adding with the release packaging.
- Release archives that carry the `web/` folder next to `patina-server`.
- Single sign-on (Phase 9) and the PHI policy.
