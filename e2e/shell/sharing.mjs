// Sharing on a server with several people, in the browser: the Share box
// (a person, a group, what they may do, Undo, asking for access), whose
// faces are on the project, what someone in no group sees, a group's people
// page, and the server setting that keeps projects inside their group. At
// laptop and phone sizes.
//
//   (cd crates/patina-app && trunk build --release)
//   (cd web-shell && npm ci && npm run build)
//   node e2e/shell/sharing.mjs [target/debug/patina-server] [crates/patina-app/dist] [web-shell/dist]
//
// Writes screenshots to e2e-out/sharing-*.png.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { cpSync, mkdirSync, mkdtempSync, writeFileSync } from "node:fs";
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
const NAMES = { ann: "Ann Archer", ben: "Ben Boyd", cleo: "Cleo Chen", dan: "Dan Dietz", root: "Root" };
const servers = [];

/// A server where ann owns a project in the group lab, whose owner is ben;
/// cleo is in the group clinic and dan in none.
async function start(toml = "") {
  const data = mkdtempSync(join(tmpdir(), "patina-sharing-"));
  writeFileSync(join(data, "server.toml"), toml);
  const run = (...args) =>
    new Promise((resolve, reject) => {
      const p = spawn(bin, ["--data", data, ...args], { env: { ...process.env, PATINA_PASSWORD: PASSWORD }, stdio: ["ignore", "ignore", "inherit"] });
      p.on("exit", (c) => (c === 0 ? resolve() : reject(new Error(`${args.join(" ")}: ${c}`))));
    });
  for (const [login, name] of Object.entries(NAMES)) await run("user", "add", login, "--name", name, ...(login === "root" ? ["--admin"] : []));
  for (const g of ["lab", "clinic"]) await run("group", "add", g, "--level", "private");
  await run("group", "member", "lab", "ann");
  await run("group", "member", "lab", "ben", "--owner");
  await run("group", "member", "clinic", "cleo");
  await run("group", "member", "clinic", "ann");
  const port = await freePort();
  const origin = `http://127.0.0.1:${port}`;
  const server = spawn(bin, ["--data", data, "--web", web, "--addr", `127.0.0.1:${port}`, "--name", "E2E Lab"], { stdio: ["ignore", "pipe", "inherit"] });
  servers.push(server);
  await new Promise((resolve, reject) => {
    server.stdout.on("data", (d) => String(d).includes("Patina server on") && resolve());
    server.on("exit", (c) => reject(new Error(`patina-server exited with ${c}`)));
    setTimeout(() => reject(new Error("patina-server did not start")), 30000);
  });
  const post = async (path, body, token) => {
    const r = await fetch(`${origin}/api/v1${path}`, { method: "POST", headers: { "content-type": "application/json", ...(token && { authorization: `Bearer ${token}` }) }, body: JSON.stringify(body) });
    if (!r.ok) throw new Error(`${path}: ${r.status} ${await r.text()}`);
    return r.json();
  };
  const { token } = await post("/auth/login", { login: "ann", password: PASSWORD, client: "e2e" });
  const { id } = await post("/projects", { name: "Kidney biopsies", description: "Two generated slides", group: "lab" }, token);
  const slide = (await post(`/projects/${id}/slides`, { name: "Synthetic H&E", uri: "patina:demo" }, token)).id;
  return { origin, id, slide };
}

const browser = await chromium.launch({ args: ["--use-angle=swiftshader", "--enable-unsafe-swiftshader", "--ignore-gpu-blocklist"] });
const LAPTOP = { width: 1280, height: 800 };
const PHONE = { width: 390, height: 844 };
const errors = [];
let last;

