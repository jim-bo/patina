# web-shell

The HTML shell around Patina's wasm slide canvas: the browser version's
outer UI (sign-in, terms of use, Home, project pages, toolbar, side
panels) in Svelte, while the
slide canvas stays Rust. Built by `scripts/build-web.sh` into the server's
web folder; it is `/app/` on a Patina server and on the view-only site
(patina.bio), and the classic egui version is `/app/classic.html`.

* Svelte 5 + Vite, plain JavaScript, no other runtime dependencies.
* Its files are under `/app/shell/` (which also still opens it), next to
  the wasm build. Home and project pages use the REST API (`/api/v1`) only; the
  wasm loads on the first visit to a slide and stays running, hidden, while
  you browse.
* The canvas runs in shell mode (`<canvas data-shell="html">`): it draws the
  slide and nothing else. Every button runs a registry command through
  `window.patina.act`, as the person (agents use `window.patina.run`), and
  the shell re-reads state when the viewer fires `patina-change`.

## Try it

```sh
scripts/build-web.sh
cargo run -p patina-app -- serve --web crates/patina-app/dist
# open the printed link
```

For live reloading, run `npm run dev` in this folder against a running
`patina serve` (`PATINA_ORIGIN=http://127.0.0.1:PORT`).

`node e2e/shell/shell.mjs` runs the end-to-end check and times the classic
viewer against the shell on a throttled link (`MBPS`, `LATENCY_MS`).
`node e2e/shell/view-only.mjs` checks the view-only site as deployed.
`node e2e/shell/sign-in.mjs` checks sign-in (password, guest), the terms of
use, Home and the viewer's tasks, cards, Find anything, channels, cell
detection, table and gating at laptop and phone sizes on a
`patina-server` with passwords, guests and terms.

`node e2e/shell/patients.mjs` checks patient data: import, charts, survival, the
filter across the tabs, a patient's page and undo.

## Layout

| File | What it does |
|------|--------------|
| `src/lib/api.js` | REST calls with the session cookie and the server's error codes; `#sign-in=CODE` links |
| `src/lib/session.svelte.js` | who is signed in; the stage: sign-in, terms, ready; sign in, guest, sign out |
| `src/lib/router.svelte.js` | hash routes: `#/`, `#/projects/P`, `#/projects/P/slides/S?view=x,y,z`, `&with=slide:ID` or a scan's key for what is beside it |
| `src/lib/typed.js` | hands over a name still being typed when the page goes, so that it is saved |
| `src/lib/viewer.svelte.js` | starts the wasm once, keeps `page()` reactive, opens slides |
| `src/lib/usage.svelte.js` | patina.bio only: counts where people look, and shows the privacy notice; does nothing on a Patina server |
| `src/pages/SignIn.svelte` | providers, password, "Try it as a guest" |
| `src/pages/Terms.svelte` | the server's terms of use, accepted once per version |
| `src/pages/Home.svelte` | Continue, project cards with covers, recent slides (`GET /api/v1/home`) |
| `src/pages/Project.svelte` | a project's Summary, Patients and Images tabs; the slide grid with thumbnails and a filter |
| `src/pages/Patient.svelte` | one patient: scans, slides, shared fields, and the tables as published |
| `src/lib/patients.svelte.js` | patient data: the filter, the counts and the list, tables added and removed with undo |
| `src/pages/Viewer.svelte` | the viewer's layout: canvas, task tabs, the left card, details, slides strip, overview and zoom; on a phone the task dock and sheets |
| `src/lib/shell.svelte.js` | what the viewer's parts share: the task, open cards and sheets, annotations, classes, the cells' summary |
| `src/parts/*.svelte` | panel contents that don't know where they sit: Annotations, CellTypes, Channels, Details, Slides, Compare, Explore, Gating, CellTable, Classify, Detect, Review, Palette (Find anything), Tools, History, Zoom, Overview, HuggingFace (connect one's own account) |
| `src/viewer.css` | the viewer's look (dark, teal accent), nested under `.vw`; follows `mockups/viewer` |
