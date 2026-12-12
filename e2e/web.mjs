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
  check(await nav.getByRole("button", { name: "Zoom in" }).isVisible(), "View menu shows no Zoom in button");
  check((await page.getByRole("status").count()) >= 1, "no live status region");
  writeFileSync(join(out, "web-a11y.yml"), await page.locator("#patina-a11y").ariaSnapshot());
  await page.screenshot({ path: join(out, "web-a11y.png") });
  await nav.getByRole("button", { name: "Zoom in" }).press("Enter");
  await page.waitForFunction(() => document.getElementById("patina-status").textContent.includes("Zoom in"));
  await page.keyboard.press("F6");

  step = "open the project and slide";
  await page.screenshot({ path: join(out, "web-start.png") });
  await page.evaluate(([o, p]) => window.patina.run("server.open-project", { server: o, project: p }), [origin, pid]);
  await page.screenshot({ path: join(out, "web-project.png") });
  await page.evaluate((s) => window.patina.run("project.open-slide", { slide: s }), slide);
  await page.evaluate(() => window.patina.call("wait"));
  const state = await page.evaluate(() => window.patina.state());
  check(state.slide, `no slide open: ${JSON.stringify(state).slice(0, 300)}`);
  await page.screenshot({ path: join(out, "web-slide.png") });
  await page.waitForFunction(() => /Synthetic|demo/.test(document.getElementById("patina-state").textContent), null, { timeout: 10000 });
  const shot = await page.evaluate(() => window.patina.call("screenshot", { max_size: 512 }));
  check(shot.content[0].type === "image", "screenshot tool returned no image");
  writeFileSync(join(out, "web-canvas.png"), Buffer.from(shot.content[0].data, "base64"));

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

  const real = errors.filter((e) => !/favicon|WebGPU|webgpu|GPU stall/i.test(e));
  if (real.length) console.log("page errors:\n" + real.join("\n"));
  console.log("web e2e: all steps passed");
} catch (e) {
  failed = true;
  console.error(String(e.stack || e));
} finally {
  await browser.close();
  server.kill();
}
process.exit(failed ? 1 : 0);
