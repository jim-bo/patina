// A person's part of slide QC in the browser: Work on a phone opens the slide
// that waits with what was measured and why it was sent back, each answer goes
// on to the next slide, and a laptop shows the same. The automatic steps are
// run as an agent does, over MCP.
//
//   (cd crates/patina-app && trunk build --release)
//   (cd web-shell && npm ci && npm run build)
//   node e2e/shell/slide-qc.mjs [target/debug/patina-server] [crates/patina-app/dist] [web-shell/dist]
//
// Writes screenshots to e2e-out/slide-qc-*.png.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { cpSync, mkdirSync, mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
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
const data = mkdtempSync(join(tmpdir(), "patina-slide-qc-"));
const run = (...args) =>
  new Promise((resolve, reject) => {
    const p = spawn(bin, ["--data", data, ...args], { env: { ...process.env, PATINA_PASSWORD: PASSWORD }, stdio: ["ignore", "ignore", "inherit"] });
    p.on("exit", (c) => (c === 0 ? resolve() : reject(new Error(`${args.join(" ")}: ${c}`))));
  });
await run("group", "add", "lab", "--level", "read-annotate");
for (const login of ["ann", "ben"]) {
  await run("user", "add", login);
  await run("group", "member", "lab", login);
}
const port = await freePort();
const origin = `http://127.0.0.1:${port}`;
const server = spawn(bin, ["--data", data, "--web", web, "--addr", `127.0.0.1:${port}`, "--slides", resolve("guides/slides"), "--name", "E2E Lab"], { stdio: ["ignore", "pipe", "inherit"] });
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
async function as(login, viewport) {
  const context = await browser.newContext({ viewport, hasTouch: viewport === PHONE });
  const page = await context.newPage();
  page.on("pageerror", (e) => errors.push(`${login}: ${e}`));
  const headers = { "x-patina-csrf": "1" };
  const r = await context.request.post(`${origin}/api/v1/auth/session`, { headers, data: { login, password: PASSWORD, client: "e2e" } });
  assert.ok(r.ok(), await r.text());
  const open = async (hash) => {
    await page.goto(`${origin}/app/${hash}`);
    last = page;
  };
  return { page, open };
}
/// An agent's session with the server.
async function agent(login) {
  const r = await fetch(`${origin}/api/v1/auth/login`, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ login, password: PASSWORD, client: "agent" }) });
  const { token } = await r.json();
  let id = 0;
  return async (name, args = {}) => {
    const r = await fetch(`${origin}/mcp`, {
      method: "POST",
      headers: { authorization: `Bearer ${token}`, "content-type": "application/json", accept: "application/json, text/event-stream" },
      body: JSON.stringify({ jsonrpc: "2.0", id: ++id, method: "tools/call", params: { name, arguments: args } }),
    });
    const { result, error } = await r.json();
    assert.ok(result && !result.isError, `${name}: ${JSON.stringify(error ?? result)}`);
    return result.structuredContent ?? JSON.parse(result.content[0].text);
  };
}
/// Tissue in mm² that the run asks for.
const LIMIT = 15;
const step = (text) => console.log(`ok  ${text}`);

