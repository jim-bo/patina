// Reading independently, three people on one server: turning it on, others'
// work hidden until both have finished a slide, and turning it off.
//
//   (cd crates/patina-app && trunk build --release)
//   (cd web-shell && npm ci && npm run build)
//   node e2e/shell/reading.mjs [target/debug/patina-server] [crates/patina-app/dist] [web-shell/dist]
//
// Writes screenshots to e2e-out/reading-*.png.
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
const data = mkdtempSync(join(tmpdir(), "patina-reading-"));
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
const square = (id, x) => ({
  type: "Feature",
  id,
  geometry: { type: "Polygon", coordinates: [[[x, 30000], [x + 6000, 30000], [x + 6000, 36000], [x, 36000], [x, 30000]]] },
  properties: { objectType: "annotation" },
});

try {
  const ann = await as("ann", LAPTOP);
  const ben = await as("ben", PHONE);
  const eve = await as("eve", LAPTOP);
  const { id } = await ann.call("POST", "/projects", { name: "Kidney biopsies", group: "lab" });
  const slide = (await ann.call("POST", `/projects/${id}/slides`, { name: "Synthetic H&E", uri: "patina:demo" })).id;
  const at = `#/projects/${id}/slides/${slide}`;
  const path = `/projects/${id}/slides/${slide}/annotations`;
  async function draw(who, ...more) {
    const { revision, features } = await who.call("GET", path);
    await who.call("PUT", path, { base_revision: revision, features: { type: "FeatureCollection", features: [...(features?.features ?? []), ...more] } });
  }
  const annotate = (p) => p.getByRole("button", { name: "Annotate", exact: true }).click();
  const panel = (p) => p.getByRole("region", { name: "Independent reading" });
  const shapes = (p, n) => p.waitForFunction((n) => document.querySelectorAll("ul[aria-label=Annotations] li").length === n, n, { timeout: 60000 });
  const finish = async (p) => {
    await panel(p).getByRole("button", { name: "I've finished this slide" }).click();
    await p.getByRole("dialog").getByRole("button", { name: "I've finished" }).click();
    await panel(p).getByText("You have finished this slide.").waitFor();
  };

  // ---- turned on by who owns the project, and only them ----
  await eve.open(`#/projects/${id}`);
  await eve.page.getByRole("button", { name: "Share" }).click();
  await says(eve.page, "Who can open it");
  assert.equal(await eve.page.getByRole("checkbox", { name: /without seeing/ }).count(), 0);
  await ann.open(`#/projects/${id}`);
  await ann.page.getByRole("button", { name: "Share" }).click();
  const box = ann.page.getByRole("checkbox", { name: /without seeing/ });
  await box.click();
  await says(ann.page, "Read independently from now on");
  assert.ok(await box.isChecked());
  await ann.page.screenshot({ path: `${out}/reading-switch.png` });
  await ann.page.getByRole("button", { name: "Close" }).click();
  await says(ann.page, "Read independently: on each slide");
  step("the owner turns it on");

  // ---- each sees their own ----
  await draw(ben, square("b1", 42000));
  await draw(eve, square("e1", 50000));
  await eve.open(at);
  await annotate(eve.page);
  await shapes(eve.page, 1);
  await panel(eve.page).getByText("You are reading independently.").waitFor();
  await eve.page.screenshot({ path: `${out}/reading-hidden.png` });
  await ben.open(at);
  await annotate(ben.page);
  await shapes(ben.page, 1);
  await fits(ben.page, "the notice");
  await ben.page.screenshot({ path: `${out}/reading-hidden-phone.png` });
  step("others' outlines are hidden");

  // ---- both finish, and see each other's without loading again ----
  await finish(ben.page);
  await shapes(ben.page, 1);
  await finish(eve.page);
  await shapes(eve.page, 2);
  await shapes(ben.page, 2);
  await panel(eve.page).getByText("Ben Boyd has too").waitFor();
  await eve.page.screenshot({ path: `${out}/reading-finished.png` });
  step("both have finished: the outlines appear, in the open windows too");

  // ---- the owner sees who has finished, not what they drew ----
  await ann.open("#/projects");
  await ann.open(`#/projects/${id}`);
  await says(ann.page, "Finished: Ben Boyd and Eve Ellis");
  await ann.open(at);
  await annotate(ann.page);
  await panel(ann.page).getByText("Ben Boyd and Eve Ellis have finished.").waitFor({ timeout: 60000 });
  await shapes(ann.page, 0);

  // ---- off again ----
  await ann.open(`#/projects/${id}`);
  await ann.page.getByRole("button", { name: "Share" }).click();
  await box.click();
  await says(ann.page, "This can't be undone.");
  await ann.page.getByRole("button", { name: "Turn it off" }).click();
  await says(ann.page, "Everyone sees each other's outlines and notes again");
  assert.ok(!(await box.isChecked()));
  await ann.open(at);
  await annotate(ann.page);
  await shapes(ann.page, 2);
  assert.equal(await panel(ann.page).count(), 0);
  step("turned off, everyone sees everything");
  assert.deepEqual(errors, []);
  console.log("all passed");
} catch (e) {
  await last?.screenshot({ path: `${out}/reading-failed.png` }).catch(() => {});
  console.error(e);
  process.exitCode = 1;
} finally {
  await browser.close();
  server.kill();
}
