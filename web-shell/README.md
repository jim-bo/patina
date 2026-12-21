# web-shell (spike)

An HTML shell around Patina's wasm slide canvas, to try out moving the
browser version's outer UI (Home, project pages, toolbar, side panels) to a
web framework while the slide canvas stays Rust. **Exploratory: not wired
into CI, releases or the view-only site.**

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
(cd crates/patina-app && trunk build --release)
(cd web-shell && npm ci && npm run build)
mkdir -p /tmp/web && cp -r crates/patina-app/dist/. /tmp/web && cp -r web-shell/dist /tmp/web/shell
cargo run -p patina-app -- serve --web /tmp/web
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
