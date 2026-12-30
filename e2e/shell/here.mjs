// Several people on one slide: faces of who is here, where they point,
// following one of them, and keeping one's own view to oneself. Cells that
// one of them finds show for the others.
//
//   (cd crates/patina-app && trunk build --release)
//   (cd web-shell && npm ci && npm run build)
//   node e2e/shell/here.mjs [target/debug/patina-server] [crates/patina-app/dist] [web-shell/dist]
//
// Writes screenshots to e2e-out/here-*.png.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { cpSync, mkdirSync, mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createRequire } from "node:module";
import { freePort } from "../port.mjs";

const { chromium } = createRequire(import.meta.url)("playwright");
const bin = process.argv[2] || "target/debug/patina-server";
const dist = process.argv[3] || "crates/patina-app/dist";
const shellDist = process.argv[4] || "web-shell/dist";
const out = "e2e-out";
mkdirSync(out, { recursive: true });
const web = mkdtempSync(join(tmpdir(), "patina-shell-web-"));
cpSync(dist, web, { recursive: true });
cpSync(shellDist, join(web, "shell"), { recursive: true });

const PASSWORD = "a-good-password";
const NAMES = { ann: "Ann Archer", ben: "Ben Boyd", eve: "Eve Ellis" };
const data = mkdtempSync(join(tmpdir(), "patina-here-"));
const run = (...args) =>
  new Promise((resolve, reject) => {
    const p = spawn(bin, ["--data", data, ...args], { env: { ...process.env, PATINA_PASSWORD: PASSWORD }, stdio: ["ignore", "ignore", "inherit"] });
    p.on("exit", (c) => (c === 0 ? resolve() : reject(new Error(`${args.join(" ")}: ${c}`))));
  });
await run("group", "add", "lab", "--level", "read-annotate");
for (const [login, name] of Object.entries(NAMES)) {
  await run("user", "add", login, "--name", name);
  await run("group", "member", "lab", login);
}
const port = await freePort();
const origin = `http://127.0.0.1:${port}`;
const server = spawn(bin, ["--data", data, "--web", web, "--addr", `127.0.0.1:${port}`, "--name", "E2E Lab"], { stdio: ["ignore", "pipe", "inherit"] });
await new Promise((resolve, reject) => {
  server.stdout.on("data", (d) => String(d).includes("Patina server on") && resolve());
  server.on("exit", (c) => reject(new Error(`patina-server exited with ${c}`)));
  setTimeout(() => reject(new Error("patina-server did not start")), 30000);
});

const browser = await chromium.launch({ args: ["--use-angle=swiftshader", "--enable-unsafe-swiftshader", "--ignore-gpu-blocklist"] });
const LAPTOP = { width: 1280, height: 800 };
const PHONE = { width: 390, height: 844 };
const errors = [];
let last;

/// `login` signed in, with the pages' own way to the API.
async function as(login, viewport) {
  const context = await browser.newContext({ viewport, hasTouch: viewport === PHONE });
  const page = await context.newPage();
  page.on("pageerror", (e) => errors.push(`${login}: ${e}`));
  const headers = { "x-patina-csrf": "1" };
  const r = await context.request.post(`${origin}/api/v1/auth/session`, { headers, data: { login, password: PASSWORD, client: "e2e" } });
  assert.ok(r.ok(), await r.text());
  const call = async (method, path, data) => {
    const r = await context.request.fetch(`${origin}/api/v1${path}`, { method, headers, data });
    assert.ok(r.ok(), `${path}: ${await r.text()}`);
    return r.status() === 204 ? null : r.json();
  };
  const open = async (hash) => {
    await page.goto(`${origin}/app/${hash}`);
    last = page;
  };
  return { page, call, open };
}
const says = (page, text) => page.getByText(text).filter({ visible: true }).first().waitFor({ timeout: 20000 });
async function fits(page, what) {
  const over = await page.evaluate(() => document.documentElement.scrollWidth - innerWidth);
  assert.ok(over <= 0, `${what} fits (${over} px over)`);
}
const step = (text) => console.log(`ok  ${text}`);

