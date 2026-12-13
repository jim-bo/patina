// End to end for the browser build: `patina serve` with the trunk bundle,
// driven in headless Chromium through the same doors people and agents
// use. Run from the repository root after `trunk build` in crates/patina-app
// and `cargo build -p patina-app`:
//
//   node e2e/web.mjs [path/to/patina] [path/to/dist]
//
// Screenshots go to e2e-out/web-*.png. Exits non-zero on the first failure.
import { spawn } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createRequire } from "node:module";

const require = createRequire(import.meta.url);
const { chromium } = require("playwright");

const bin = process.argv[2] || "target/debug/patina";
const dist = process.argv[3] || "crates/patina-app/dist";
const out = "e2e-out";
mkdirSync(out, { recursive: true });
const data = mkdtempSync(join(tmpdir(), "patina-web-"));
const port = 7300 + Math.floor(Math.random() * 500);
const origin = `http://127.0.0.1:${port}`;

let step = "start";

/// Poll `fn` in the page until it returns something truthy. Unlike
/// page.waitForFunction, this awaits async functions, and it keeps going
/// across a reload.
async function waitFor(page, fn, arg, timeout = 30000) {
  const end = Date.now() + timeout;
  let last;
  while (Date.now() < end) {
    try {
      last = await page.evaluate(fn, arg);
      if (last) return last;
    } catch (e) {
      last = e;
    }
    await new Promise((r) => setTimeout(r, 200));
  }
  throw new Error(`timed out waiting${last instanceof Error ? `: ${last.message}` : ""}`);
}
function check(cond, what) {
  if (!cond) throw new Error(`${step}: ${what}`);
}