try {
  // ---- an agent sets the run up and measures ----
  const mcp = await agent("ann");
  const p = (await mcp("create_project", { name: "Slide QC trial", group: "lab" })).id;
  const FILES = { "first.svs": "demo-slide-1.svs", "second.svs": "demo-slide-2.svs", "thin.svs": "demo-slide-3.svs" };
  const slides = {};
  for (const [name, file] of Object.entries(FILES)) {
    slides[name] = (await mcp("register_slides", { project: p, slides: [{ path: resolve("guides/slides", file), name, case: name.split(".")[0] }] })).slides[0].id;
  }
  // thin.svs has 11 mm² of tissue, the others 20 or more.
  const w = (await mcp("create_workflow", { project: p, name: "Incoming slides", template: "slide-qc", settings: { min_tissue_mm2: LIMIT }, reviewers: ["ann"] })).id;
  const measure = async (project, workflow) => {
    const { jobs } = await mcp("run_workflow_steps", { project, workflow });
    for (const job of jobs) {
      for (let state; state !== "done"; await new Promise((r) => setTimeout(r, 300))) {
        const now = await mcp("job_status", { job: job.id });
        state = now.state;
        if (process.env.VERBOSE) console.log(JSON.stringify(now).slice(0, 600));
        assert.notEqual(state, "failed");
      }
    }
  };
  await measure(p, w);
  const states = async () => {
    const { grid } = await mcp("workflow_status", { project: p, workflow: w });
    return Object.fromEntries(grid.cases.flatMap((c) => c.slides.map((s) => [s.name, s.states.at(-1)])));
  };
  assert.deepEqual(await states(), { "first.svs": "ready", "second.svs": "ready", "thin.svs": "sent_back" });
  step("an agent runs the automatic steps over MCP");

  // ---- the person's part, on a phone ----
  const { page, open } = await as("ann", PHONE);
  // The server looks for patient information meanwhile. It finds the pen mark
  // on this slide, and says so in Review, below what the run asks.
  for (let i = 0; ; i++) {
    const r = await page.context().request.get(`${origin}/api/v1/projects/${p}/phi`);
    if ((await r.json()).some((s) => s.slide === slides["thin.svs"] && s.standing === "flagged")) break;
    assert.ok(i < 120, "the check for patient information never flagged the slide with a pen mark");
    await new Promise((r) => setTimeout(r, 500));
  }
  // The server's own first page leads to the check too.
  await page.goto(`${origin}/home`);
  assert.match(await page.getByRole("link", { name: "thin" }).first().getAttribute("href"), /\?check$/);
  await open("#/work");
  await page.getByRole("link", { name: /thin/ }).click();
  const check = page.getByRole("region", { name: "QC check: Incoming slides" });
  await check.getByText(/^Tissue: .* This run asks for at least 15 mm²\.$/).waitFor({ timeout: 60000 });
  await check.getByText("2 more after this one").waitFor();
  await page.locator(".busy, .loading").waitFor({ state: "detached", timeout: 60000 });
  const choice = (name) => check.getByRole("button", { name, exact: true });
  const inSheet = () => page.evaluate(() => {
    const dock = document.querySelector(".dock").getBoundingClientRect();
    return [...document.querySelectorAll(".check .choices button")].every((b) => b.getBoundingClientRect().bottom <= dock.top);
  });
  assert.ok(await inSheet(), "the three choices are in view without scrolling");
  /// The choices that something else, such as a message, lies over, if only in part.
  const covered = () => page.evaluate(() => [...document.querySelectorAll(".check .choices button")]
    .filter((b) => { const r = b.getBoundingClientRect(); return [r.y + 3, r.y + r.height / 2, r.bottom - 3].some((y) => !b.contains(document.elementFromPoint(r.x + r.width / 2, y))); }).map((b) => b.textContent.trim()));
  assert.deepEqual(await covered(), [], "nothing lies over the choices");
  assert.equal(await page.getByText(/sent back to you by/).count(), 0, "no news of the slide that is open");
  assert.equal(await check.getByRole("button", { name: /^Save/ }).count(), 0, "nothing to save yet");
  await page.screenshot({ path: `${out}/slide-qc-phone-sent-back.png` });
  await choice("Rescan").click();
  // The reasons and Save open below the edge: they come into view.
  await page.waitForFunction(() => {
    const save = document.querySelector(".check .solid")?.getBoundingClientRect();
    return save && save.bottom <= document.querySelector(".dock").getBoundingClientRect().top;
  }, null, { timeout: 5000 });
  await check.getByRole("button", { name: "Too little tissue" }).click();
  assert.ok(await inSheet(), "the answer picked stays in view beside the reasons");
  assert.deepEqual(await covered(), [], "nothing lies over the answer picked");
  await page.screenshot({ path: `${out}/slide-qc-phone-rescan.png` });
  await check.getByRole("button", { name: /^Save “(Accept|Rescan)”, then next slide$/ }).click();
  await check.getByText("1 more after this one").waitFor({ timeout: 60000 });
  await page.waitForFunction((s) => location.hash.includes(s), slides["first.svs"]);
  assert.equal((await states())["thin.svs"], "done");
  assert.deepEqual(await covered(), [], "the message about the slide before isn't over the choices");
  step("a slide outside the limits says why, is sent for a rescan, and the next one opens");

  await choice("Accept").click();
  assert.equal(await check.getByRole("button", { name: "Pen", exact: true }).count(), 0, "an accepted slide needs no reasons");
  await page.screenshot({ path: `${out}/slide-qc-phone-accept.png` });
  await check.getByRole("button", { name: /^Save “(Accept|Rescan)”, then next slide$/ }).click();
  await check.getByText("the last one waiting for you").waitFor({ timeout: 60000 });
  // Back to the one before: its answer is there, and can be changed.
  await check.getByRole("link", { name: "Back to first.svs (Accept)" }).click();
  await check.getByText("Accept by ann. You can still change it.").waitFor({ timeout: 60000 });
  await check.getByText("Within this run's limits.").waitFor();
  // An answer picked and not saved says so, and is still there on coming back.
  await choice("Exclude").click();
  await check.getByText("Not saved yet").waitFor();
  await page.getByRole("button", { name: "Look", exact: true }).click();
  await page.getByRole("button", { name: "Review", exact: true }).click();
  await check.getByText("Not saved yet").waitFor();
  assert.equal(await choice("Exclude").getAttribute("aria-pressed"), "true");
  await choice("Accept").click();
  await check.getByRole("link", { name: "Next slide to check" }).click();
  await check.getByText("the last one waiting for you").waitFor({ timeout: 60000 });
  await choice("Exclude").click();
  await check.getByRole("button", { name: "Save “Exclude”" }).click();
  await check.getByRole("link", { name: "Nothing left here. Back to Work" }).waitFor({ timeout: 20000 });
  await page.screenshot({ path: `${out}/slide-qc-phone-done.png` });
  assert.deepEqual(Object.values(await states()), ["done", "done", "done"]);
  await check.getByRole("link", { name: "Nothing left here. Back to Work" }).click();
  await page.getByText("Every case handed to you is done.").waitFor();
  step("each answer goes on to the next slide, an earlier one can be changed, and Work is empty at the end");

  // ---- a slide with blur, folds and pen: which outline is which, and up close ----
  const q = (await mcp("create_project", { name: "Damaged", group: "lab" })).id;
  const bad = (await mcp("register_slides", { project: q, slides: [{ path: resolve("guides/slides/muscle-he-damaged.ome.tif"), name: "muscle", case: "muscle" }] })).slides[0].id;
  const v = (await mcp("create_workflow", { project: q, name: "Damaged slides", template: "slide-qc", reviewers: ["ann"] })).id;
  await measure(q, v);
  for (const [name, who] of [["phone", { page, open }], ["laptop", await as("ann", LAPTOP)]]) {
    await who.open(`#/projects/${q}/slides/${bad}?check`);
    const it = who.page.getByRole("region", { name: "QC check: Damaged slides" });
    const blur = it.getByRole("button", { name: "Zoom in on out of focus" });
    await blur.waitFor({ timeout: 60000 });
    await who.page.locator(".busy, .loading").waitFor({ state: "detached", timeout: 60000 });
    const dots = await it.locator(".seen .dot").evaluateAll((d) => d.map((x) => getComputedStyle(x).backgroundColor));
    assert.ok(dots.length >= 3 && new Set(dots).size === dots.length, `a colour for each kind of outline: ${dots}`);
    assert.ok(dots.includes("rgb(163, 113, 247)"), `out of focus has the colour of its outline: ${dots}`);
    const zoom = () => who.page.evaluate(() => window.patina.page().place.view[2]);
    const far = await zoom();
    await who.page.screenshot({ path: `${out}/slide-qc-${name}-flagged.png` });
    await blur.click();
    await it.getByText(/^Out of focus(, 1 of \d+)?$/).last().waitFor();
    await who.page.waitForTimeout(2500);
    assert.ok((await zoom()) > 3 * far, "close enough to judge the focus");
    await who.page.screenshot({ path: `${out}/slide-qc-${name}-blur.png` });
    // The pen stroke is seen from end to end, clear of the cards and the sheet.
    await it.getByRole("button", { name: "Zoom in on under pen" }).click();
    await who.page.waitForTimeout(1500);
    const pen = await who.page.evaluate(() => {
      const f = window.patinaShell.features.filter((f) => f.properties?.classification?.name === "Pen").sort((a, b) => JSON.stringify(b.geometry).length - JSON.stringify(a.geometry).length)[0];
      const pts = f.geometry.coordinates.flat(f.geometry.type === "Polygon" ? 1 : 2), { view: [cx, cy, z] } = window.patina.page().place;
      const [x0, y0, x1, y1] = window.patina.page().parts.slide, at = pts.map(([x, y]) => [(x0 + x1) / 2 + (x - cx) * z, (y0 + y1) / 2 + (y - cy) * z]);
      const [l, t, r, b] = [Math.min(...at.map((p) => p[0])), Math.min(...at.map((p) => p[1])), Math.max(...at.map((p) => p[0])), Math.max(...at.map((p) => p[1]))];
      const check = document.querySelector(".sheet, .card.left").getBoundingClientRect();
      return { l, t, r, b, sheet: check.top, card: check.right, w: innerWidth, h: innerHeight };
    });
    assert.ok(pen.t > 0 && pen.r < pen.w && (name === "phone" ? pen.l > 0 && pen.b < pen.sheet : pen.l > pen.card && pen.b < pen.h), JSON.stringify(pen));
    await who.page.screenshot({ path: `${out}/slide-qc-${name}-pen.png` });
    await it.getByRole("button", { name: "Zoom in on tissue" }).click();
    await who.page.waitForTimeout(2500);
    await who.page.screenshot({ path: `${out}/slide-qc-${name}-tissue.png` });
    await it.getByRole("button", { name: "Whole slide" }).click();
    await it.getByRole("button", { name: "Whole slide" }).waitFor({ state: "detached" });
    await who.page.waitForTimeout(1000);
    assert.ok((await zoom()) < 1.2 * far, "back to the whole slide");
  }
  step("the check says which colour each outline is, and shows a flagged area up close");

  // ---- a laptop, for someone who isn't one of the reviewers ----
  const ben = await as("ben", LAPTOP);
  await ben.open(`#/projects/${p}/slides/${slides["thin.svs"]}?check`);
  const his = ben.page.getByRole("region", { name: "QC check: Incoming slides" });
  await his.getByText("Rescan by ann.").waitFor({ timeout: 60000 });
  await his.getByText("Only this workflow's reviewers can answer.").waitFor();
  assert.equal(await his.getByRole("button", { name: /^(Accept|Rescan|Exclude|Save)/ }).count(), 0);
  await ben.page.screenshot({ path: `${out}/slide-qc-laptop.png` });
  step("someone who isn't a reviewer reads the answer and can't change it");
  assert.deepEqual(errors, []);
} catch (e) {
  await last?.screenshot({ path: `${out}/slide-qc-failure.png` }).catch(() => {});
  throw e;
} finally {
  await browser.close();
  server.removeAllListeners("exit");
  server.kill();
}
