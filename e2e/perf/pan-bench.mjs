// Run the pan benchmark (pan-bench.js) in headless Chromium against a
// server, at a laptop's screen size and a throttled network, and print the
// report as JSON, with where the main thread's time went (a CPU profile).
//
//   node e2e/perf/pan-bench.mjs URL TOKEN PROJECT SLIDE [--mbps 50] [--rtt 40]
//     [--zooms 0.04,0.12,0.5] [--speed 600] [--width 1440 --height 900 --dpr 2]
//     [--dist crates/patina-app/dist] [--gpu [--headed]]
//
// --dist serves the viewer from a local web build (trunk build) in place
// of the site's own, so a change can be measured against the site's data
// before it is deployed. Build with data-wasm-opt="0" in index.html to keep
// function names in the profile.
//
// Headless Chromium draws on a software GPU, so its frame times are slower
// than a laptop's; the split of main-thread time (wasm, js, gc) is not.
//
// URL is the server, TOKEN an API token (for a one-time sign-in link), or
// - for a site anyone can view, such as https://patina.bio.
// e2e/perf/orion-server.sh starts a server with the ORION slide.
import { existsSync, readFileSync } from "node:fs";
import { createRequire } from "node:module";
const { chromium } = createRequire(import.meta.url)("playwright");

const [url, token, project, slide, ...rest] = process.argv.slice(2);
if (!slide) {
  console.error("usage: pan-bench.mjs URL TOKEN PROJECT SLIDE [options]");
  process.exit(2);
}
const opt = (name, def) => {
  const i = rest.indexOf(`--${name}`);
  return i >= 0 ? rest[i + 1] : def;
};
const mbps = Number(opt("mbps", "50"));
const rtt = Number(opt("rtt", "40"));
const zooms = opt("zooms", "0.04,0.12,0.5").split(",").map(Number);
const speed = Number(opt("speed", "600"));

// TOKEN "-": a site anyone can view (the view-only site), no sign-in.
const link =
  token === "-"
    ? { path: "/app/" }
    : await fetch(`${url}/api/v1/auth/sign-in-link`, {
        method: "POST",
        headers: { authorization: `Bearer ${token}` },
      }).then((r) => r.json());

// --gpu: the installed Google Chrome with its real GPU (on a Mac, for frame
// times worth reading); otherwise Playwright's Chromium on a software GPU.
const gpu = rest.includes("--gpu");
const browser = await chromium.launch(
  gpu
    ? { channel: "chrome", headless: !rest.includes("--headed") }
    : { args: ["--use-angle=swiftshader", "--enable-unsafe-swiftshader", "--ignore-gpu-blocklist"] },
);
try {
  const context = await browser.newContext({
    viewport: { width: Number(opt("width", "1440")), height: Number(opt("height", "900")) },
    deviceScaleFactor: Number(opt("dpr", "2")),
  });
  const dist = opt("dist", "");
  if (dist) {
    const types = { js: "text/javascript", wasm: "application/wasm", html: "text/html", css: "text/css" };
    await context.route(`${url}/app/**`, (route) => {
      const path = new URL(route.request().url()).pathname.replace(/^\/app\/?/, "") || "index.html";
      const file = `${dist}/${path}`;
      if (!existsSync(file)) return route.continue();
      const ext = path.split(".").pop();
      return route.fulfill({ body: readFileSync(file), contentType: types[ext] || "application/octet-stream" });
    });
  }
  const page = await context.newPage();
  page.on("pageerror", (e) => console.error("page error:", String(e)));
  await page.goto(url + link.path);
  await page.waitForFunction(() => window.patina, null, { timeout: 120000 });
  await page.evaluate(() => window.patina.ready);
  const cdp = await context.newCDPSession(page);
  await cdp.send("Network.enable");
  if (mbps > 0) {
    await cdp.send("Network.emulateNetworkConditions", {
      offline: false,
      latency: rtt,
      downloadThroughput: (mbps * 1e6) / 8,
      uploadThroughput: (20 * 1e6) / 8,
    });
  }
  await page.goto(`${url}/app/#project=${project}&slide=${slide}`);
  await page.waitForFunction(() => window.patina, null, { timeout: 120000 });
  await page.evaluate(() => window.patina.ready);
  // Wait for the slide and its detections.
  const t0 = Date.now();
  for (;;) {
    const s = await page.evaluate(() => window.patina.state());
    if (s.width && s.detections > 0) break;
    if (Date.now() - t0 > 300000) throw new Error("slide did not open");
    await page.waitForTimeout(500);
  }
  const openMs = Date.now() - t0;
  // Main-thread time by kind over the whole run, from a CPU profile:
  // wasm (the viewer's own code), js, gc, program (the browser's native
  // work, which in headless Chromium includes the software GPU, so it is
  // not what a laptop's GPU would cost) and idle.
  await cdp.send("Profiler.enable");
  await cdp.send("Profiler.setSamplingInterval", { interval: 1000 });
  await cdp.send("Profiler.start");
  await page.addScriptTag({ content: readFileSync(new URL("./pan-bench.js", import.meta.url), "utf8") });
  const report = await page.evaluate((o) => window.patinaPanBench(o), { zooms, speed });
  report.open_ms = openMs;
  const { profile } = await cdp.send("Profiler.stop");
  const kinds = {};
  const byId = new Map(profile.nodes.map((n) => [n.id, n]));
  const fns = {};
  const incl = {};
  const parent = new Map();
  profile.nodes.forEach((n) => (n.children || []).forEach((c) => parent.set(c, n)));
  profile.samples.forEach((id, i) => {
    const f = byId.get(id).callFrame;
    const ms = (profile.timeDeltas[i] || 0) / 1000;
    const name = f.functionName;
    const wasm = /^wasm-function|^\$/.test(name) || f.url.endsWith(".wasm");
    const kind = wasm ? "wasm"
      : ["(program)", "(idle)", "(garbage collector)"].includes(name) ? name.slice(1, -1)
      : "js";
    kinds[kind] = (kinds[kind] || 0) + ms;
    if (wasm) fns[name] = (fns[name] || 0) + ms;
    // Inclusive time: every wasm function on the sampled stack, once.
    const seen = new Set();
    for (let n = byId.get(id); n; n = parent.get(n.id)) {
      const fname = n.callFrame.functionName;
      if (n.callFrame.url.endsWith(".wasm") || /^wasm-function|^\$/.test(fname)) {
        if (!seen.has(fname)) {
          seen.add(fname);
          incl[fname] = (incl[fname] || 0) + ms;
        }
      }
    }
  });
  report.top_wasm_ms = Object.entries(fns)
    .sort((a, b) => b[1] - a[1])
    .slice(0, 15)
    .map(([k, v]) => `${Math.round(v)} ${k.slice(0, 100)}`);
  report.top_wasm_inclusive_ms = Object.entries(incl)
    .sort((a, b) => b[1] - a[1])
    .slice(0, 40)
    .map(([k, v]) => `${Math.round(v)} ${k.slice(0, 140)}`);
  report.main_thread_ms = Object.fromEntries(Object.entries(kinds).map(([k, v]) => [k, Math.round(v)]));
  report.network = mbps > 0 ? `${mbps} Mbit/s, ${rtt} ms` : "unthrottled";
  console.log(JSON.stringify(report, null, 1));
  await page.screenshot({ path: opt("shot", "/tmp/pan-bench.png") });
} finally {
  await browser.close();
}
