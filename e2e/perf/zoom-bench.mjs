// Run the zoom benchmark (zoom-bench.js) in headless Chromium against a
// server, at a laptop's screen size and a throttled network, and print the
// report as JSON.
//
//   node e2e/perf/zoom-bench.mjs URL TOKEN PROJECT SLIDE [--mbps 50] [--rtt 40]
//     [--center X,Y] [--width 1440 --height 900 --dpr 2]
//
// URL is the server, TOKEN an API token (for a one-time sign-in link), or
// - for a site anyone can view, such as https://patina.bio.
// e2e/perf/orion-server.sh starts a server with the ORION slide.
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
const { chromium } = createRequire(import.meta.url)("playwright");

const [url, token, project, slide, ...rest] = process.argv.slice(2);
if (!slide) {
  console.error("usage: zoom-bench.mjs URL TOKEN PROJECT SLIDE [options]");
  process.exit(2);
}
const opt = (name, def) => {
  const i = rest.indexOf(`--${name}`);
  return i >= 0 ? rest[i + 1] : def;
};
const mbps = Number(opt("mbps", "50"));
const rtt = Number(opt("rtt", "40"));
const center = opt("center", "18000,26000").split(",").map(Number);

// TOKEN "-": a site anyone can view (the view-only site), no sign-in.
const link =
  token === "-"
    ? { path: "/app/" }
    : await fetch(`${url}/api/v1/auth/sign-in-link`, {
        method: "POST",
        headers: { authorization: `Bearer ${token}` },
      }).then((r) => r.json());

const browser = await chromium.launch({
  args: ["--use-angle=swiftshader", "--enable-unsafe-swiftshader", "--ignore-gpu-blocklist"],
});
try {
  const context = await browser.newContext({
    viewport: { width: Number(opt("width", "1440")), height: Number(opt("height", "900")) },
    deviceScaleFactor: Number(opt("dpr", "2")),
  });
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
  await page.addScriptTag({ content: readFileSync(new URL("./zoom-bench.js", import.meta.url), "utf8") });
  const report = await page.evaluate((c) => window.patinaZoomBench({ center: c }), center);
  report.open_ms = openMs;
  const { profile } = await cdp.send("Profiler.stop");
  const kinds = {};
  const byId = new Map(profile.nodes.map((n) => [n.id, n]));
  profile.samples.forEach((id, i) => {
    const f = byId.get(id).callFrame;
    const name = f.functionName;
    const kind = /^wasm-function|^\$/.test(name) || f.url.endsWith(".wasm") ? "wasm"
      : ["(program)", "(idle)", "(garbage collector)"].includes(name) ? name.slice(1, -1)
      : "js";
    kinds[kind] = (kinds[kind] || 0) + (profile.timeDeltas[i] || 0) / 1000;
  });
  const fns = {};
  profile.samples.forEach((id, i) => {
    const f = byId.get(id).callFrame;
    if (f.url.endsWith(".wasm") || /^wasm-function|^\$/.test(f.functionName)) {
      fns[f.functionName] = (fns[f.functionName] || 0) + (profile.timeDeltas[i] || 0) / 1000;
    }
  });
  report.top_wasm_ms = Object.entries(fns)
    .sort((a, b) => b[1] - a[1])
    .slice(0, 15)
    .map(([k, v]) => `${Math.round(v)} ${k.slice(0, 100)}`);
  report.main_thread_ms = Object.fromEntries(Object.entries(kinds).map(([k, v]) => [k, Math.round(v)]));
  report.network = mbps > 0 ? `${mbps} Mbit/s, ${rtt} ms` : "unthrottled";
  console.log(JSON.stringify(report, null, 1));
  await page.screenshot({ path: opt("shot", "/tmp/zoom-bench.png") });
} finally {
  await browser.close();
}
