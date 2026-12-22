// Radiology on the view-only site (patina.bio), end to end, as a visitor
// uses it: the front page's patient cards, the scans they open (read from
// the Imaging Data Commons' public bucket by the browser itself), and the
// H&E slide of the same patient, at a laptop and a phone size. The site is
// the real Worker over a published snapshot in a folder, with /app/ laid
// out by deploy/cloudflare/scripts/app.sh.
//
//   scripts/build-web.sh && cargo build -p patina-server -p patina-app
//   scripts/showcase.sh SNAPSHOT --tiles --tile-levels 4    (or an older one;
//                          it must hold the tcga-rad-path projects)
//   node e2e/radiology/site.mjs SNAPSHOT [crates/patina-app/dist]
//
// It checks that every scan opens on its slice, that all of its slices
// load, and that the pixels the browser draws for the slice are those the
// desktop app draws from the same files on disk. Then speed, on a
// simulated 50 Mbit/s line and an empty cache (--mbit N): time to the first
// slice, fast scrolling to both ends and back while the series still loads
// and again once it has, toggling the corner text, and the data used.
//
// Screenshots go to e2e-out/radiology-site-*.png. Exits non-zero on a
// failed check. Frame rates here are a software renderer's.
import { execFileSync, spawnSync } from "node:child_process";
import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { extname, join, resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { launchArgs, seriesState, until } from "./server.mjs";

const { chromium, devices } = createRequire(import.meta.url)("playwright");
const args = process.argv.slice(2);
const at = args.indexOf("--mbit");
const mbit = at < 0 ? 50 : Number(args.splice(at, 2)[1]);
// --part laptop, phone or speed runs that part alone; the first two can run
// side by side, speed should have the machine to itself.
const pi = args.indexOf("--part");
const part = pi < 0 ? null : args.splice(pi, 2)[1];
const wanted = (p) => !part || part === p;
const snap = args[0];
const dist = args[1] || "crates/patina-app/dist";
if (!snap || !existsSync(join(snap, "current.json"))) {
  console.error("usage: node e2e/radiology/site.mjs SNAPSHOT [DIST] [--mbit 50] [--part laptop|phone|speed]");
  process.exit(2);
}
const out = "e2e-out";
mkdirSync(out, { recursive: true });
const failures = [];
const check = (ok, what) => {
  if (!ok) failures.push(what);
  console.log(`${ok ? "ok  " : "FAIL"} ${what}`);
};
const { studies } = JSON.parse(readFileSync("deploy/cloudflare/public/radiology/studies.json", "utf8"));

// ---- the site ----
const work = mkdtempSync(join(tmpdir(), "patina-radiology-site-"));
const site = join(work, "site");
cpSync("deploy/cloudflare/public", site, { recursive: true });
execFileSync("deploy/cloudflare/scripts/app.sh", [dist, join(site, "app")], { stdio: "inherit" });
const file = (dir, path) => {
  const p = resolve(dir, "." + path);
  return p.startsWith(resolve(dir) + "/") && existsSync(p) && statSync(p).isFile() ? readFileSync(p) : null;
};
const bucket = {
  async get(key) {
    const b = file(snap, "/" + key);
    return b && {
      httpMetadata: {},
      arrayBuffer: async () => b.buffer.slice(b.byteOffset, b.byteOffset + b.length),
      text: async () => b.toString("utf8"),
      body: new Blob([b]).stream(),
    };
  },
  async put() {},
};
const TYPES = { ".html": "text/html", ".js": "text/javascript", ".css": "text/css", ".wasm": "application/wasm", ".svg": "image/svg+xml", ".jpg": "image/jpeg", ".png": "image/png", ".json": "application/json" };
const env = {
  SNAPSHOT: bucket,
  TILES: bucket,
  ASSETS: {
    async fetch(request) {
      let path = decodeURIComponent(new URL(request.url).pathname);
      if (path.endsWith("/")) path += "index.html";
      const b = file(site, path);
      return b
        ? new Response(b, { headers: { "content-type": TYPES[extname(path)] ?? "application/octet-stream" } })
        : new Response("not found", { status: 404 });
    },
  },
};
const worker = (await import(pathToFileURL(resolve("deploy/cloudflare/src/worker.js")).href)).default;
const http = createServer(async (req, res) => {
  try {
    const body = req.method === "GET" || req.method === "HEAD" ? undefined : req;
    const request = new Request(origin + req.url, { method: req.method, headers: req.headers, body, duplex: "half" });
    const r = await worker.fetch(request, env, { waitUntil: (p) => p?.catch?.(() => {}) });
    res.writeHead(r.status, Object.fromEntries(r.headers));
    res.end(Buffer.from(await r.arrayBuffer()));
  } catch (e) {
    res.writeHead(500).end(String(e));
  }
});
await new Promise((ok) => http.listen(0, "127.0.0.1", ok));
const origin = `http://127.0.0.1:${http.address().port}`;

// ---- the browser ----
const proxy = process.env.HTTPS_PROXY ? { server: process.env.HTTPS_PROXY, bypass: "127.0.0.1" } : undefined;
const browser = await chromium.launch({ args: launchArgs, proxy });
async function visitor(options) {
  const context = await browser.newContext(options);
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  page.on("response", (r) => {
    if (r.status() >= 400) console.log(`     [${r.status()}] ${r.request().method()} ${r.url().replace(origin, "")}`);
  });
  return { context, page, errors };
}
const shot = (page, name) => page.screenshot({ path: join(out, `radiology-site-${name}.png`) });
const act = (page, id, a = {}) => page.evaluate(([id, a]) => window.patina.act(id, a), [id, a]);
const noSideways = (page) => page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1);

