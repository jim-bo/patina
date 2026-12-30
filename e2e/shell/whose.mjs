// Whose shapes are whose, three people on one server: colour by person,
// show and hide each one's, where two of them differ, and a note about it.
// At laptop and phone sizes.
//
//   (cd crates/patina-app && trunk build --release)
//   (cd web-shell && npm ci && npm run build)
//   node e2e/shell/whose.mjs [target/debug/patina-server] [crates/patina-app/dist] [web-shell/dist]
//
// Writes screenshots to e2e-out/whose-*.png.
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
const data = mkdtempSync(join(tmpdir(), "patina-whose-"));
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
  page.on("console", (m) => m.type() === "error" && /objects\.people/.test(m.text()) && errors.push(`${login}: ${m.text()}`));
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

/// A square with sides of `size` slide pixels, as a client saves it.
const square = (id, name, x, y, size) => ({
  type: "Feature",
  id,
  geometry: { type: "Polygon", coordinates: [[[x, y], [x + size, y], [x + size, y + size], [x, y + size], [x, y]]] },
  properties: { objectType: "annotation", ...(name && { classification: { name, color: [200, 0, 0] } }) },
});

try {
  const ann = await as("ann", LAPTOP);
  const ben = await as("ben", PHONE);
  const eve = await as("eve", LAPTOP);
  const { id } = await ann.call("POST", "/projects", { name: "Kidney biopsies", group: "lab" });
  const slide = (await ann.call("POST", `/projects/${id}/slides`, { name: "Synthetic H&E", uri: "patina:demo" })).id;
  const at = `#/projects/${id}/slides/${slide}`;
  const path = `/projects/${id}/slides/${slide}/annotations`;
  /// `who` adds shapes to what is there.
  async function draw(who, ...more) {
    const { revision, features } = await who.call("GET", path);
    await who.call("PUT", path, { base_revision: revision, features: { type: "FeatureCollection", features: [...(features?.features ?? []), ...more] } });
  }
  const show = (p) => p.getByRole("button", { name: "Annotate", exact: true }).click();
  const eye = (p, name) => p.getByRole("button", { name });
  const dots = (p) => p.locator("ul[aria-label=Annotations] .dot").evaluateAll((l) => l.map((d) => d.style.background));

  // ---- one person's shapes need no choice ----
  await draw(ann, square("a1", "Tumor", 40000, 30000, 6000));
  await ann.open(at);
  await show(ann.page);
  await ann.page.locator("ul[aria-label=Annotations] li").waitFor({ timeout: 60000 });
  assert.equal(await ann.page.getByRole("button", { name: "By person" }).count(), 0);

  // ---- three people's, in three colours ----
  await draw(ben, square("b1", "Tumor", 42000, 30000, 6000), square("b2", "Stroma", 60000, 30000, 2000));
  await draw(eve, square("e1", "Tumor", 40000, 45000, 3000));
  await ann.open("#/projects");
  await ann.open(at);
  await show(ann.page);
  await ann.page.getByRole("button", { name: "By person" }).click();
  const list = ann.page.getByRole("list", { name: "Who drew here" });
  await list.getByText("Ben Boyd").waitFor();
  await list.getByText("You").waitFor();
  await ann.page.waitForFunction(() => new Set([...document.querySelectorAll("ul[aria-label=Annotations] .dot")].map((d) => d.style.background)).size === 3);
  assert.equal((await dots(ann.page)).length, 4);
  await ann.page.screenshot({ path: `${out}/whose-people.png` });
  step("shapes are coloured by who drew them");

  // ---- where two differ ----
  const differ = ann.page.getByRole("checkbox", { name: /differ/ });
  assert.ok(await differ.isDisabled(), "three people are shown");
  await eye(ann.page, "Hide Eve Ellis's shapes").click();
  await eye(ann.page, "Show Eve Ellis's shapes").waitFor();
  await differ.check();
  const found = ann.page.getByRole("region", { name: "Where they differ" });
  // Ann 36, Ben 36 + 4, both 4 x 6 = 24 (Mpx): 2 x 24 / 76.
  await found.getByText("63% overlap").waitFor();
  assert.equal(await found.getByText("Only you").count(), 1);
  assert.equal(await found.getByText("Only Ben Boyd").count(), 2);
  await ann.page.screenshot({ path: `${out}/whose-differ.png` });
  await found.getByRole("combobox").selectOption("Tumor");
  await found.getByText("67% overlap").waitFor();
  step("two people's outlines are compared, all of them or one class");

  await found.getByRole("button", { name: "Discuss" }).first().click();
  const note = found.getByRole("textbox");
  await note.fill("Is this strip tumour?");
  await found.getByRole("button", { name: "Add note" }).click();
  await note.waitFor({ state: "detached" });
  const notes = await ann.call("GET", `/projects/${id}/slides/${slide}/notes`);
  assert.ok(notes.notes[0].anchor.rect, JSON.stringify(notes.notes[0]));
  assert.equal(notes.notes[0].text, "Is this strip tumour?");
  step("an area one of them outlined gets a note");

  await eye(ann.page, "Show Eve Ellis's shapes").click();
  await found.waitFor({ state: "detached" });
  await eye(ann.page, "Hide Eve Ellis's shapes").waitFor();
  assert.ok(await differ.isDisabled(), "three again");

  // ---- on a phone ----
  await ben.open(at);
  await show(ben.page);
  await ben.page.getByRole("button", { name: "By person" }).waitFor({ timeout: 60000 });
  await eye(ben.page, "Hide Eve Ellis's shapes").click();
  await ben.page.getByRole("checkbox", { name: /differ/ }).check();
  await says(ben.page, "63% overlap");
  await fits(ben.page, "the comparison");
  await ben.page.screenshot({ path: `${out}/whose-differ-phone.png` });
  step("the same on a phone");
  assert.deepEqual(errors, []);
  console.log("all passed");
} catch (e) {
  await last?.screenshot({ path: `${out}/whose-failed.png` }).catch(() => {});
  console.error(e);
  process.exitCode = 1;
} finally {
  await browser.close();
  server.kill();
}
