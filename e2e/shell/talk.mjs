// Talking on a slide in the browser, two people on one server: a note that
// mentions someone, their Work, the link to the note, a reply, resolving and
// reopening, and what is marked new since the last visit. At laptop and
// phone sizes.
//
//   (cd crates/patina-app && trunk build --release)
//   (cd web-shell && npm ci && npm run build)
//   node e2e/shell/talk.mjs [target/debug/patina-server] [crates/patina-app/dist] [web-shell/dist]
//
// Writes screenshots to e2e-out/talk-*.png.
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
const NAMES = { ann: "Ann Archer", ben: "Ben Boyd" };
const data = mkdtempSync(join(tmpdir(), "patina-talk-"));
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
/// The server's times are whole seconds.
const later = () => new Promise((r) => setTimeout(r, 1200));

try {
  const ann = await as("ann", LAPTOP);
  const ben = await as("ben", PHONE);
  const { id } = await ann.call("POST", "/projects", { name: "Kidney biopsies", group: "lab" });
  const add = async (name, uri) => (await ann.call("POST", `/projects/${id}/slides`, { name, uri })).id;
  const slide = await add("Synthetic H&E", "patina:demo");
  const at = `#/projects/${id}/slides/${slide}`;
  const notes = (p) => p.locator(".notes");

  // ---- a note that mentions someone ----
  // The viewer comes late, while something is typed: it leaves the cursor.
  let bring;
  const late = new Promise((r) => (bring = r));
  await ann.page.route(/\.wasm/, async (r) => (await late, r.continue()));
  await ann.open(at);
  const find = ann.page.getByRole("button", { name: "Find anything" });
  await find.click();
  const search = ann.page.getByRole("dialog").locator("input").first();
  await search.waitFor();
  await ann.page.evaluate(() => {
    window.left = 0;
    document.activeElement.addEventListener("blur", () => window.left++);
  });
  await search.pressSequentially("kid");
  bring();
  await ann.page.waitForFunction(() => window.patina?.page?.()?.slide, null, { timeout: 60000 });
  await search.pressSequentially("ney");
  assert.deepEqual([await search.inputValue(), await ann.page.evaluate(() => window.left)], ["kidney", 0]);
  await ann.page.keyboard.press("Escape");
  step("the viewer leaves the cursor where someone is typing (#730)");

  await ann.page.getByRole("button", { name: "Review", exact: true }).click();
  const write = ann.page.getByRole("textbox", { name: "Write a note" });
  await write.click();
  await write.pressSequentially("Is this necrosis, @be");
  await ann.page.getByRole("option", { name: "Ben Boyd" }).waitFor();
  await ann.page.screenshot({ path: `${out}/talk-mention.png` });
  await write.press("Enter");
  assert.equal(await write.inputValue(), "Is this necrosis, @Ben Boyd ");
  await write.pressSequentially("or crush artifact?");
  await ann.page.getByRole("button", { name: "Add note" }).click();
  await notes(ann.page).locator(".at", { hasText: "@Ben Boyd" }).waitFor();
  assert.equal(await write.inputValue(), "");
  step("typing @ offers people, Enter picks one, and the note is posted");

  // ---- it waits in Ben's Work, and the link opens it ----
  await ben.open("#/work");
  await says(ben.page, "Ann Archer: Is this necrosis, @Ben Boyd or crush artifact?");
  assert.equal(await ben.page.getByRole("navigation", { name: "Places" }).getByLabel("1 open").count(), 1);
  await fits(ben.page, "Work");
  await ben.page.screenshot({ path: `${out}/talk-work-phone.png` });
  await ben.page.getByRole("link", { name: /Ann Archer: Is this necrosis/ }).click();
  const answer = notes(ben.page).getByRole("button", { name: "Reply", exact: true });
  await answer.waitFor({ timeout: 60000 });
  await answer.click();
  await ann.open("#/projects"); // Ann looks away before he answers.
  await later();
  await ben.page.getByRole("textbox", { name: "Write a reply" }).fill("Crush artifact, I think. See the edge.");
  await ben.page.locator(".write").last().getByRole("button", { name: "Reply" }).click();
  await notes(ben.page).locator(".reply", { hasText: "Crush artifact, I think" }).waitFor();
  await fits(ben.page, "the notes");
  await ben.page.screenshot({ path: `${out}/talk-reply-phone.png` });
  await ben.open("#/work");
  await says(ben.page, "Nothing is waiting for you");
  step("a mention waits in Work, opens at the note, and goes once answered");

  // ---- new since the last visit ----
  await ann.open("#/");
  await says(ann.page, "New from Ben Boyd");
  await ann.open(`#/projects/${id}`);
  await says(ann.page, "New from Ben Boyd");
  await ann.page.screenshot({ path: `${out}/talk-new.png` });
  await ann.open(at);
  await ann.page.getByRole("button", { name: "Review", exact: true }).click();
  await notes(ann.page).locator(".reply .badge.new").waitFor();
  assert.equal(await notes(ann.page).locator(".badge.new").count(), 1, "only the reply is new");
  await later();
  await ann.page.screenshot({ path: `${out}/talk-thread.png` });
  step("what others did is marked on the project, the slide and the note");

  // ---- resolve, reopen ----
  await notes(ann.page).getByRole("button", { name: "Resolve" }).click();
  await says(ann.page, "Resolved by Ann Archer");
  assert.equal(await notes(ann.page).locator(".reply").count(), 0, "folded away");
  await ann.page.getByRole("button", { name: "Show the resolved note" }).click();
  await notes(ann.page).getByRole("button", { name: "Reopen" }).click();
  await notes(ann.page).getByRole("button", { name: "Resolve" }).waitFor();
  step("a resolved note folds away and can be reopened");

  // Seen: leaving the slide takes the marks off.
  await ann.page.evaluate(() => (location.hash = "#/"));
  await says(ann.page, "Kidney biopsies");
  await later();
  await ann.open("#/");
  await says(ann.page, "Kidney biopsies");
  await later();
  assert.equal(await ann.page.getByText("New from").count(), 0);
  step("nothing is new once it has been seen");

  assert.deepEqual(errors, []);
  console.log("all passed");
} catch (e) {
  await last?.screenshot({ path: `${out}/talk-failed.png` }).catch(() => {});
  console.error(e);
  process.exitCode = 1;
} finally {
  await browser.close();
  server.kill();
}
