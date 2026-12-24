// Stalls while a slide loads: open a slide and keep the view moving from
// the first moment (zooming in and out between the whole slide and cells
// drawn one by one, and panning), as a person does who doesn't wait for
// everything to arrive. Every frame is timed, and every main-thread task
// over 50 ms is listed with when it happened and the viewer's functions
// that took its time, from a CPU profile.
//
//   node e2e/perf/load-bench.mjs URL TOKEN PROJECT SLIDE [--seconds 60]
//     [--mbps 0] [--rtt 0] [--dist crates/patina-app/dist] [--gpu [--headed]]
//     [--width 1440 --height 900 --dpr 2] [--home]
//
// URL, TOKEN, --dist and --gpu are as for pan-bench.mjs. Function names
// need a build with data-wasm-opt="0" in index.html (--dist). The report
// says when the cells arrived, so a stall can be matched to a loading step.
// With --home, Home is opened at the end and the frames for 5 s after are
// reported as `home` (as clicking Home over an open slide).
import { existsSync, readFileSync } from "node:fs";
import { createRequire } from "node:module";
const { chromium } = createRequire(import.meta.url)("playwright");

const [url, token, project, slide, ...rest] = process.argv.slice(2);
if (!slide) {
  console.error("usage: load-bench.mjs URL TOKEN PROJECT SLIDE [options]");
  process.exit(2);
}
const opt = (name, def) => {
  const i = rest.indexOf(`--${name}`);
  return i >= 0 ? rest[i + 1] : def;
};
const seconds = Number(opt("seconds", "60"));
const mbps = Number(opt("mbps", "0"));
const rtt = Number(opt("rtt", "0"));
const gpu = rest.includes("--gpu");
const home = rest.includes("--home");