/// The desktop app's rendering of one slice of a series through window `w`,
/// from files on disk.
async function desktop(uuid, slice, w) {
  const S3 = "https://idc-open-data.s3.amazonaws.com";
  const dir = join(work, uuid);
  mkdirSync(dir);
  const xml = await (await fetch(`${S3}/?list-type=2&prefix=${uuid}/`)).text();
  const keys = [...xml.matchAll(/<Key>([\w./-]+\.dcm)<\/Key>/g)].map((m) => m[1]);
  await Promise.all(
    Array.from({ length: 16 }, async () => {
      for (let k; (k = keys.pop()); ) {
        const r = await fetch(`${S3}/${k}`);
        if (!r.ok) throw new Error(`${k}: ${r.status}`);
        writeFileSync(join(dir, k.split("/")[1]), Buffer.from(await r.arrayBuffer()));
      }
    }),
  );
  const script = join(work, `${uuid}.txt`);
  writeFileSync(script, `run series.open {"path": ${JSON.stringify(dir)}}\nwait\nrun series.window ${JSON.stringify(w)}\nrun series.rendered {"slice": ${slice}}\n`);
  const r = spawnSync(process.env.PATINA_BIN || "target/debug/patina", ["--headless", "--size", "1000x700", "--automation", script], {
    encoding: "utf8",
    env: { ...process.env, PATINA_CONFIG_DIR: join(work, "config") },
    timeout: 600000,
  });
  const line = r.stdout.split("\n").find((l) => l.startsWith("{") && l.includes("fnv1a"));
  if (!line) throw new Error(`the desktop rendered nothing: ${r.stderr.slice(-400)}`);
  return JSON.parse(line);
}