try {
  const ann = await as("ann", LAPTOP);
  const ben = await as("ben", LAPTOP);
  const eve = await as("eve", PHONE);
  const { id } = await ann.call("POST", "/projects", { name: "Kidney biopsies", group: "lab" });
  const slide = (await ann.call("POST", `/projects/${id}/slides`, { name: "Synthetic H&E", uri: "patina:demo" })).id;
  const other = (await ann.call("POST", `/projects/${id}/slides`, { name: "Second slide", uri: "patina:demo-multiplex" })).id;
  const at = `#/projects/${id}/slides/${slide}`;
  const faces = (p, names) => p.getByRole("button", { name: `Also here: ${names}`, exact: true });
  const view = (p) => p.evaluate(() => window.patina.page().place.view);
  /// The same middle of the slide, within a hundredth of its width.
  async function same(a, b, what) {
    let was;
    for (let i = 0; i < 100; i++) {
      const [x, y] = await Promise.all([view(a), view(b)]);
      was = [x, y];
      if (Math.hypot(x[0] - y[0], x[1] - y[1]) < 1000) return;
      await a.waitForTimeout(100);
    }
    assert.fail(`${what}: ${JSON.stringify(was)}`);
  }

  // ---- alone, then not ----
  await ann.open(at);
  await ann.page.waitForFunction(() => window.patina?.page?.()?.place?.view, null, { timeout: 60000 });
  assert.equal(await ann.page.getByRole("button", { name: /^Also here/ }).count(), 0);
  await ben.open(at);
  await faces(ann.page, "Ben Boyd").waitFor({ timeout: 60000 });
  await faces(ben.page, "Ann Archer").waitFor({ timeout: 60000 });
  await eve.open(at);
  await faces(ann.page, "Ben Boyd and Eve Ellis").waitFor({ timeout: 60000 });
  await fits(eve.page, "the faces");
  step("each sees who else is on the slide");

  // ---- where they point ----
  const pointer = (p, name) => p.locator(".pointer").filter({ hasText: name });
  await ben.page.mouse.move(700, 400);
  await ben.page.mouse.move(705, 405);
  await pointer(ann.page, "Ben Boyd").waitFor();
  // Same window size and view, so the same place on screen.
  // The first of the two moves can arrive on its own, so wait for the second.
  let box;
  for (let i = 0; i < 50; i++) {
    box = await pointer(ann.page, "Ben Boyd").boundingBox();
    if (box && Math.hypot(box.x - 705, box.y - 405) < 6) break;
    await ann.page.waitForTimeout(100);
  }
  assert.ok(box && Math.hypot(box.x - 705, box.y - 405) < 6, JSON.stringify(box));
  await ann.page.screenshot({ path: `${out}/here-pointer.png` });
  step("a pointer shows at the same place of the slide");

  const overlap = await ann.page.evaluate(() => document.querySelector(".tasktabs").getBoundingClientRect().right - document.querySelector(".actions").getBoundingClientRect().left);
  assert.ok(overlap <= 0, `the tasks and the faces are apart (${overlap} px over)`);

  // ---- following ----
  await faces(ann.page, "Ben Boyd and Eve Ellis").click();
  await ann.page.getByRole("button", { name: "Follow Ben Boyd" }).click();
  await says(ann.page, "Following Ben Boyd");
  await ben.page.evaluate(() => window.patina.act("view.set", { center: [30000, 30000], zoom: 0.05 }));
  await same(ann.page, ben.page, "Ann's view follows Ben's");
  await ann.page.screenshot({ path: `${out}/here-following.png` });
  await faces(ben.page, "Ann Archer and Eve Ellis").click();
  await says(ben.page, "Follows you");
  await ben.page.screenshot({ path: `${out}/here-menu.png` });
  step("one follows the other's view");

  await ann.page.mouse.move(700, 400);
  await ann.page.mouse.wheel(0, 300);
  await ann.page.getByText("Following Ben Boyd").waitFor({ state: "detached" });
  await ben.page.getByText("Follows you").waitFor({ state: "detached" });
  const mine = await view(ann.page);
  await ben.page.evaluate(() => window.patina.act("view.set", { center: [60000, 40000], zoom: 0.05 }));
  await ann.page.waitForTimeout(700);
  assert.ok(Math.hypot((await view(ann.page))[0] - mine[0]) < 1000, "Ann's view is her own again");
  step("moving the view ends it");

  // ---- not shown ----
  await ben.page.getByRole("checkbox", { name: /Let them see/ }).uncheck();
  await faces(ann.page, "Ben Boyd and Eve Ellis").click();
  await says(ann.page, "View not shown");
  assert.equal(await ann.page.getByRole("button", { name: "Follow Ben Boyd" }).count(), 0);
  assert.equal(await pointer(ann.page, "Ben Boyd").count(), 0);
  step("someone keeps their view to themselves");

  // ---- cells found by one show for all (#814) ----
  const cells = (p) => p.evaluate(() => window.patina.page().slide?.detections ?? 0);
  assert.equal(await cells(ann.page), 0);
  let had = 0;
  for (const x of [20000, 30000]) {
    await ben.call("POST", `/projects/${id}/slides/${slide}/analysis`, { kind: "detect", detector: "nuclei-threshold", rect: [x, 15000, 1500, 1000] });
    for (const p of [ann.page, eve.page]) await p.waitForFunction((had) => window.patina.page().slide?.detections > had, had, { timeout: 30000 });
    had = await cells(ann.page);
    assert.equal(await cells(eve.page), had);
  }
  await says(ann.page, "Cells changed elsewhere are shown");
  await ann.page.screenshot({ path: `${out}/here-cells.png` });
  step("cells found elsewhere show in open windows");

  // ---- on a phone, and leaving ----
  await faces(eve.page, "Ann Archer and Ben Boyd").click();
  await eve.page.screenshot({ path: `${out}/here-phone.png` });
  await fits(eve.page, "the menu");
  await eve.page.getByRole("button", { name: "Follow Ann Archer" }).click();
  await says(eve.page, "Following Ann Archer");
  await eve.page.screenshot({ path: `${out}/here-phone-following.png` });
  await ann.open(`#/projects/${id}/slides/${other}`);
  await says(eve.page, "They left this slide");
  await faces(eve.page, "Ben Boyd").waitFor();
  await ann.page.waitForTimeout(500);
  assert.equal(await ann.page.getByRole("button", { name: /^Also here/ }).count(), 0);
  step("leaving the slide");
  assert.deepEqual(errors, []);
  console.log("all passed");
} catch (e) {
  await last?.screenshot({ path: `${out}/here-failed.png` }).catch(() => {});
  console.error(e);
  process.exitCode = 1;
} finally {
  await browser.close();
  server.kill();
}
