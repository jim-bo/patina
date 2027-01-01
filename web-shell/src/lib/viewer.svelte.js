// The slide canvas: Patina's Rust viewer compiled to wasm, started on the
// first visit to a slide and kept running after that (leaving the viewer
// only hides it), so going back to a slide is instant.
//
// Everything here goes through window.patina (crates/patina-app/web/
// patina.js), the same command registry that agents, WebMCP and the
// desktop's `patina --mcp` use. The canvas runs in shell mode
// (data-shell="html"): it draws the slide and nothing else.

export const viewer = $state({
  status: "idle", // idle | loading | ready | failed
  error: null,
  /// Bytes of the viewer read so far, and all of it once unpacked (0 when
  /// the build doesn't say). It comes compressed to about a third of that,
  /// so these say how far along it is and not what was downloaded.
  loaded: 0,
  total: 0,
  /// window.patina.page(): place, mode, slide (tool, counts, selection,
  /// undo), and the reason each command cannot run now.
  page: null,
  /// Milliseconds from asking for the viewer to its first frame.
  startMs: null,
  /// Milliseconds the background download and compile took.
  preloadMs: null,
});

let starting = null;

function loadScript(src) {
  return new Promise((resolve, reject) => {
    const s = document.createElement("script");
    s.src = src;
    s.onload = resolve;
    s.onerror = () => reject(new Error(`could not load ${src}`));
    document.head.append(s);
  });
}

/// Where trunk put the wasm and its loader: read from the wasm build's own
/// index.html, so the shell needs no build step of its own to find them.
/// trunk's page is /app/classic.html, /app/ being this shell (or /app/ on
/// a server from before the shell was the default).
async function findBuild() {
  for (const page of ["/app/classic.html", "/app/index.html"]) {
    const r = await fetch(page, { credentials: "same-origin" });
    if (!r.ok) continue;
    const html = await r.text();
    const js = html.match(/from '([^']+\.js)'/)?.[1];
    const wasm = html.match(/module_or_path: '([^']+\.wasm)'/)?.[1];
    const bytes = Number(html.match(/name="patina:viewer-bytes" content="(\d+)"/)?.[1]) || 0;
    if (js && wasm) return { js, wasm, bytes };
  }
  throw new Error("no wasm build at /app/");
}

/// The wasm, as it was fetched, while a copy of it is counted as it arrives
/// so that the page can show progress. The browser is handed its own
/// response and not one made here: it keeps what it compiles beside the file
/// in its cache, and only for a response that came from there.
async function fetchWasm({ wasm, bytes }) {
  const r = await fetch(wasm, { credentials: "same-origin" });
  if (!r.ok || !r.body) return r;
  viewer.loaded = 0;
  viewer.total = bytes;
  const reader = r.clone().body.getReader();
  (async () => {
    for (;;) {
      const { done, value } = await reader.read();
      if (done) return;
      viewer.loaded += value.byteLength;
    }
  })().catch(() => {});
  return r;
}

let preload = null;

/// Download and compile the viewer in the background, without starting
/// it: the shell calls this as soon as Home has drawn, so that by the time
/// someone opens a slide the wasm is ready. The browser compiles while it
/// downloads, off the main thread, and the server marks the hashed file as
/// immutable, so later visits take it from the cache. Skipped when the
/// browser asks to save data.
export function preloadViewer() {
  if (preload) return preload;
  if (navigator.connection?.saveData) return null;
  const t0 = performance.now();
  preload = (async () => {
    const build = await findBuild();
    const [glue, module] = await Promise.all([
      import(/* @vite-ignore */ build.js),
      WebAssembly.compileStreaming(fetchWasm(build)),
    ]);
    viewer.preloadMs = Math.round(performance.now() - t0);
    return { glue, module };
  })().catch((e) => {
    console.warn("Patina: could not preload the viewer", e);
    preload = null;
    return null;
  });
  return preload;
}

/// Start the viewer on `canvas` (once). Resolves to window.patina.
export function startViewer(canvas) {
  if (starting) return starting;
  canvas.dataset.shell = "html";
  viewer.status = "loading";
  const t0 = performance.now();
  starting = (async () => {
    const ready = (await preloadViewer()) ?? (await (async () => {
      const build = await findBuild();
      return { glue: await import(/* @vite-ignore */ build.js), module: fetchWasm(build) };
    })());
    await loadScript("/app/patina.js");
    const bindings = ready.glue;
    await bindings.default({ module_or_path: ready.module });
    window.wasmBindings = bindings;
    dispatchEvent(new CustomEvent("TrunkApplicationStarted"));
    const patina = await window.patina.ready;
    addEventListener("patina-change", () => (viewer.page = patina.page()));
    viewer.page = patina.page();
    // The viewer signs in with the page's session cookie on its first
    // frames; wait for that before opening anything.
    for (let i = 0; i < 200; i++) {
      const servers = await patina.run("server.list").catch(() => []);
      if (servers[0]?.signed_in) break;
      await new Promise((r) => setTimeout(r, 50));
    }
    viewer.startMs = Math.round(performance.now() - t0);
    viewer.status = "ready";
    return patina;
  })().catch((e) => {
    viewer.status = "failed";
    viewer.error = String(e?.message || e);
    starting = null;
    throw e;
  });
  return starting;
}

/// Run a registry command by id, as the person (this page's controls are
/// theirs); resolves to its value or throws. A viewer from before
/// window.patina.act runs it as a script would. Asked for while the viewer
/// still starts, it runs once that is done.
export async function run(id, args = {}) {
  if (viewer.status === "loading") await starting;
  return window.patina.act ? window.patina.act(id, args) : window.patina.run(id, args);
}

