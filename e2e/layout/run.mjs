// Layout and function checks of the web app at laptop and phone sizes, on
// the synthetic data (scripts/make-synthetic-data.mjs), in headless
// Chromium. Meant for cloud sessions and CI alike: no GPU, no downloads.
//
//   node e2e/layout/run.mjs [--quick] [--sizes laptop,phone] [--only NAME]
//                           [--server target/debug/patina-server] [--no-flows]
//                           [--web crates/patina-app/dist]
//
// For each window size it signs in through the HTML form, then walks the
// key screens: the landing page, sign-in, Home, then a project and a slide in
// the HTML shell (/app/, where Home's cards lead), then the classic viewer
// (/app/classic.html): the project browser, a 20-channel slide with 490,000
// cells (panels shut and open) and the H&E slide with its annotations. On
// each HTML screen it runs the layout lint
// (e2e/layout/lint.mjs: sideways scrolling, clipped, off-screen and
// overlapping text, small tap targets); the wasm canvas cannot be read that
// way, so viewer screens get window.patina checks and a screenshot.
// Functional flows (open, channels, annotate and save, address bar, sign
// out) run once, at the first size given, in the classic viewer; --no-flows
// leaves them out.
//
// Out: e2e-out/layout/ with a PNG per screen and size, report.json,
// report.md, and index.html, a contact sheet to look over in one go.
// Exits 1 if any error-level problem or flow failed; warnings do not fail.
// --quick skips the 490,000-cell slide (about a minute less).
import { spawn, spawnSync } from "node:child_process";
import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { lintPage } from "./lint.mjs";
import { freePort } from "../port.mjs";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
const { chromium } = createRequire(import.meta.url)("playwright");
const args = process.argv.slice(2);
const opt = (name, dflt) => {
  const i = args.indexOf(name);
  return i >= 0 ? args[i + 1] : dflt;
};
const quick = args.includes("--quick");
const only = opt("--only");
const serverBin = resolve(root, opt("--server", process.env.PATINA_SERVER || "target/debug/patina-server"));
const web = resolve(root, opt("--web", "crates/patina-app/dist"));
const out = resolve(root, opt("--out", "e2e-out/layout"));
const SIZES = {
  laptop: { viewport: { width: 1366, height: 768 } },
  wide: { viewport: { width: 1920, height: 1080 } },
  tablet: { viewport: { width: 820, height: 1180 }, isMobile: true, hasTouch: true },
  phone: { viewport: { width: 390, height: 844 }, isMobile: true, hasTouch: true },
};
const sizes = opt("--sizes", "laptop,phone").split(",");
for (const s of sizes) if (!SIZES[s]) throw new Error(`unknown size ${s}; use ${Object.keys(SIZES).join(", ")}`);

// ---- data ----
const synth = join(root, "test-data/synthetic");
const made = spawnSync("node", [join(root, "scripts/make-synthetic-data.mjs"), "--server", serverBin], { stdio: "inherit" });
if (made.status !== 0) process.exit(1);
const seed = JSON.parse(readFileSync(join(synth, "seed.json"), "utf8"));
const data = mkdtempSync(join(tmpdir(), "patina-layout-"));
cpSync(join(synth, "server"), data, { recursive: true });
rmSync(out, { recursive: true, force: true });
mkdirSync(out, { recursive: true });

// ---- server ----
const port = await freePort();
const origin = `http://127.0.0.1:${port}`;
const CLASSIC = `${origin}/app/classic.html`;
const server = spawn(serverBin, ["--data", data, "--web", web, "--addr", `127.0.0.1:${port}`, "--no-docs", "--name", "Synthetic Lab"], {
  stdio: ["ignore", "pipe", "pipe"],
});
let serverLog = "";
server.stdout.on("data", (d) => (serverLog += d));
server.stderr.on("data", (d) => (serverLog += d));
await new Promise((ok, fail) => {
  const t = setInterval(() => serverLog.includes("Patina server on") && (clearInterval(t), ok()), 100);
  server.on("exit", (c) => fail(new Error(`patina-server exited ${c}\n${serverLog}`)));
  setTimeout(() => fail(new Error("patina-server did not start")), 60000);
});