/// Scroll with the wheel, a notch every 16 ms, to one end, the other and
/// back to the middle, noting on every frame whether the slice asked for is
/// the one on screen.
async function sweep(page) {
  const box = await page.locator("canvas#patina").boundingBox();
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
  await page.evaluate(() => {
    const w = (window.__sweep = { on: true, frames: 0, waiting: 0, longest: 0, wait: 0, gaps: [], seen: new Set(), off: [], at: null });
    let last = performance.now();
    const tick = (now) => {
      if (!w.on) return;
      const dt = now - last;
      last = now;
      const s = window.patina.page().series;
      w.frames++;
      w.gaps.push(dt);
      // Which slice the picture is of: the last one shown, in a viewer that
      // does not say.
      if (s.shown) w.at = s.slice;
      const at = s.showing ?? w.at;
      if (at !== null) w.off.push(Math.abs(at - s.slice));
      if (s.shown) {
        w.seen.add(s.slice);
        w.wait = 0;
      } else {
        w.waiting += dt;
        w.wait += dt;
        w.longest = Math.max(w.longest, w.wait);
      }
      requestAnimationFrame(tick);
    };
    requestAnimationFrame(tick);
  });
  const t0 = Date.now();
  const go = async (dy, there) => {
    for (let i = 0; i < 2000; i++) {
      await page.mouse.wheel(0, dy);
      await page.waitForTimeout(16);
      if (i % 5 === 0 && there(await seriesState(page))) return;
    }
    throw new Error("the wheel did not reach the end of the series");
  };
  await go(120, (s) => s.slice === s.slices - 1);
  await go(-120, (s) => s.slice === 0);
  await go(120, (s) => s.slice >= s.slices >> 1);
  const ms = Date.now() - t0;
  const r = await page.evaluate(() => {
    const w = window.__sweep;
    w.on = false;
    w.gaps.sort((a, b) => a - b);
    w.off.sort((a, b) => a - b);
    return {
      waiting: Math.round(w.waiting), longest: Math.round(w.longest), seen: w.seen.size,
      off50: w.off[w.off.length >> 1], off95: w.off[Math.floor(w.off.length * 0.95)], offWorst: w.off.at(-1),
      p50: Math.round(w.gaps[w.gaps.length >> 1]), p95: Math.round(w.gaps[Math.floor(w.gaps.length * 0.95)]), worst: Math.round(w.gaps.at(-1)),
    };
  });
  return { ms, ...r };
}

