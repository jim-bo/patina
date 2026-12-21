# web-shell

The HTML shell around Patina's wasm slide canvas: the browser version's
outer UI (Home, project pages, toolbar, side panels) in Svelte, while the
slide canvas stays Rust. Built by `scripts/build-web.sh` into the server's
web folder and served at `/app/shell/`; `/app/` stays the egui version
until the shell covers it. Not in the view-only site yet.

* Svelte 5 + Vite, plain JavaScript, no other runtime dependencies.
* Served by Patina's server at `/app/shell/`, next to the wasm build at
  `/app/`. Home and project pages use the REST API (`/api/v1`) only; the
  wasm loads on the first visit to a slide and stays running, hidden, while
  you browse.
* The canvas runs in shell mode (`<canvas data-shell="html">`): it draws the
  slide and nothing else. Every button runs a registry command through
  `window.patina`, and the shell re-reads state when the viewer fires
  `patina-change`.

## Try it

```sh
scripts/build-web.sh
cargo run -p patina-app -- serve --web crates/patina-app/dist
# open the printed link, with /app/ changed to /app/shell/
```

For live reloading, run `npm run dev` in this folder against a running
`patina serve` (`PATINA_ORIGIN=http://127.0.0.1:PORT`).

`node e2e/shell/shell.mjs` runs the end-to-end check and times today's
`/app/` against the shell on a throttled link (`MBPS`, `LATENCY_MS`).

## Layout

| File | What it does |
|------|--------------|
| `src/lib/api.js` | REST calls with the session cookie; `#sign-in=CODE` links |
| `src/lib/router.svelte.js` | hash routes: `#/`, `#/projects/P`, `#/projects/P/slides/S?view=x,y,z` |
| `src/lib/viewer.svelte.js` | starts the wasm once, keeps `page()` reactive, opens slides |
| `src/pages/Home.svelte` | Continue, projects, recent slides (`GET /api/v1/home`) |
| `src/pages/Project.svelte` | slide grid with thumbnails and a filter |
| `src/pages/Viewer.svelte` | modes, tools, view toggles, undo; annotations, classes, slides to compare |