// ---- results ----
const screens = []; // { size, name, file, problems, ms, note }
const flows = []; // { name, ok, ms, detail }
const t0 = Date.now();
async function shot(page, size, name, { lint = true, touch = false, note } = {}) {
  const file = `${name}-${size}.png`;
  await page.screenshot({ path: join(out, file), fullPage: lint });
  const problems = lint ? await lintPage(page, { touch }) : [];
  screens.push({ size, name, file, problems, note });
  const errs = problems.filter((p) => p.level === "error").length;
  console.log(`  ${name} @ ${size}: ${errs} errors, ${problems.length - errs} warnings`);
}
async function flow(name, fn) {
  if (only && !name.includes(only)) return;
  const t = Date.now();
  try {
    const detail = await fn();
    flows.push({ name, ok: true, ms: Date.now() - t, detail: detail ?? "" });
    console.log(`  ok   ${name} (${Date.now() - t} ms)${detail ? `: ${detail}` : ""}`);
  } catch (e) {
    flows.push({ name, ok: false, ms: Date.now() - t, detail: String(e.message || e).slice(0, 600) });
    console.log(`  FAIL ${name}: ${e.message}`);
  }
}
function check(cond, what) {
  if (!cond) throw new Error(what);
}
/// Poll an async function in the page until it returns something truthy.
async function waitFor(page, fn, arg, timeout = 60000) {
  const end = Date.now() + timeout;
  let last;
  while (Date.now() < end) {
    try {
      last = await page.evaluate(fn, arg);
      if (last) return last;
    } catch (e) {
      last = e;
    }
    await new Promise((r) => setTimeout(r, 250));
  }
  throw new Error(`timed out${last instanceof Error ? `: ${last.message}` : ""}`);
}
const settle = (page) => page.evaluate(() => window.patina.call("wait"));
const state = (page) => page.evaluate(() => window.patina.state());
async function appReady(page) {
  await page.waitForFunction(() => window.patina, null, { timeout: 180000 });
  await page.evaluate(() => window.patina.ready);
  await waitFor(page, async () => (await window.patina.run("server.list"))[0]?.signed_in, undefined, 120000);
}
async function openSlide(page, slide) {
  await page.evaluate(([o, p]) => window.patina.act("server.open-project", { server: o, project: p }), [origin, seed.main.project]);
  await page.evaluate((s) => window.patina.act("project.open-slide", { slide: s }), slide);
  await settle(page);
}