try {
  // ---- every card and every scan, at both sizes ----
  for (const [size, options] of [["laptop", { viewport: { width: 1280, height: 800 } }], ["phone", devices["Pixel 7"]]]) {
    if (!wanted(size)) continue;
    console.log(`---- ${size}`);
    for (const c of studies) {
      for (const s of c.series) {
        const { context, page, errors } = await visitor(options);
        await page.goto(origin + "/");
        const link = page.getByRole("link", { name: `Open the ${s.label} (${c.title})` });
        await link.waitFor({ timeout: 20000 });
        const t0 = Date.now();
        await (options.hasTouch ? link.tap() : link.click());
        await until(page, () => window.patina?.page?.()?.series?.shown, null, 60000);
        const ms = Date.now() - t0;
        let st = await seriesState(page);
        check(st.slice === s.slice && st.slices === s.slices, `${c.title} ${s.label}: the card opens slice ${st.slice + 1} of ${st.slices} (${ms} ms)`);
        if (s.window) check(st.window.join() === s.window.join(), `${c.title} ${s.label}: opens with the card's window (${st.window})`);
        await until(page, () => window.patina.page().series.done, null, 120000);
        st = await seriesState(page);
        check(st.loaded === s.slices, `${c.title} ${s.label}: every slice loads (${st.loaded})`);
        check(await noSideways(page), `${c.title} ${s.label}: no sideways scroll`);
        await shot(page, `${size}-${s.id.slice(0, 8)}`);
        if (size === "laptop") {
          const web = await act(page, "series.rendered", { slice: s.slice });
          const disk = await desktop(s.id, s.slice, web.window);
          check(web.fnv1a === disk.fnv1a && web.width === disk.width, `${c.title} ${s.label}: same pixels as the desktop app (${web.fnv1a}, window ${web.window.width}/${web.window.center}; desktop ${disk.fnv1a}, ${disk.window.width}/${disk.window.center})`);
        }
        check(errors.length === 0, `${c.title} ${s.label}: no page errors (${errors.join("; ")})`);
        await context.close();
      }
      // The same patient's slide.
      const { context, page, errors } = await visitor(options);
      await page.goto(origin + "/");
      const link = page.getByRole("link", { name: `Open the H&E slide (${c.title})` });
      await (options.hasTouch ? link.tap() : link.click());
      const slide = await until(page, () => window.patina?.page?.()?.slide ?? null, null, 60000).catch(() => null);
      check(!!slide, `${c.title}: the card opens the H&E slide`);
      await page.waitForTimeout(3000);
      await shot(page, `${size}-slide-${c.project.slice(0, 8)}`);
      check(errors.length === 0, `${c.title} slide: no page errors (${errors.join("; ")})`);
      await context.close();
    }
  }

  // ---- speed, on the largest series ----
  if (wanted("speed")) {
    const big = studies.flatMap((c) => c.series.map((s) => ({ ...s, title: c.title }))).sort((a, b) => b.slices - a.slices)[0];
    console.log(`---- speed: ${big.title} ${big.label}, ${big.slices} slices, ${mbit} Mbit/s, empty cache`);
    const { context, page } = await visitor({ viewport: { width: 1280, height: 800 } });
    const slow = async (context, page) => {
      const cdp = await context.newCDPSession(page);
      await cdp.send("Network.enable");
      await cdp.send("Network.emulateNetworkConditions", { offline: false, latency: 20, downloadThroughput: (mbit * 1e6) / 8, uploadThroughput: 1e6 });
      return cdp;
    };
    const cdp = await slow(context, page);
    let idc = 0;
    const from = new Map();
    cdp.on("Network.requestWillBeSent", (e) => from.set(e.requestId, e.request.url));
    cdp.on("Network.loadingFinished", (e) => {
      if (from.get(e.requestId)?.includes("idc-open-data")) idc += e.encodedDataLength;
    });
    const t0 = Date.now();
    await page.goto(`${origin}/app/#radiology=idc:${big.id}&slice=${big.slice}`);
    await until(page, () => window.patina?.page?.()?.series?.shown, null, 120000);
    console.log(`     first slice ${Date.now() - t0} ms after the link, app download included`);
    const say = (name, r) =>
      console.log(`     ${name}: ${r.ms} ms, ${r.seen} slices drawn, waiting for a slice ${r.waiting} ms in all, ${r.longest} ms at most; picture off by ${r.off50} slices (median), ${r.off95} (p95), ${r.offWorst} (worst); frame p50 ${r.p50}, p95 ${r.p95}, worst ${r.worst} ms`);
    say("fast scroll while loading", await sweep(page));
    await until(page, () => window.patina.page().series.done, null, 180000);
    console.log(`     whole series ${Date.now() - t0} ms after the link, ${(idc / 1e6).toFixed(1)} MB from IDC`);
    const loaded = idc;
    const r = await sweep(page);
    say("fast scroll once loaded", r);
    check(r.longest < 100, `once loaded, scrolling never waits for a slice (${r.longest} ms at most)`);
    check(idc === loaded, `scrolling a loaded series downloads nothing more (${idc - loaded} bytes)`);
    const button = page.getByRole("button", { name: "Overlay", exact: true });
    const toggles = [];
    for (let i = 0; i < 20; i++) {
      const was = (await seriesState(page)).overlay;
      const t = Date.now();
      await button.click();
      await until(page, (was) => window.patina.page().series.overlay !== was, was, 5000);
      toggles.push(Date.now() - t);
    }
    toggles.sort((a, b) => a - b);
    console.log(`     corner text on and off 20 times: median ${toggles[10]} ms, worst ${toggles.at(-1)} ms`);
    check((await seriesState(page)).shown, "the slice is still on screen after the toggles");
    await context.close();

    // A jump to a slice not loaded yet: the nearest one stands in, and says so.
    const phone = await visitor(devices["Pixel 7"]);
    await slow(phone.context, phone.page);
    await phone.page.goto(`${origin}/app/#radiology=idc:${big.id}&slice=${big.slice}`);
    await until(phone.page, () => window.patina?.page?.()?.series?.loaded > 8, null, 120000);
    await act(phone.page, "series.slice", { index: big.slices - 5 });
    const stood = await until(phone.page, () => {
      const s = window.patina.page().series;
      return s.showing !== null && s.showing !== s.slice && { slice: s.slice, showing: s.showing };
    }, null, 3000).catch(() => null);
    await shot(phone.page, "phone-stand-in");
    check(!!stood, `while slice ${big.slices - 4} loads another stands in (${stood && stood.showing + 1})`);
    await until(phone.page, () => window.patina.page().series.shown, null, 20000);
    check(true, "and gives way to it");
    await phone.context.close();
  }
} finally {
  await browser.close();
  http.close();
}
if (failures.length) {
  console.error(`${failures.length} checks failed`);
  process.exit(1);
}
console.log("all radiology site checks passed");
