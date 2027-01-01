// The starting view when a slide opens in the browser: side panels
// collapsed, the whole slide fitted and centred in the visible canvas, the
// overview map small and in a corner. Starts its own throwaway
// `patina serve` (temporary data folder, random port), so nothing of yours
// is touched. Run from the repository root after `trunk build` in
// crates/patina-app and `cargo build -p patina-app`:
//
//   node e2e/overnight/start-view-web.mjs [path/to/patina] [path/to/dist] [SLIDE FILE ...]
//
// Without slide files it uses the generated demo and multiplex slides.
// Screenshots go to $OUT/shots/start-view-web-*.png (OUT defaults to
// test-data/overnight). Exits non-zero when a check fails.
import { spawn } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, join, resolve } from "node:path";
import { createRequire } from "node:module";
import { freePort } from "../port.mjs";

const require = createRequire(import.meta.url);
const { chromium } = require("playwright");

const bin = process.argv[2] || "target/debug/patina";
const dist = process.argv[3] || "crates/patina-app/dist";
const files = process.argv.slice(4);
const out = join(process.env.OUT || "test-data/overnight", "shots");
mkdirSync(out, { recursive: true });
const data = mkdtempSync(join(tmpdir(), "patina-start-view-"));
const port = await freePort();
const origin = `http://127.0.0.1:${port}`;
const SIZES = [
  [1280, 800],
  [1024, 768],
  [1600, 1000],
  [800, 1000],
];
// The rail of places.
const RAIL = 68;

const server = spawn(bin, ["serve", "--data", data, "--web", dist, "--addr", `127.0.0.1:${port}`], {
  stdio: ["ignore", "pipe", "inherit"],
});
const signInUrl = await new Promise((ok, fail) => {
  let buf = "";
  server.stdout.on("data", (d) => {
    buf += d;
    const m = buf.match(/Open Patina in a browser: (\S+)/);
    if (m && buf.includes("Patina server on")) ok(m[1]);
  });
  server.on("exit", (c) => fail(new Error(`patina serve exited with ${c}`)));
  setTimeout(() => fail(new Error("patina serve did not start")), 30000);
});
const token = readFileSync(join(data, "local-token"), "utf8").trim();
async function api(method, path, body) {
  const r = await fetch(origin + "/api/v1" + path, {
    method,
    headers: { authorization: `Bearer ${token}`, "content-type": "application/json" },
    body: body && JSON.stringify(body),
  });
  if (!r.ok) throw new Error(`${method} ${path}: ${r.status} ${await r.text()}`);
  return r.status === 204 ? null : r.json();
}
const project = await api("POST", "/projects", { name: "Starting view" });
const pid = project.id ?? project.info?.id;
const slides = [
  ["demo", "patina:demo"],
  ["multiplex", "patina:demo-multiplex"],
  ...files.map((f) => [basename(f).replace(/\.[^.]*$/, ""), resolve(f)]),
];
for (const s of slides) s.push((await api("POST", `/projects/${pid}/slides`, { name: s[0], uri: s[1] })).id);

const failures = [];
function check(cond, what) {
  console.log(`${cond ? "  ok  " : "  FAIL"} ${what}`);
  if (!cond) failures.push(what);
}
async function waitFor(page, fn, arg, timeout = 60000) {
  const end = Date.now() + timeout;
  while (Date.now() < end) {
    try {
      const v = await page.evaluate(fn, arg);
      if (v) return v;
    } catch {}
    await new Promise((r) => setTimeout(r, 200));
  }
  throw new Error("timed out");
}
/// The same checks as start_view.py, on the browser's `state.get`.
function checkView(st, label, w) {
  // The part of the canvas no card covers.
  const [cx0, cy0, cx1, cy1] = st.clear;
  const [x0, y0, x1, y1] = st.canvas;
  const [cw, ch] = [cx1 - cx0, cy1 - cy0];
  const z = st.zoom;
  const [dw, dh] = [st.width * z, st.height * z];
  const offX = (st.width / 2 - st.center[0]) * z + (x0 + x1 - cx0 - cx1) / 2;
  const offY = (st.height / 2 - st.center[1]) * z + (y0 + y1 - cy0 - cy1) / 2;
  check(Math.abs(offX) <= 2 && Math.abs(offY) <= 2, `${label}: slide centred (off by ${offX.toFixed(0)}, ${offY.toFixed(0)} pt)`);
  check(dw <= cw + 1 && dh <= ch + 1, `${label}: whole slide on screen (${dw.toFixed(0)}x${dh.toFixed(0)} in ${cw.toFixed(0)}x${ch.toFixed(0)})`);
  const fill = Math.max(dw / cw, dh / ch);
  check(fill >= 0.9, `${label}: slide fills the canvas along its long side (${Math.round(fill * 100)}%)`);
  check(x1 - x0 >= w - RAIL - 4, `${label}: canvas ${(x1 - x0).toFixed(0)} pt of a ${w} pt window`);
  const r = st.overview_rect;
  if (r) {
    check(r[0] >= cx0 - 1 && r[1] >= cy0 - 1 && r[2] <= cx1 + 1 && r[3] <= cy1 + 1, `${label}: overview inside the canvas`);
    const area = ((r[2] - r[0]) * (r[3] - r[1])) / (cw * ch);
    check(area <= 0.12, `${label}: overview covers ${Math.round(area * 100)}% of the canvas`);
  }
}

const browser = await chromium.launch({
  args: ["--use-angle=swiftshader", "--enable-unsafe-swiftshader", "--ignore-gpu-blocklist"],
});
try {
  const page = await (await browser.newContext({ viewport: { width: 1280, height: 800 } })).newPage();
  await page.goto(signInUrl);
  await page.waitForFunction(() => window.patina, null, { timeout: 120000 });
  await page.evaluate(() => window.patina.ready);
  await waitFor(page, async () => (await window.patina.run("server.list"))[0]?.signed_in);
  await page.evaluate(([o, p]) => window.patina.act("server.open-project", { server: o, project: p }), [origin, pid]);
  for (const [w, h] of SIZES) {
    await page.setViewportSize({ width: w, height: h });
    for (const [name, , id] of slides) {
      const label = `${name} at ${w}x${h}`;
      console.log(label);
      // Back to the project browser first, so every slide opens fresh.
      await page.evaluate(() => window.patina.act("project.browser"));
      await page.waitForTimeout(300);
      await page.evaluate((s) => window.patina.act("project.open-slide", { slide: s }), id);
      await waitFor(page, async (s) => {
        const st = await window.patina.state();
        return st.slide && st.project?.open_slide === s && !st.project.browser && st.zoom;
      }, id);
      await page.evaluate(() => window.patina.call("wait", {}));
      await page.waitForTimeout(500);
      const st = await page.evaluate(() => window.patina.state());
      const hidden = st.hidden_layers || [];
      check(hidden.includes("SlidePanel"), `${label}: the slide's details start folded`);
      checkView(st, label, w);
      await page.screenshot({ path: join(out, `start-view-web-${name}-${w}x${h}.png`) });
    }
  }
  // The window changes size with the view untouched: fit again.
  await page.setViewportSize({ width: 1000, height: 700 });
  await page.waitForTimeout(800);
  checkView(await page.evaluate(() => window.patina.state()), "resized to 1000x700", 1000);
} catch (e) {
  failures.push(String(e));
  console.error(e);
} finally {
  await browser.close();
  server.kill();
}
console.log(failures.length ? `${failures.length} failed` : "all starting-view checks passed");
process.exit(failures.length ? 1 : 0);