const browser = await chromium.launch({ args: ["--use-angle=swiftshader", "--enable-unsafe-swiftshader", "--ignore-gpu-blocklist"] });
const pageErrors = [];
try {
  for (const size of sizes) {
    console.log(`== ${size} (${SIZES[size].viewport.width} x ${SIZES[size].viewport.height})`);
    const touch = !!SIZES[size].hasTouch;
    const ctx = await browser.newContext({ ...SIZES[size], deviceScaleFactor: 1 });
    const page = await ctx.newPage();
    page.on("pageerror", (e) => pageErrors.push(`${size}: ${e}`));
    page.on("console", (m) => m.type() === "error" && !/favicon|401/.test(m.text()) && pageErrors.push(`${size}: ${m.text()}`));

    try {
    await page.goto(origin + "/");
    await shot(page, size, "landing", { touch });
    await page.goto(origin + "/sign-in");
    await shot(page, size, "sign-in", { touch });

    await flow(`${size}: sign in with the form`, async () => {
      await page.fill('input[autocomplete="username"]', "tester");
      await page.fill('input[autocomplete="current-password"]', seed.users.tester);
      await Promise.all([page.waitForURL((u) => u.pathname !== "/sign-in", { timeout: 30000 }), page.click('form[action="/sign-in"] button[type="submit"]')]);
      return new URL(page.url()).pathname;
    });

    await page.goto(origin + "/home");
    await shot(page, size, "home", { touch });
    await flow(`${size}: Home lists every project`, async () => {
      const text = await page.textContent("main");
      const missing = seed.projects.filter((p) => !text.includes(p.name.slice(0, 40)));
      check(missing.length === 0, `missing ${missing.length}: ${missing.slice(0, 3).map((p) => p.name).join("; ")}`);
      return `${seed.projects.length} projects`;
    });

    // The HTML shell, from Home's project card, as a person gets there.
    await flow(`${size}: a project and its H&E slide in the shell`, async () => {
      await Promise.all([page.waitForURL((u) => u.pathname === "/app/", { timeout: 30000 }), page.click(`a[href$="#project=${seed.main.project}"]`)]);
      const link = page.locator(`a.tile[href$="/slides/${seed.main.he}"]`);
      await link.waitFor({ timeout: 60000 });
      await page.waitForLoadState("networkidle").catch(() => {});
      await shot(page, size, "shell-project", { touch });
      const t = Date.now();
      await link.click();
      await waitFor(page, () => window.patina?.page?.()?.place?.slide_name, undefined, 180000);
      await settle(page);
      await shot(page, size, "shell-slide", { touch, note: `slide shown ${Date.now() - t} ms after the click` });
    });

    // The classic viewer, which draws everything on its canvas.
    let t = Date.now();
    await page.goto(`${CLASSIC}#project=${seed.main.project}`);
    await appReady(page);
    await waitFor(page, async () => (await window.patina.page?.())?.mode !== undefined || (await window.patina.state()) !== null);
    await settle(page);
    const appMs = Date.now() - t;
    await shot(page, size, "project", { touch, note: `viewer ready after ${appMs} ms` });
    await shot(page, size, "project-canvas", { lint: false });

    const slides = quick ? [["he", seed.main.he]] : [["mif", seed.main.mif], ["he", seed.main.he]];
    for (const [key, id] of slides) {
      t = Date.now();
      await openSlide(page, id);
      const s = await state(page);
      await shot(page, size, `viewer-${key}`, { touch, note: `${s.detections ?? 0} cells, open ${Date.now() - t} ms` });
      // Every side panel open at once: the tightest the viewer gets.
      for (const c of ["view.annotation-panel", "view.slide-panel", "image.adjust-panel"]) await page.evaluate((c) => window.patina.run(c), c);
      await settle(page);
      await shot(page, size, `viewer-${key}-panels`, { touch });
      for (const c of ["view.annotation-panel", "view.slide-panel", "image.adjust-panel"]) await page.evaluate((c) => window.patina.run(c), c);
      await settle(page);
    }

    await flow(`${size}: the canvas fills the window below the header`, async () => {
      const f = await page.evaluate(() => {
        const c = document.getElementById("patina").getBoundingClientRect();
        const h = document.querySelector("header.top.app")?.getBoundingClientRect();
        return { top: c.top, bottom: c.bottom, left: c.left, right: c.right, header: h?.bottom ?? 0, vw: innerWidth, vh: innerHeight, sx: document.scrollingElement.scrollWidth, sy: document.scrollingElement.scrollHeight };
      });
      check(f.left <= 1 && f.right >= f.vw - 1, `canvas x ${f.left}..${f.right} of ${f.vw}`);
      check(f.top >= f.header - 1 && f.bottom >= f.vh - 1, `canvas y ${f.top}..${f.bottom}, header ends ${f.header}, window ${f.vh}`);
      check(f.sx <= f.vw + 1 && f.sy <= f.vh + 1, `page scrolls: ${f.sx} x ${f.sy}`);
    });

    if (size === sizes[0] && !args.includes("--no-flows")) await functionalFlows(page);
    } catch (e) {
      flows.push({ name: `${size}: walking the screens`, ok: false, ms: 0, detail: String(e.message || e).slice(0, 600) });
      console.log(`  FAIL ${size}: ${e.message}`);
      await page.screenshot({ path: join(out, `failed-${size}.png`) }).catch(() => {});
    }
    await ctx.close();
  }
} finally {
  await browser.close();
  server.kill("SIGTERM");
}