// ---- the server ----
const server = spawn(bin, ["serve", "--data", data, "--web", dist, "--addr", `127.0.0.1:${port}`], {
  stdio: ["ignore", "pipe", "inherit"],
});
const signInUrl = await new Promise((resolve, reject) => {
  let buf = "";
  server.stdout.on("data", (d) => {
    buf += d;
    process.stdout.write(d);
    const m = buf.match(/Open Patina in a browser: (\S+)/);
    if (m && buf.includes("Patina server on")) resolve(m[1]);
  });
  server.on("exit", (c) => reject(new Error(`patina serve exited with ${c}`)));
  setTimeout(() => reject(new Error("patina serve did not start")), 30000);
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

// A project with the generated demo slide, made through the API as the
// desktop app would.
step = "set up a project";
const project = await api("POST", "/projects", { name: "Web e2e" });
const pid = project.id ?? project.info?.id;
const slide = (await api("POST", `/projects/${pid}/slides`, { name: "demo", uri: "patina:demo" })).id;
const multiplex = (await api("POST", `/projects/${pid}/slides`, { name: "multiplex", uri: "patina:demo-multiplex" })).id;

// ---- the browser ----
const browser = await chromium.launch({
  args: ["--use-angle=swiftshader", "--enable-unsafe-swiftshader", "--ignore-gpu-blocklist"],
});
let failed = false;
try {
  const context = await browser.newContext({ viewport: { width: 1280, height: 800 } });
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  page.on("console", (m) => {
    if (m.type() === "error") errors.push(m.text());
  });
  // Every failed API or tile request, by path.
  const failedRequests = [];
  page.on("response", (r) => {
    if (r.status() >= 400 && r.url().includes("/api/")) failedRequests.push(`${r.status()} ${r.request().method()} ${new URL(r.url()).pathname}`);
  });
  // A stand-in for the browser's WebMCP, to see what the page registers.
  await page.addInitScript(() => {
    const tools = new Map();
    window.__webmcp = tools;
    Object.defineProperty(document, "modelContext", {
      value: {
        registerTool(t) {
          tools.set(t.name, t);
          return Promise.resolve();
        },
      },
    });
  });

  step = "sign in with the one-time link";
  await page.goto(signInUrl);
  await page.waitForFunction(() => window.patina, null, { timeout: 120000 });
  await page.evaluate(() => window.patina.ready);
  await page.waitForEvent("console", { predicate: (m) => m.text().includes("WebMCP tools registered"), timeout: 30000 }).catch(() => {});
  check(!page.url().includes("sign-in="), "the code stays in the address bar");
  // Signing in runs on the frame after the page first draws.
  await waitFor(page, async () => (await window.patina.run("server.list"))[0]?.signed_in);
  const cookies = await context.cookies();
  const session = cookies.find((c) => c.name === "patina_session");
  check(session && session.httpOnly && session.sameSite === "Strict", "no HttpOnly SameSite=Strict session cookie");
  check(!(await page.evaluate(() => document.cookie)).includes("patina_session"), "page script can read the session");

  step = "window.patina";
  const tools = await page.evaluate(() => window.patina.tools().map((t) => t.name));
  for (const t of ["view_set", "state_get", "server_open_project", "objects_add", "screenshot"]) check(tools.includes(t), `no tool ${t}`);
  check(!tools.includes("file_open_path"), "desktop-only tool offered");
  const servers = await page.evaluate(() => window.patina.run("server.list"));
  check(servers[0].signed_in, `not signed in: ${JSON.stringify(servers)}`);

  step = "WebMCP";
  const registered = await page.evaluate(() => [...window.__webmcp.keys()]);
  check(registered.length === tools.length, `registered ${registered.length} of ${tools.length}`);
  const viaWebMcp = await page.evaluate(() => window.__webmcp.get("server_projects").execute({ server: location.origin }));
  check(typeof viaWebMcp === "string" && viaWebMcp.includes("Web e2e"), `server_projects via WebMCP: ${viaWebMcp}`);

  step = "the accessible layer";
  const nav = page.getByRole("navigation", { name: "Commands" });
  check((await nav.locator("button[data-command]").count()) > 10, "few command buttons");
  // Keyboard users reach it with F6 from the viewer; it shows while focused.
  await page.locator("#patina").focus();
  await page.keyboard.press("F6");
  check(await page.evaluate(() => document.getElementById("patina-a11y").contains(document.activeElement)), "F6 does not reach the controls");
  await nav.locator("summary", { hasText: "View" }).focus();
  await page.keyboard.press("Enter");
  const zoomIn = nav.getByRole("button", { name: "Zoom in" });
  check(await zoomIn.isVisible(), "View menu shows no Zoom in button");
  // As in the desktop menus: greyed out with the reason while no slide is open.
  await page.waitForFunction(() => document.querySelector('button[data-command="view.zoom-in"]')?.getAttribute("aria-disabled") === "true", null, { timeout: 5000 });
  check(/slide/.test((await zoomIn.getAttribute("title")) || ""), "a disabled button gives no reason");
  check((await nav.locator("button[aria-pressed]").count()) > 0, "no toggle button has aria-pressed");
  check((await page.getByRole("status").count()) >= 1, "no live status region");
  writeFileSync(join(out, "web-a11y.yml"), await page.locator("#patina-a11y").ariaSnapshot());
  await page.screenshot({ path: join(out, "web-a11y.png") });
  await zoomIn.press("Enter");
  await page.waitForFunction(() => document.getElementById("patina-status").textContent.includes("Zoom in: not available"));
  await page.keyboard.press("F6");

  step = "open the project and slide";
  await page.screenshot({ path: join(out, "web-start.png") });
  await page.evaluate(([o, p]) => window.patina.run("server.open-project", { server: o, project: p }), [origin, pid]);
  await page.evaluate(() => window.patina.call("wait"));
  await page.screenshot({ path: join(out, "web-project.png") });
  await page.setViewportSize({ width: 1024, height: 768 });
  await page.evaluate(() => window.patina.call("wait"));
  await page.screenshot({ path: join(out, "web-project-1024.png") });
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.evaluate((s) => window.patina.run("project.open-slide", { slide: s }), slide);
  await page.evaluate(() => window.patina.call("wait"));
  const state = await page.evaluate(() => window.patina.state());
  check(state.slide, `no slide open: ${JSON.stringify(state).slice(0, 300)}`);
  await page.screenshot({ path: join(out, "web-slide.png") });
  await page.waitForFunction(() => /Synthetic|demo/.test(document.getElementById("patina-state").textContent), null, { timeout: 10000 });
  const shot = await page.evaluate(() => window.patina.call("screenshot", { max_size: 512 }));
  check(shot.content[0].type === "image", "screenshot tool returned no image");
  writeFileSync(join(out, "web-canvas.png"), Buffer.from(shot.content[0].data, "base64"));

  step = "the address bar follows the viewer";
  await page.waitForFunction((s) => location.hash.includes(`slide=${s}`), slide, { timeout: 5000 });
  check(page.url().includes(`project=${pid}`), `no project in the address: ${page.url()}`);
  await page.evaluate(() => window.patina.run("view.set", { center: [30000, 20000], zoom: 0.05 }));
  await page.waitForFunction(() => /view=30000,20000,0\.05/.test(location.hash), null, { timeout: 5000 }).catch(async (e) => { throw new Error(`address is ${page.url()}; state ${JSON.stringify(await page.evaluate(() => window.patina.state().then((s) => [s.center, s.zoom])))}`); });
  const linked = page.url();

  step = "reload comes back to the same slide and view";
  await page.reload();
  await page.waitForFunction(() => window.patina, null, { timeout: 120000 });
  await page.evaluate(() => window.patina.ready);
  await waitFor(page, async () => {
    const s = await window.patina.state();
    return s.slide && s.center && Math.abs(s.center[0] - 30000) < 2 && Math.abs(s.zoom - 0.05) < 1e-3;
  }, undefined, 30000);
  check(page.url() === linked, `the address changed on reload: ${page.url()}`);

  step = "Back returns from the project browser to the slide";
  await page.evaluate(() => window.patina.run("project.browser"));
  await page.waitForFunction((s) => !location.hash.includes("slide="), slide, { timeout: 5000 });
  await page.goBack();
  await waitFor(page, async (s) => {
    const st = await window.patina.state();
    return st.slide && st.project && st.project.open_slide === s && !st.project.browser;
  }, slide, 30000);

  step = "a multiplex slide";
  await page.evaluate((s) => window.patina.run("project.open-slide", { slide: s }), multiplex);
  await page.evaluate(() => window.patina.call("wait"));
  const mstate = await page.evaluate(() => window.patina.state());
  check(mstate.channels?.length === 6, `multiplex slide has ${mstate.channels?.length} channels`);
  const mshot = await page.evaluate(() => window.patina.call("screenshot", { max_size: 512 }));
  writeFileSync(join(out, "web-multiplex.png"), Buffer.from(mshot.content[0].data, "base64"));
  await page.screenshot({ path: join(out, "web-multiplex-page.png") });
  const lit = await page.evaluate(async (b64) => {
    const img = new Image();
    img.src = "data:image/png;base64," + b64;
    await img.decode();
    const c = document.createElement("canvas");
    c.width = img.width;
    c.height = img.height;
    const g = c.getContext("2d");
    g.drawImage(img, 0, 0);
    const d = g.getImageData(0, 0, c.width, c.height).data;
    let n = 0;
    for (let i = 0; i < d.length; i += 4) if (d[i] + d[i + 1] + d[i + 2] > 60) n++;
    return n / (d.length / 4);
  }, mshot.content[0].data);
  check(lit > 0.05, `the multiplex slide is dark (${(lit * 100).toFixed(1)}% of pixels lit)`);
  const tileFailures = failedRequests.filter((r) => r.includes("/tiles/"));
  check(!tileFailures.length, `tile requests failed: ${tileFailures.slice(0, 3).join(", ")}`);
  await page.evaluate((s) => window.patina.run("project.open-slide", { slide: s }), slide);
  await page.evaluate(() => window.patina.call("wait"));

  step = "annotate, and it reaches the server";
  const added = await page.evaluate(() => window.patina.run("objects.add", { rectangle: [100, 100, 600, 400], class: "Tumor" }));
  check(added, "objects.add returned nothing");
  await page.evaluate(() => window.patina.run("project.close"));
  let saved = null;
  for (let i = 0; i < 50 && !saved; i++) {
    const a = await api("GET", `/projects/${pid}/slides/${slide}/annotations`);
    if ((a.features?.features || []).length) saved = a;
    else await new Promise((r) => setTimeout(r, 200));
  }
  check(saved, "the annotation was not saved to the server");

  step = "CSRF";
  const forged = await page.evaluate(async () => (await fetch("/api/v1/groups", { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ name: "x", level: "private" }) })).status);
  check(forged === 403, `a write without the CSRF header got ${forged}`);

  step = "sign out";
  await page.evaluate(() => window.patina.run("server.sign-out", { server: location.origin }));
  const after = await page.evaluate(async () => (await fetch("/api/v1/me")).status);
  check(after === 401, `still signed in after sign-out: ${after}`);

  step = "a spent link explains itself";
  await page.goto(signInUrl);
  await page.waitForFunction(() => window.patina, null, { timeout: 120000 });
  await page.evaluate(() => window.patina.ready);
  await waitFor(page, async () => {
    const s = await window.patina.run("server.list");
    return s[0] && !s[0].connecting && /expired or was already used/.test(s[0].error || "");
  }, undefined, 30000);

  step = "patina serve again prints a new link";
  const again = await new Promise((resolve, reject) => {
    const p = spawn(bin, ["serve", "--data", data, "--web", dist, "--addr", `127.0.0.1:${port}`], { stdio: ["ignore", "pipe", "inherit"] });
    let buf = "";
    p.stdout.on("data", (d) => (buf += d));
    p.on("exit", (c) => {
      const m = buf.match(/Open Patina in a browser: (\S+)/);
      if (c === 0 && m && buf.includes("already running")) resolve(m[1]);
      else reject(new Error(`second patina serve exited ${c}: ${buf}`));
    });
    setTimeout(() => reject(new Error("second patina serve did not finish")), 30000);
  });

  step = "a link pasted into the open tab signs in";
  await page.evaluate((h) => (location.hash = h), new URL(again).hash);
  await page.waitForFunction(() => window.patina, null, { timeout: 120000 });
  await waitFor(page, async () => {
    try {
      const s = await window.patina.run("server.list");
      return s[0] && s[0].signed_in;
    } catch {
      return false;
    }
  }, undefined, 60000);
  check(!page.url().includes("sign-in="), "the pasted code stays in the address bar");

  step = "page errors";
  // Only the two refusals this script asks for on purpose, and the spent link.
  const expected = [/^403 POST \/api\/v1\/groups$/, /^401 GET \/api\/v1\/me$/, /^401 POST \/api\/v1\/auth\/session$/, /^401 GET \/api\/v1\/server\/me$/];
  const unexpected = failedRequests.filter((r) => !expected.some((e) => e.test(r)));
  check(!unexpected.length, `requests failed:\n${unexpected.join("\n")}`);

  const real = errors.filter((e) => !/favicon|WebGPU|webgpu|GPU stall|Failed to load resource/i.test(e));
  check(!real.length, `page errors:\n${real.join("\n")}`);
  console.log("web e2e: all steps passed");
} catch (e) {
  failed = true;
  console.error(String(e.stack || e));
} finally {
  await browser.close();
  server.kill();
}
process.exit(failed ? 1 : 0);