const link =
  token === "-"
    ? { path: "/app/" }
    : await fetch(`${url}/api/v1/auth/sign-in-link`, {
        method: "POST",
        headers: { authorization: `Bearer ${token}` },
      }).then((r) => r.json());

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
  // Sign in (and let the app start) on a page with no slide.
  await page.goto(url + link.path);
  await page.waitForFunction(() => window.patina, null, { timeout: 120000 });
  await page.evaluate(() => window.patina.ready);
  const cdp = await context.newCDPSession(page);
  await cdp.send("Network.enable");
  // Nothing cached: what a first visit costs.
  await cdp.send("Network.setCacheDisabled", { cacheDisabled: true });
  if (mbps > 0) {
    await cdp.send("Network.emulateNetworkConditions", {
      offline: false,
      latency: rtt,
      downloadThroughput: (mbps * 1e6) / 8,
      uploadThroughput: (20 * 1e6) / 8,
    });
  }
  await cdp.send("Profiler.enable");
  await cdp.send("Profiler.setSamplingInterval", { interval: 500 });
  await cdp.send("Profiler.start");
  const report = await page.evaluate(
    async ({ project, slide, seconds, home }) => {
      const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
      const t0 = performance.now();
      const long = [];
      const obs = new PerformanceObserver((l) =>
        l.getEntries().forEach((e) => long.push({ at_s: +((e.startTime - t0) / 1000).toFixed(2), ms: Math.round(e.duration) })),
      );
      try {
        obs.observe({ type: "longtask", buffered: false });
      } catch {}
      location.hash = `#project=${project}&slide=${slide}`;
      // Moves from the moment the slide has a size: the view is driven every
      // frame, whatever has or hasn't loaded.
      let st;
      for (;;) {
        st = await patina.state();
        if (st.width) break;
        await sleep(20);
      }
      const opened_s = (performance.now() - t0) / 1000;
      const W = st.width,
        H = st.height;
      const c = [W * 0.45, H * 0.5];
      // A script of moves: [seconds, from zoom, to zoom, pan screen points/s].
      const script = [
        [5, 0.02, 0.02, 300],
        [6, 0.02, 0.6, 0],
        [5, 0.6, 0.6, 400],
        [5, 0.6, 0.04, 0],
        [5, 0.04, 0.04, 300],
        [5, 0.04, 0.25, 150],
        [5, 0.25, 0.25, 400],
        [4, 0.25, 0.015, 0],
      ];
      const total = script.reduce((a, s) => a + s[0], 0);
      const dts = [];
      const events = [];
      let cellsAt = null;
      let tick = 0;
      await new Promise((resolve) => {
        let prev = performance.now();
        const start = prev;
        let busy = false;
        let x = c[0];
        function frame(now) {
          const dt = now - prev;
          dts.push([+((now - t0) / 1000).toFixed(3), +dt.toFixed(1)]);
          prev = now;
          const t = (now - start) / 1000;
          if (t >= seconds) return resolve();
          let u = t % total;
          let k = 0;
          while (u > script[k][0]) {
            u -= script[k][0];
            k++;
          }
          const [len, z0, z1, speed] = script[k];
          const zoom = z0 * Math.pow(z1 / z0, u / len);
          // Pan back and forth within the slide.
          x += (Math.sin(t * 0.7) >= 0 ? 1 : -1) * ((speed * Math.min(dt, 100)) / 1000 / zoom);
          x = Math.min(W * 0.8, Math.max(W * 0.2, x));
          if (!busy) {
            busy = true;
            patina.act("view.set", { center: [x, c[1]], zoom }).finally(() => (busy = false));
          }
          if (++tick % 30 === 0) {
            patina.state().then((s) => {
              if (cellsAt === null && s.detections > 0) {
                cellsAt = +((performance.now() - t0) / 1000).toFixed(2);
                events.push(["cells shown", cellsAt]);
              }
            });
          }
          requestAnimationFrame(frame);
        }
        requestAnimationFrame(frame);
      });
      // Home over the open slide, timed like the moves.
      let homeReport = null;
      if (home) {
        const hd = [];
        const ht0 = performance.now();
        let hprev = ht0;
        let answered = null;
        patina.act("go.home", {}).then(() => (answered = +((performance.now() - ht0) / 1000).toFixed(2)));
        await new Promise((resolve) => {
          function f(now) {
            hd.push(+(now - hprev).toFixed(1));
            hprev = now;
            if (now - ht0 > 5000) return resolve();
            requestAnimationFrame(f);
          }
          requestAnimationFrame(f);
        });
        events.push(["home", +((ht0 - t0) / 1000).toFixed(2)]);
        homeReport = {
          answered_s: answered,
          first_frame_ms: hd[0],
          worst_ms: Math.max(...hd),
          over_50ms: hd.filter((d) => d > 50).length,
          frozen_ms: Math.round(hd.filter((d) => d > 50).reduce((a, d) => a + d, 0)),
        };
      }
      obs.disconnect();
      const s = await patina.state();
      const ds = dts.map((d) => d[1]).sort((a, b) => a - b);
      const n = ds.length;
      return {
        ua: navigator.userAgent,
        opened_s: +opened_s.toFixed(2),
        cells_shown_s: cellsAt,
        detections: s.detections,
        frames: n,
        fps: +(n / seconds).toFixed(1),
        p50_ms: ds[n >> 1],
        p95_ms: ds[Math.floor(n * 0.95)],
        p99_ms: ds[Math.floor(n * 0.99)],
        over_50ms: ds.filter((d) => d > 50).length,
        over_100ms: ds.filter((d) => d > 100).length,
        frozen_ms: Math.round(ds.filter((d) => d > 50).reduce((a, d) => a + d, 0)),
        worst_frames: [...dts].sort((a, b) => b[1] - a[1]).slice(0, 15),
        long_tasks: long.sort((a, b) => b.ms - a.ms).slice(0, 20),
        events,
        home: homeReport,
      };
    },
    { project, slide, seconds, home },
  );
  const { profile } = await cdp.send("Profiler.stop");
  // Main-thread tasks from the profile: runs of busy samples. For each
  // over 50 ms, the viewer functions (patina_*) that took most of it.
  const byId = new Map(profile.nodes.map((n) => [n.id, n]));
  const parent = new Map();
  profile.nodes.forEach((n) => (n.children || []).forEach((c) => parent.set(c, n)));
  const tasks = [];
  let cur = null;
  let t = profile.startTime;
  profile.samples.forEach((id, i) => {
    t += profile.timeDeltas[i] || 0;
    const name = byId.get(id).callFrame.functionName;
    const idle = name === "(idle)";
    if (!idle) {
      if (!cur || t - cur.end > 2000) {
        cur = { start: t, end: t, fns: {} };
        tasks.push(cur);
      }
      const dt = (profile.timeDeltas[i] || 0) / 1000;
      cur.end = t;
      const seen = new Set();
      for (let n = byId.get(id); n; n = parent.get(n.id)) {
        const f = n.callFrame.functionName;
        if (/patina|image|Detections|decode|json|serde|XmlHttp/.test(f) && !seen.has(f)) {
          seen.add(f);
          cur.fns[f] = (cur.fns[f] || 0) + dt;
        }
      }
    }
  });
  const shorten = (f) =>
    f.replace(/\[[0-9a-f]{16}\]/g, "").replace(/<|>/g, "").slice(0, 120);
  report.stalls = tasks
    .map((k) => ({ ms: (k.end - k.start) / 1000, k }))
    .filter((x) => x.ms > 50)
    .sort((a, b) => b.ms - a.ms)
    .slice(0, 15)
    .map(({ ms, k }) => ({
      ms: Math.round(ms),
      at_s: +((k.start - profile.startTime) / 1e6).toFixed(2),
      top: Object.entries(k.fns)
        .sort((a, b) => b[1] - a[1])
        .slice(0, 8)
        .map(([f, v]) => `${Math.round(v)} ${shorten(f)}`),
    }));
  report.network = mbps > 0 ? `${mbps} Mbit/s, ${rtt} ms` : "unthrottled";
  console.log(JSON.stringify(report, null, 1));
  await page.screenshot({ path: opt("shot", "/tmp/load-bench.png") });
} finally {
  await browser.close();
}
