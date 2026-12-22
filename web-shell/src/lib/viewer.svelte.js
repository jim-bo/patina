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
  /// Bytes of wasm fetched so far, and the total when the server says.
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
    if (js && wasm) return { js, wasm };
  }
  throw new Error("no wasm build at /app/");
}

/// The wasm as a streaming Response that counts bytes as they arrive, so
/// the page can show progress and the browser still compiles while it
/// downloads.
async function fetchWasm(url) {
  const r = await fetch(url, { credentials: "same-origin" });
  if (!r.ok || !r.body) return r;
  viewer.total = Number(r.headers.get("content-length")) || 0;
  const reader = r.body.getReader();
  const stream = new ReadableStream({
    async pull(c) {
      const { done, value } = await reader.read();
      if (done) return c.close();
      viewer.loaded += value.byteLength;
      c.enqueue(value);
    },
  });
  return new Response(stream, { headers: { "content-type": "application/wasm" } });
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
    const { js, wasm } = await findBuild();
    const [glue, module] = await Promise.all([
      import(/* @vite-ignore */ js),
      WebAssembly.compileStreaming(fetchWasm(wasm)),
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
      const { js, wasm } = await findBuild();
      return { glue: await import(/* @vite-ignore */ js), module: fetchWasm(wasm) };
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
/// window.patina.act runs it as a script would.
export const run = (id, args = {}) => (window.patina.act ? window.patina.act(id, args) : window.patina.run(id, args));

/// Why `id` cannot run now, or null.
export function reason(id) {
  return viewer.page?.commands?.find((c) => c.id === id)?.reason ?? null;
}

/// Whether toggle `id` is on.
export function isOn(id) {
  return !!viewer.page?.commands?.find((c) => c.id === id)?.on;
}

/// Show `slide` of `project` (on this server), at `view` if given.
/// Open a series in the slice viewer: a study in a project's DICOM archive
/// on this server, or another source (`idc:<uuid>`). Resolves once the
/// series is listed and its first slice is on screen.
/// `index` is a URL of the series' slice headers that the site keeps (the
/// view-only site has them for the IDC series it links to); `slice` the
/// slice to show first, `window` the [width, centre] to show it with.
export async function openSeries({ project, study, series, source, index, slice, window: wl }) {
  const patina = window.patina;
  const args = source ? { source, ...(index ? { index } : {}) } : { project, study, ...(series ? { series } : {}) };
  if (Number.isInteger(slice)) args.slice = slice;
  await run("series.open", args);
  for (let i = 0; i < 1200; i++) {
    const s = patina.page()?.series;
    if (wl && s && !s.opening && !s.error) {
      await run("series.window", { width: wl[0], center: wl[1] });
      wl = null;
    }
    if (s && !s.opening && (s.loaded > 0 || s.error)) break;
    if (!s && i > 40) throw new Error("the series could not be opened");
    await new Promise((r) => setTimeout(r, 50));
  }
}

export async function openSlide(project, slide, view) {
  const patina = window.patina;
  const now = patina.page()?.place || {};
  if (now.project !== project) {
    await run("server.open-project", { server: location.origin, project });
  }
  const cur = patina.page()?.place || {};
  if (cur.slide !== slide || cur.browser) await run("project.open-slide", { slide });
  await patina.call("wait", {});
  // Opening finishes in the background on the web: set the view once the
  // slide is drawn.
  for (let i = 0; i < 600 && !(patina.page()?.slide && patina.page()?.place?.view); i++) {
    await new Promise((r) => setTimeout(r, 50));
  }
  if (view) await run("view.set", { center: [view[0], view[1]], zoom: view[2] });
}
