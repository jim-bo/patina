// A lab's own check of the multiplex slide QC, in the browser: set up and run on
// a laptop, judged on a phone, read and signed on the laptop, then the
// everyday QC set up from the signed version.
//
//   (cd crates/patina-app && trunk build --release)
//   (cd web-shell && npm ci && npm run build)
//   node e2e/shell/multiplex-qc.mjs [target/debug/patina-server] [crates/patina-app/dist] [web-shell/dist] [target/debug/examples/multiplex_qc_slide]
//
// Writes screenshots to e2e-out/multiplex-qc-*.png.
import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { cpSync, mkdirSync, mkdtempSync, readFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { createRequire } from "node:module";
import { freePort } from "../port.mjs";

const { chromium } = createRequire(import.meta.url)("playwright");
const [bin = "target/debug/patina-server", dist = "crates/patina-app/dist", shellDist = "web-shell/dist", maker = "target/debug/examples/multiplex_qc_slide"] = process.argv.slice(2);
const out = "e2e-out";
mkdirSync(out, { recursive: true });
const web = mkdtempSync(join(tmpdir(), "patina-shell-web-"));
cpSync(dist, web, { recursive: true });
cpSync(shellDist, join(web, "shell"), { recursive: true });

const PASSWORD = "a-good-password";
const data = mkdtempSync(join(tmpdir(), "patina-multiplex-qc-"));
const files = mkdtempSync(join(tmpdir(), "patina-multiplex-slides-"));
for (const n of [1, 2]) execFileSync(resolve(maker), [join(files, `lung-${n}.ome.tif`), String(n)]);
execFileSync(bin, ["--data", data, "user", "add", "ann", "--admin"], { env: { ...process.env, PATINA_PASSWORD: PASSWORD } });
const port = await freePort();
const origin = `http://127.0.0.1:${port}`;
const server = spawn(bin, ["--data", data, "--web", web, "--addr", `127.0.0.1:${port}`, "--slides", files, "--name", "E2E Lab"], { stdio: ["ignore", "pipe", "inherit"] });
await new Promise((resolve, reject) => {
  server.stdout.on("data", (d) => String(d).includes("Patina server on") && resolve());
  server.on("exit", (c) => reject(new Error(`patina-server exited with ${c}`)));
  setTimeout(() => reject(new Error("patina-server did not start")), 30000);
});

const browser = await chromium.launch({ args: ["--use-angle=swiftshader", "--enable-unsafe-swiftshader", "--ignore-gpu-blocklist"] });
const errors = [];
const headers = { "x-patina-csrf": "1" };
let last;
async function as(viewport, phone = false) {
  const context = await browser.newContext({ viewport, hasTouch: phone, isMobile: phone });
  const page = await context.newPage();
  page.on("pageerror", (e) => errors.push(String(e)));
  const send = async (path, body) => {
    const r = await context.request.post(`${origin}/api/v1${path}`, { headers, data: body });
    assert.ok(r.ok(), `${path}: ${await r.text()}`);
    return r.json();
  };
  await send("/auth/session", { login: "ann", password: PASSWORD, client: "e2e" });
  const open = async (hash) => {
    last = page;
    await page.goto(`${origin}/app/${hash}`);
  };
  return { page, open, send };
}
const step = (text) => console.log(`ok  ${text}`);
const T = { timeout: 60000 };

try {
  const laptop = await as({ width: 1280, height: 800 });
  const { page } = laptop;
  const p = (await laptop.send("/projects", { name: "Lung panel" })).id;
  // As an agent adds them, so that the server reads the channels' names.
  const { token } = await laptop.send("/auth/login", { login: "ann", password: PASSWORD, client: "agent" });
  const slides = [1, 2].map((n) => ({ path: join(files, `lung-${n}.ome.tif`), name: `lung-${n}`, case: `L${n}` }));
  const added = await fetch(`${origin}/mcp`, {
    method: "POST",
    headers: { authorization: `Bearer ${token}`, "content-type": "application/json", accept: "application/json, text/event-stream" },
    body: JSON.stringify({ jsonrpc: "2.0", id: 1, method: "tools/call", params: { name: "register_slides", arguments: { project: p, slides } } }),
  });
  assert.ok(!(await added.json()).result?.isError);

  // ---- set up and run ----
  await laptop.open(`#/projects/${p}`);
  const box = page.getByRole("region", { name: "Quality of the multiplex slides" });
  await box.getByRole("button", { name: "Test the settings on our slides…" }).click(T);
  const form = page.getByRole("dialog");
  await form.getByLabel("Name", { exact: true }).fill("Lung panel, first check");
  await form.getByLabel("What will the slides be used for?").fill("research counts of T cells");
  await form.getByLabel("Areas to judge on each slide").fill("6");
  await form.getByLabel(/^Slides, at least/).fill("5");
  await page.screenshot({ path: `${out}/multiplex-qc-set-up.png` });
  await form.getByRole("button", { name: "Set up" }).click();
  const check = box.getByRole("article", { name: "Lung panel, first check" });
  await check.getByRole("button", { name: "Check 2 slides" }).click(T);
  await check.getByRole("link", { name: "Judge 2 slides" }).waitFor({ timeout: 120000 });
  step("a check is set up and run on the project's page");

  // ---- judged on a phone ----
  const phone = await as({ width: 390, height: 844 }, true);
  await phone.open("#/work");
  await phone.page.getByRole("link", { name: /L1/ }).click(T);
  const said = [];
  for (const slide of ["lung-1", "lung-2"]) {
    const sheet = phone.page.getByRole("region", { name: /first check/ });
    await sheet.getByText("Area 1 of 6").waitFor(T);
    if (await sheet.getByRole("button", { name: /^Zoom in on/ }).count()) throw new Error("what was flagged can be zoomed to while its areas are judged");
    if (slide === "lung-1") {
      await phone.page.locator(".busy, .loading").waitFor({ state: "detached", timeout: 60000 });
      await phone.page.waitForTimeout(1500);
      await phone.page.screenshot({ path: `${out}/multiplex-qc-phone-judge.png` });
    }
    for (let i = 1; i <= 6; i++) {
      await sheet.getByText(`Area ${i} of 6`).waitFor(T);
      // The first of each slide is left out, the second lacks a marker.
      if (i === 1) {
        await sheet.getByRole("button", { name: "Leave it out" }).click();
        await sheet.getByRole("button", { name: "Out of focus" }).click();
        await sheet.getByRole("button", { name: "Next area", exact: true }).last().click();
      } else if (i === 2) {
        // One marker by itself, dimmed, then all together again.
        const see = sheet.getByRole("group", { name: "Look at one channel" });
        await see.getByRole("button", { name: "CD3" }).click();
        await sheet.getByRole("button", { name: "Dimmer" }).click();
        await see.getByRole("button", { name: "Together" }).click();
        await sheet.getByRole("button", { name: "Not for some markers" }).click();
        await sheet.getByRole("group", { name: "Markers that can't be used here" }).getByRole("button", { name: "CD3" }).click();
        await sheet.getByRole("button", { name: "Next area", exact: true }).last().click();
      } else await sheet.getByRole("button", { name: "Can be used" }).click();
    }
    await sheet.getByText("Every area on this slide is judged.").waitFor(T);
    said.push(slide);
    await sheet.getByRole("button", { name: /^Save/ }).click();
    if (slide === "lung-1") await phone.page.getByText("lung-2").first().waitFor(T);
  }
  await phone.page.getByText("lung-2: Saved").waitFor(T);
  await phone.page.waitForTimeout(1500);
  await phone.page.screenshot({ path: `${out}/multiplex-qc-phone-done.png` });
  step("every area of both slides is judged on a phone, one after the other");

  // ---- the report ----
  await laptop.open("#/work");
  await laptop.open(`#/projects/${p}`);
  await check.getByText("What the check says so far").waitFor(T);
  await check.getByText("2 of 2").waitFor();
  await page.screenshot({ path: `${out}/multiplex-qc-report.png`, fullPage: true });
  // These made-up answers don't match what is wrong with the slides, so the
  // limits are missed and there is nothing to sign.
  await check.getByText("Before it can be signed:").waitFor();
  await check.getByText("at least 5 slides, so that the shares can have a range").waitFor();
  const [csv] = await Promise.all([page.waitForEvent("download"), check.getByRole("button", { name: "Download the answers (CSV)" }).click()]);
  const table = readFileSync(await csv.path(), "utf8").trim().split("\r\n");
  assert.equal(table.length, 13, "a heading and 12 answers");
  assert.match(table[1], /^"lung-1","1",.*"leave-out","","blur",.*"ann"/);
  assert.equal(await check.getByRole("button", { name: "Sign this version…" }).count(), 0);
  step("the report says what was missed, and a version below the limits can't be signed");

  // ---- an everyday run ----
  await box.getByRole("button", { name: "Check slides…" }).click();
  await form.getByRole("button", { name: "Set up" }).click();
  const use = box.getByRole("article", { name: "Multiplex slide QC" });
  await use.getByText(/Not checked by your lab/).waitFor(T);
  await use.getByRole("button", { name: "Check 2 slides" }).click();
  await use.getByRole("link", { name: "Look at 2 slides" }).click({ timeout: 120000 });
  const sheet = page.getByRole("region", { name: /QC check: Multiplex slide QC/ });
  await sheet.getByText(/^\d+ of 20$/).waitFor(T);
  await page.locator(".busy, .loading").waitFor({ state: "detached", timeout: 60000 });
  await page.waitForTimeout(1500);
  await page.screenshot({ path: `${out}/multiplex-qc-laptop.png` });
  await sheet.getByText(/Not checked by your lab/).waitFor();
  // What was judged can be looked at beside what was flagged, not changed.
  await page.getByRole("button", { name: "Look at the areas again" }).click();
  assert.ok(await page.getByRole("button", { name: "Can be used" }).isDisabled());
  step("the everyday QC says that nobody has checked its settings, and what it found");
  assert.deepEqual(errors, []);
} catch (e) {
  await last?.screenshot({ path: `${out}/multiplex-qc-failure.png` }).catch(() => {});
  throw e;
} finally {
  await browser.close();
  server.kill();
}