/// `login` signed in, at `hash`.
async function as(s, login, hash = "#/", viewport = LAPTOP) {
  const context = await browser.newContext({ viewport, hasTouch: viewport === PHONE, permissions: ["clipboard-read", "clipboard-write"] });
  const page = await context.newPage();
  page.on("pageerror", (e) => errors.push(`${login}: ${e}`));
  const r = await context.request.post(`${s.origin}/api/v1/auth/session`, { headers: { "x-patina-csrf": "1" }, data: { login, password: PASSWORD, client: "e2e" } });
  assert.ok(r.ok(), await r.text());
  await page.goto(`${s.origin}/app/${hash}`);
  last = page;
  return page;
}
const box = (page) => page.getByRole("dialog");
const says = (page, text) => page.getByText(text).first().waitFor({ timeout: 15000 });
const openShare = async (page) => {
  await page.getByRole("button", { name: /^Share/ }).click();
  await box(page).getByRole("heading", { name: "Who can open it" }).waitFor();
};
/// Nothing is wider than the window.
async function fits(page, what) {
  const over = await page.evaluate(() => {
    const d = document.querySelector("dialog[open]");
    return [document.documentElement.scrollWidth - innerWidth, d ? d.scrollWidth - d.clientWidth : 0];
  });
  assert.deepEqual(over.map((n) => Math.max(0, n)), [0, 0], `${what} fits`);
}
const step = (text) => console.log(`ok  ${text}`);