/// Why `id` cannot run now, or null.
export function reason(id) {
  return viewer.page?.commands?.find((c) => c.id === id)?.reason ?? null;
}

/// Whether toggle `id` is on.
export function isOn(id) {
  return !!viewer.page?.commands?.find((c) => c.id === id)?.on;
}

const page = () => window.patina.page();
const pause = () => new Promise((r) => setTimeout(r, 50));

/// The scan the viewer holds: its route key, project, and the last link
/// (key, series, slice, window, visit) it was opened or moved by.
let held = null;
/// Scans opened since the viewer last closed one. It shows them again as
/// they were left, so where the site says to start is for the first time.
const seen = new Set();
let want = null;
let working = null;

/// Show what the address asks for: `slide` of `project` (at `view` if
/// given), a scan, or both side by side. A scan is { key, open } with
/// `open` what series.open takes, and `link`, `slice` and `window` from the
/// address, and `start` where the site says to begin. Both stay open underneath, so flipping between a patient's scan
/// and slide is instant and each keeps its place. Asked again before it is
/// done, it goes straight to the newest.
export function show(what) {
  want = what;
  working ??= (async () => {
    try {
      let done = null;
      while (done !== want) {
        done = want;
        await settle(done).catch((e) => {
          if (done === want) throw e;
        });
      }
    } finally {
      working = null;
    }
  })();
  return working;
}

async function settle(w) {
  if (held && held.project !== w.project) {
    if (page()?.series) await run("series.close");
    held = null;
  }
  const mode = w.slide ? (w.scan ? "beside" : "hidden") : "only";
  // Two slides being compared give way to a scan.
  if (w.scan && page()?.mode === "compare") await run("compare.layout", { rows: 1, cols: 1 });
  const slideIsOpen = () => {
    const p = page();
    return !!p?.slide && p.place?.slide === w.slide && p.place?.project === w.project && !p.place?.browser;
  };
  const holds = () => !!(held && page()?.series);
  // The address names the series of a study once it is up; before that, it
  // is the one it opened with.
  const sameSeries = () => held.series === w.scan.series || !w.scan.series || page().series.uids?.[page().series.current] === w.scan.series;
  if (w.scan && !(holds() && held.key === w.scan.key && sameSeries())) {
    if (!page()?.series) seen.clear();
    const start = seen.has(w.scan.key) ? {} : (w.scan.start ?? {});
    const slice = w.scan.slice ?? start.slice;
    w.scan.window ??= start.window ?? null;
    await run("series.open", { ...w.scan.open, ...(slice != null ? { slice } : {}), show: mode });
    seen.add(w.scan.key);
    held = { key: w.scan.key, series: w.scan.series, project: w.project, link: w.scan.link };
  } else if (w.scan) {
    await run("series.show", { mode });
    // A link to a slice of the scan already open.
    if (w.scan.link !== held.link) {
      held.link = w.scan.link;
      const at = page().series;
      if (w.scan.slice != null && w.scan.slice !== at.slice) await run("series.slice", { index: w.scan.slice });
      // One that shows already keeps its name ("Lung").
      if (at.window && w.scan.window && sameWindow(w.scan.window, at.window)) w.scan.window = null;
    } else w.scan.window = null;
  }
  if (w.slide) {
    // Until another slide arrives the scan stays: it then steps aside.
    if (!slideIsOpen()) await openSlide(w, slideIsOpen);
    if (want !== w) return;
    if (holds()) await run("series.show", { mode });
    for (let i = 0; i < 100 && !page()?.place?.view; i++) await pause();
    // The address has the view rounded: where it is already there, as on the
    // way back from another page, leave it exactly as it was.
    if (w.view && !sameView(w.view, page()?.place?.view)) await run("view.set", { center: [w.view[0], w.view[1]], zoom: w.view[2] });
  }
  if (w.scan) await firstSlice(w);
}

const sameView = (a, b) => !!b && Math.abs(a[0] - b[0]) <= 1 && Math.abs(a[1] - b[1]) <= 1 && Math.abs(a[2] / b[2] - 1) < 1e-3;

/// The same window, as far as an address says.
export const sameWindow = (a, b) => a.every((n, i) => Math.abs(n - b[i]) <= 1e-4 * Math.max(Math.abs(n), Math.abs(a[0])));

/// Wait until the scan's series are listed and a slice is on screen.
async function firstSlice(w) {
  let wl = w.scan.window;
  // The page hears of the window a moment after it is set.
  let setting = 10;
  // It was on its way: once it is gone again, that failed.
  let coming = false;
  for (let i = 0; i < 1200 && want === w; i++) {
    const s = page()?.series;
    if (wl && s && !s.opening && !s.error) {
      await run("series.window", { width: wl[0], center: wl[1] });
      wl = null;
      await pause();
      continue;
    }
    if (s?.window && w.scan.window && !wl && !sameWindow(w.scan.window, s.window) && setting-- > 0) {
      await pause();
      continue;
    }
    if (s && !s.opening && (s.loaded > 0 || s.error)) break;
    coming ||= !!s;
    if (!s && (coming || i > 40)) {
      held = null;
      throw new Error(page()?.series_failed ?? "The scan could not be opened");
    }
    await pause();
  }
}

async function openSlide(w, there) {
  if (page()?.place?.project !== w.project) {
    await run("server.open-project", { server: location.origin, project: w.project });
  }
  await run("project.open-slide", { slide: w.slide });
  // Opening finishes in the background on the web.
  for (let i = 0; i < 600 && !there() && want === w; i++) await pause();
}
