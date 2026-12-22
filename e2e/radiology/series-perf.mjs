// The slice viewer's speed in the browser, the way the ORION and slide
// viewer were checked (e2e/perf/zoom-bench.mjs): open a series on a
// throttled link, then, before its slices have loaded, scroll fast to the
// end and back and flick back and forth; zoom, pan and drag the window;
// switch presets and the corner text on and off. Prints a JSON report.
//
//   node e2e/radiology/series-perf.mjs [--mbps 50] [--rtt 40] [--phone]
//     [--path '#/projects/P/studies/ST' | --path '#radiology=idc:<uuid>']
//     [--origin https://patina.bio]
//
// Without --origin it starts a server with a real IDC CT study (see
// server.mjs) and opens that study. With --origin it opens --path on that
// site without signing in (a view-only site such as patina.bio).
//
// What the numbers mean in headless Chromium: frame times come from a
// software GPU (SwiftShader) on a few shared cores, so they are an upper
// bound, useful to compare runs, not what a person sees on a laptop or
// phone. What does carry over: how long a slice stays stale after a fast
// scroll (network and decode bound), how many slices are fetched twice,
// and whether anything blocks the page for long.
import { mkdirSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { radiologyServer, signedIn, seriesState, until, launchArgs } from "./server.mjs";

const require = createRequire(import.meta.url);
const { chromium, devices } = require("playwright");
const argv = process.argv.slice(2);
const opt = (name, def) => {
  const i = argv.indexOf(`--${name}`);
  return i >= 0 ? argv[i + 1] : def;
};
const phone = argv.includes("--phone");
const mbps = Number(opt("mbps", "50"));
const rtt = Number(opt("rtt", "40"));
const origin = opt("origin", null);

const srv = origin ? { url: origin, stop() {} } : await radiologyServer();
const path = opt("path", origin ? null : `#/projects/${srv.project}/studies/${srv.study}`);
if (!path) {
  console.error("give --path with --origin");
  process.exit(2);
}
const browser = await chromium.launch({ args: launchArgs });
const ctxOpts = phone ? { ...devices["Pixel 7"] } : { viewport: { width: 1440, height: 900 } };
const { context, page, errors } = origin
  ? await (async () => {
      const context = await browser.newContext(ctxOpts);
      const page = await context.newPage();
      const errors = [];
      page.on("pageerror", (e) => errors.push(String(e)));
      return { context, page, errors };
    })()
  : await signedIn(browser, srv, ctxOpts);

const report = { link: { mbps, rtt }, size: phone ? "Pixel 7" : "1440x900", path, headless: "SwiftShader: frame times are an upper bound" };
const stats = (xs) => {
  if (!xs.length) return null;
  const s = [...xs].sort((a, b) => a - b);
  const q = (p) => Math.round(s[Math.min(s.length - 1, Math.floor(p * s.length))]);
  return { n: xs.length, p50: q(0.5), p95: q(0.95), max: Math.round(s[s.length - 1]) };
};

// Every animation frame: the time, the slice asked for and whether it is
// the one on screen.
const startSampling = () =>
  page.evaluate(() => {
    window.__rad = [];
    const tick = (t) => {
      const s = window.patina?.page?.()?.series;
      if (s && !s.opening) window.__rad.push([t, s.slice, s.shown ? 1 : 0, s.loaded, s.fetched]);
      if (window.__radOn) requestAnimationFrame(tick);
    };
    window.__radOn = true;
    requestAnimationFrame(tick);
  });
const stopSampling = async () => {
  const xs = await page.evaluate(() => {
    window.__radOn = false;
    return window.__rad;
  });
  const gaps = xs.slice(1).map((x, i) => x[0] - xs[i][0]);
  // Stale stretches: frames where the slice asked for is not yet drawn.
  const stale = [];
  let from = null;
  for (const [t, , shown] of xs) {
    if (!shown && from === null) from = t;
    if (shown && from !== null) {
      stale.push(t - from);
      from = null;
    }
  }
  if (from !== null && xs.length) stale.push(xs[xs.length - 1][0] - from);
  const span = xs.length ? xs[xs.length - 1][0] - xs[0][0] : 0;
  return {
    frame_ms: stats(gaps),
    frames_over_50ms: gaps.filter((g) => g > 50).length,
    stale_ms: stats(stale),
    stale_share: span ? Number((stale.reduce((a, b) => a + b, 0) / span).toFixed(3)) : 0,
    slices_visited: new Set(xs.map((x) => x[1])).size,
  };
};

try {
  const cdp = await context.newCDPSession(page);
  await cdp.send("Network.enable");
  // Warm the wasm (as the shell does on Home), then throttle and open.
  await page.goto(`${srv.url}/app/shell/`);
  if (mbps > 0) {
    await cdp.send("Network.emulateNetworkConditions", {
      offline: false,
      latency: rtt,
      downloadThroughput: (mbps * 1e6) / 8,
      uploadThroughput: (20 * 1e6) / 8,
    });
  }
  let t0 = Date.now();
  await page.goto(`${srv.url}/app/shell/${path}`);
  await until(page, () => window.patina?.page?.()?.series?.shown, null, 300000);
  report.open_cold_wasm_ms = Date.now() - t0;
  // Again with the wasm cached, slices not: what a returning visitor sees.
  t0 = Date.now();
  await page.reload();
  await until(page, () => window.patina?.page?.()?.series?.shown, null, 300000);
  report.first_slice_ms = Date.now() - t0;
  const s0 = await seriesState(page);
  report.series = { slices: s0.slices, start: s0.slice, loaded_at_first_slice: s0.loaded };

  const box = await page.locator("canvas#patina").boundingBox();
  const cx = box.x + box.width / 2;
  const cy = box.y + box.height / 2;
  await page.mouse.move(cx, cy);
  const touch = (type, pts) => cdp.send("Input.dispatchTouchEvent", { type, touchPoints: pts.map(([x, y], id) => ({ x, y, id })) });
  // One fast move through `n` notches (wheel) or a flick (touch), `dir` +1
  // towards the end.
  const fling = async (dir, n) => {
    if (phone) {
      await touch("touchStart", [[cx, cy]]);
      for (let i = 1; i <= n; i++) {
        await touch("touchMove", [[cx, cy - dir * i * 12]]);
        await page.waitForTimeout(8);
      }
      await touch("touchEnd", []);
    } else {
      for (let i = 0; i < n; i++) {
        await page.mouse.wheel(0, dir * 120);
        await page.waitForTimeout(16);
      }
    }
  };

  // 1. Fast scroll to the end and back, before most slices have loaded.
  await startSampling();
  let t = Date.now();
  await fling(+1, Math.ceil(s0.slices / 2) + 5);
  await fling(-1, s0.slices + 10);
  report.scroll_end_and_back = { ...(await stopSampling()), took_ms: Date.now() - t };
  t = Date.now();
  await until(page, () => window.patina.page().series.shown, null, 60000);
  report.scroll_end_and_back.settled_after_ms = Date.now() - t;

  // 2. Back and forth: short flicks, alternating, ten times.
  await startSampling();
  t = Date.now();
  for (let i = 0; i < 10; i++) await fling(i % 2 ? -1 : +1, 12);
  report.back_and_forth = { ...(await stopSampling()), took_ms: Date.now() - t };
  t = Date.now();
  await until(page, () => window.patina.page().series.shown, null, 60000);
  report.back_and_forth.settled_after_ms = Date.now() - t;

  // 3. Every slice loaded, then the same fast scroll (decode and draw
  // only, no network).
  t = Date.now();
  await until(page, () => window.patina.page().series.done, null, 600000);
  report.all_loaded_after_ms = Date.now() - t;
  await startSampling();
  await fling(+1, 40);
  await fling(-1, 40);
  report.scroll_loaded = await stopSampling();

  // 4. Zoom, pan and window/level drags.
  const drag = async (dx, dy, steps, mods = []) => {
    for (const m of mods) await page.keyboard.down(m);
    await page.mouse.move(cx, cy);
    await page.mouse.down();
    for (let i = 1; i <= steps; i++) {
      await page.mouse.move(cx + (dx * i) / steps, cy + (dy * i) / steps);
      await page.waitForTimeout(16);
    }
    await page.mouse.up();
    for (const m of mods) await page.keyboard.up(m);
  };
  if (phone) {
    await startSampling();
    await touch("touchStart", [[cx - 40, cy], [cx + 40, cy]]);
    for (let i = 1; i <= 30; i++) {
      await touch("touchMove", [[cx - 40 - i * 4, cy + i * 2], [cx + 40 + i * 4, cy + i * 2]]);
      await page.waitForTimeout(16);
    }
    await touch("touchEnd", []);
    report.pinch_and_pan = await stopSampling();
    await page.getByRole("group", { name: "Swipe on a scan" }).getByRole("button", { name: "Contrast" }).click();
    await startSampling();
    await fling(+1, 40);
    report.window_swipe = await stopSampling();
  } else {
    await startSampling();
    await page.keyboard.down("Control");
    for (let i = 0; i < 20; i++) {
      await page.mouse.wheel(0, i < 10 ? -100 : 100);
      await page.waitForTimeout(16);
    }
    await page.keyboard.up("Control");
    report.zoom = await stopSampling();
    await startSampling();
    await drag(200, 120, 40, ["Shift"]);
    report.pan = await stopSampling();
    await startSampling();
    await drag(250, 150, 60);
    report.window_drag = await stopSampling();
  }

  // 5. Presets and the corner text, from the page's toolbar: how long from
  // the click to the viewer showing it.
  const toggles = [];
  for (let i = 0; i < 10; i++) {
    const want = !(await seriesState(page)).overlay;
    const t1 = Date.now();
    await page.getByRole("switch", { name: "Text in the corners" }).click();
    await until(page, (w) => window.patina.page().series.overlay === w, want, 5000);
    toggles.push(Date.now() - t1);
  }
  report.overlay_toggle_ms = stats(toggles);
  const presets = [];
  const names = (await seriesState(page)).presets.filter((n) => n !== "Auto");
  for (let i = 0; i < 10; i++) {
    const n = names[i % names.length];
    const t1 = Date.now();
    if (phone) await page.locator('[aria-label="Series"] select').nth(1).selectOption(n);
    else await page.getByRole("button", { name: n, exact: true }).click();
    await until(page, (w) => window.patina.page().series.preset === w, n, 5000);
    presets.push(Date.now() - t1);
  }
  report.preset_ms = stats(presets);

  const end = await seriesState(page);
  report.fetched = { slices: end.slices, fetched: end.fetched, refetched: Math.max(0, end.fetched - end.slices) };
  report.page_errors = errors;
  await cdp.send("Performance.enable").catch(() => {});
  const perf = await cdp.send("Performance.getMetrics").catch(() => null);
  if (perf) report.js_heap_mb = Math.round((perf.metrics.find((m) => m.name === "JSHeapUsedSize")?.value ?? 0) / 1e6);
} finally {
  await browser.close();
  srv.stop();
}
mkdirSync("e2e-out", { recursive: true });
const file = `e2e-out/radiology-perf${phone ? "-phone" : ""}.json`;
writeFileSync(file, JSON.stringify(report, null, 2));
console.log(JSON.stringify(report, null, 2));