try {
  const s = await start();
  const project = `#/projects/${s.id}`;

  // ---- someone in no group ----
  const dan = await as(s, "dan");
  await says(dan, "No projects yet.");
  assert.equal(await dan.getByRole("link", { name: "Make one" }).count(), 0);
  await dan.goto(`${s.origin}/app/#/projects`);
  await says(dan, "To make projects you need to be in a group.");
  assert.equal(await dan.getByRole("button", { name: "New project" }).count(), 0);
  step("someone in no group is told why they can't make a project (607)");

  // ---- asking, the same whether or not there is a project ----
  for (const p of ["no-such-project", s.id]) {
    await dan.goto(`${s.origin}/app/#/projects/${p}`);
    await says(dan, "This project isn't here");
    await dan.getByRole("button", { name: "Ask for access" }).click();
    await says(dan, "Asked. If there is a project here");
  }
  await dan.screenshot({ path: join(out, "sharing-asked.png") });
  step("asking for access says the same for a project that isn't there");

  // ---- the owner answers ----
  const ann = await as(s, "ann");
  await says(ann, "1 person asks for access");
  await ann.goto(`${s.origin}/app/${project}`);
  await ann.getByLabel("1 asked for access").waitFor();
  await openShare(ann);
  await fits(ann, "the Share box");
  await ann.screenshot({ path: join(out, "sharing-box-asked.png") });
  await box(ann).getByLabel("What Dan Dietz may do").selectOption({ label: "Can annotate" });
  await box(ann).getByRole("button", { name: "Share", exact: true }).click();
  await says(ann, "Shared: Dan Dietz can annotate");
  assert.equal(await box(ann).getByRole("heading", { name: "Asked for access" }).count(), 0);
  await dan.goto(`${s.origin}/app/#/`);
  await dan.reload();
  await says(dan, "Shared with you · You can annotate");
  step("the owner gives what was asked for, and it is on Home");

  // ---- a person by name; Undo ----
  await box(ann).getByLabel("Add a person or a group").fill("cle");
  await box(ann).getByRole("button", { name: /Cleo Chen/ }).click();
  await box(ann).getByLabel("What Cleo Chen may do").selectOption({ label: "Can view" });
  await box(ann).getByRole("button", { name: "Share", exact: true }).click();
  await says(ann, "Shared: Cleo Chen can view");
  await ann.screenshot({ path: join(out, "sharing-box.png") });
  await box(ann).getByLabel("What Cleo Chen may do").selectOption({ label: "Stop sharing" });
  await says(ann, "No longer shared with Cleo Chen");
  await box(ann).getByRole("button", { name: "Undo" }).click();
  await box(ann).getByLabel("What Cleo Chen may do").waitFor();
  assert.equal(await box(ann).getByLabel("What Cleo Chen may do").inputValue(), "read-only");
  step("shared with a person by name, stopped, and undone");

  // ---- a whole group ----
  await box(ann).getByLabel("Add a person or a group").fill("lab");
  await box(ann).getByRole("button", { name: /lab everyone/ }).click();
  await box(ann).getByRole("button", { name: "Share", exact: true }).click();
  await says(ann, "Shared: the group lab can annotate");
  await box(ann).getByLabel("Add a person or a group").fill("ben");
  await box(ann).getByRole("button", { name: /Ben Boyd/ }).click();
  await says(ann, "Ben Boyd can do everything here already, as an owner of the group lab.");
  await box(ann).getByRole("button", { name: "Cancel" }).click();
  await box(ann).getByLabel("Add a person or a group").fill("zz");
  await says(ann, "Nobody by that name has an account here.");
  await box(ann).getByLabel("Add a person or a group").fill("");
  step("shared with a group; what would change nothing is explained");

  // ---- the link ----
  await box(ann).getByRole("button", { name: "Copy link" }).click();
  await says(ann, "The link is copied.");
  assert.equal(await ann.evaluate(() => navigator.clipboard.readText()), `${s.origin}/app/${project}`);
  await ann.keyboard.press("Escape");
  await ann.screenshot({ path: join(out, "sharing-project.png") });
  await fits(ann, "the project page");
  await ann.goto(`${s.origin}/app/${project}/slides/${s.slide}?view=1000,900,1`);
  await ann.waitForFunction(() => window.patina, null, { timeout: 120000 });
  await ann.getByRole("button", { name: /^Account/ }).last().click();
  await ann.getByRole("menuitem", { name: "Share…" }).click();
  await box(ann).getByRole("button", { name: "Copy link to this view" }).click();
  await says(ann, "The link is copied.");
  assert.match(await ann.evaluate(() => navigator.clipboard.readText()), new RegExp(`/slides/${s.slide}\\?view=`));
  await ann.screenshot({ path: join(out, "sharing-viewer.png") });
  step("the link to the project, and to what is on the slide's screen");

  // ---- who it is shared with sees, but can't change, that; they can leave ----
  const phone = await as(s, "cleo", project, PHONE);
  await openShare(phone);
  await fits(phone, "the Share box on a phone");
  await says(phone, "Only ann or an owner of the group lab can share this project.");
  assert.equal(await box(phone).getByRole("combobox").count(), 0);
  await phone.screenshot({ path: join(out, "sharing-box-phone.png") });
  await box(phone).getByRole("button", { name: "Leave" }).click();
  await box(phone).getByRole("button", { name: "Leave project" }).click();
  await says(phone, "No projects yet.");
  step("someone it is shared with can only look, and can leave");

  const annPhone = await as(s, "ann", project, PHONE);
  await fits(annPhone, "the project page on a phone");
  await openShare(annPhone);
  await fits(annPhone, "the owner's Share box on a phone");
  await annPhone.screenshot({ path: join(out, "sharing-owner-phone.png") });

  // ---- a group's people ----
  const ben = await as(s, "ben");
  await ben.getByRole("button", { name: /^Account/ }).click();
  await ben.getByRole("menuitem", { name: "People and groups" }).click();
  await ben.getByRole("link", { name: "lab" }).click();
  await ben.getByLabel("Role of Ann Archer").waitFor();
  assert.ok(await ben.getByLabel("Role of Ben Boyd").isDisabled(), "the only owner stays one");
  await ben.getByLabel("Add someone to lab").fill("dan");
  await ben.getByRole("button", { name: /Dan Dietz/ }).click();
  await says(ben, "Added Dan Dietz");
  await ben.screenshot({ path: join(out, "sharing-people.png") });
  await ben.getByRole("button", { name: "Remove Ann Archer" }).click();
  await says(ben, "Removed Ann Archer");
  await ben.getByRole("button", { name: "Undo" }).click();
  await ben.getByLabel("Role of Ann Archer").waitFor();
  const benPhone = await as(s, "ben", new URL(ben.url()).hash, PHONE);
  await benPhone.getByLabel("Role of Ann Archer").waitFor();
  await fits(benPhone, "a group's people on a phone");
  await benPhone.screenshot({ path: join(out, "sharing-people-phone.png") });
  // Dan's page was open all along.
  await dan.goto(`${s.origin}/app/#/projects`);
  await dan.getByRole("button", { name: "New project" }).waitFor();
  step("a group's owner adds and removes people, and they can make projects at once");

  // ---- a server that keeps projects inside their group ----
  const kept = await start("[sharing]\noutside_group = false\n");
  const inside = await as(kept, "ann", `#/projects/${kept.id}`);
  await openShare(inside);
  await box(inside).getByLabel("Add someone from the group lab").fill("cleo");
  await says(inside, "Nobody by that name is in lab.");
  step("with [sharing] outside_group = false only the group's people are offered");

  assert.deepEqual(errors, []);
  console.log("sharing: all passed");
} catch (e) {
  await last?.screenshot({ path: join(out, "sharing-failed.png") }).catch(() => {});
  console.error(e);
  process.exitCode = 1;
} finally {
  await browser.close();
  for (const p of servers) p.kill();
}