async function functionalFlows(page) {
  console.log("== flows");
  await page.goto(CLASSIC);
  await appReady(page);
  const id = quick ? seed.main.he : seed.main.mif;
  const annotationsOnServer = async () =>
    (await (await page.request.get(`${origin}/api/v1/projects/${seed.main.project}/slides/${id}/annotations`)).json()).features.features.length;

  await flow("open the big slide and its cells", async () => {
    const t = Date.now();
    await openSlide(page, id);
    const s = await waitFor(page, async () => {
      const s = await window.patina.state();
      return s.detections > 0 && s;
    }, undefined, 180000);
    return `${s.detections} cells, ${s.channels?.length ?? 0} channels, ${Date.now() - t} ms`;
  });

  if (!quick)
    await flow("channels: hide one and show it again", async () => {
      await page.evaluate(() => window.patina.run("image.set-channel", { index: 1, visible: false }));
      const off = (await state(page)).channels[1];
      check(off && off.visible === false, `channel 1 still shown: ${JSON.stringify(off)}`);
      await page.evaluate(() => window.patina.run("image.set-channel", { index: 1, visible: true }));
      check((await state(page)).channels[1].visible === true, "channel 1 did not come back");
      return off.name;
    });

  await flow("annotate, and it reaches the server", async () => {
    const before = await annotationsOnServer();
    const added = await page.evaluate(() =>
      window.patina.run("objects.add", { geometry: { type: "Polygon", coordinates: [[[1000, 1000], [6000, 1000], [6000, 4000], [1000, 1000]]] }, class: "Tumor", name: "Added by the layout run" }),
    );
    check(added, "objects.add returned nothing");
    // Closing the project saves what is unsaved, as leaving the page does.
    await page.evaluate(() => window.patina.act("project.close"));
    let after = before;
    for (let i = 0; i < 100 && after === before; i++) {
      await new Promise((r) => setTimeout(r, 200));
      after = await annotationsOnServer();
    }
    check(after === before + 1, `server has ${after}, had ${before}`);
    await openSlide(page, id);
    return `${before} -> ${after}`;
  });

  await flow("the address bar follows the view, and reload returns to it", async () => {
    await page.evaluate(() => window.patina.act("view.set", { center: [20000, 15000], zoom: 0.1 }));
    await page.waitForFunction(() => /view=20000,15000,0\.1/.test(location.hash), null, { timeout: 10000 });
    await page.reload();
    await appReady(page);
    const s = await waitFor(page, async () => {
      const s = await window.patina.state();
      return s.slide && Math.abs(s.center[0] - 20000) < 2 && s;
    }, undefined, 120000);
    return `back at ${s.center.map(Math.round)}`;
  });

  await flow("a member sees the group's projects only", async () => {
    const r = await fetch(origin + "/api/v1/auth/login", { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ login: "reader", password: seed.users.reader, client: "layout" }) });
    const { token } = await r.json();
    const list = await (await fetch(origin + "/api/v1/projects", { headers: { authorization: `Bearer ${token}` } })).json();
    check(list.length > 0 && list.length < seed.projects.length, `reader sees ${list.length} of ${seed.projects.length}`);
    return `${list.length} of ${seed.projects.length}`;
  });

  await flow("sign out from the header strip", async () => {
    await page.waitForSelector("header.top.app button");
    await Promise.all([page.waitForURL((u) => u.pathname === "/", { timeout: 30000 }), page.click("header.top.app button")]);
    check((await page.request.get(origin + "/api/v1/me")).status() === 401, "still signed in");
  });
}

// ---- report ----
const errors = screens.flatMap((s) => s.problems.filter((p) => p.level === "error").map((p) => ({ ...p, screen: `${s.name}@${s.size}` })));
const failed = flows.filter((f) => !f.ok);
const report = { when: new Date().toISOString(), seconds: Math.round((Date.now() - t0) / 1000), sizes, screens, flows, pageErrors };
writeFileSync(join(out, "report.json"), JSON.stringify(report, null, 2));
const md = [
  `# Layout run: ${errors.length} layout errors, ${failed.length} failed flows (${report.seconds} s)`,
  "",
  "| Screen | Size | Errors | Warnings | Note |",
  "| --- | --- | --- | --- | --- |",
  ...screens.map((s) => `| [${s.name}](${s.file}) | ${s.size} | ${s.problems.filter((p) => p.level === "error").length} | ${s.problems.filter((p) => p.level !== "error").length} | ${s.note ?? ""} |`),
  "",
  "## Flows",
  "",
  ...flows.map((f) => `- ${f.ok ? "ok" : "**FAIL**"} ${f.name} (${f.ms} ms)${f.detail ? `: ${f.detail}` : ""}`),
  "",
  "## Problems",
  "",
  ...screens.flatMap((s) => s.problems.map((p) => `- ${p.level} ${p.kind} on ${s.name}@${s.size}: ${p.what} (${p.detail})`)),
  ...(pageErrors.length ? ["", "## Page errors", "", ...pageErrors.slice(0, 30).map((e) => `- ${e}`)] : []),
].join("\n");
writeFileSync(join(out, "report.md"), md + "\n");
const esc = (s) => String(s).replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" })[c]);
writeFileSync(
  join(out, "index.html"),
  `<!doctype html><meta charset=utf-8><title>Layout run</title><style>body{font:14px system-ui;margin:16px}figure{display:inline-block;vertical-align:top;margin:8px;max-width:46%}img{max-width:100%;border:1px solid #ccc}figcaption b{color:#b00}</style>
<h1>${esc(md.split("\n")[0].slice(2))}</h1>` +
    screens.map((s) => `<figure><a href="${s.file}"><img src="${s.file}" loading=lazy></a><figcaption>${esc(s.name)} @ ${s.size} ${esc(s.note ?? "")}<br>${s.problems.map((p) => (p.level === "error" ? `<b>${esc(p.kind)}</b>` : esc(p.kind)) + ": " + esc(p.what)).join("<br>")}</figcaption></figure>`).join(""),
);
console.log(`\n${md.split("\n")[0].slice(2)}\nreport: ${join(out, "report.md")}`);
rmSync(data, { recursive: true, force: true });
process.exit(errors.length || failed.length ? 1 : 0);
