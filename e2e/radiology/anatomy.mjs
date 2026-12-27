// Outline anatomy in the browser, with the real model on the server: start
// it, stop it, start it again, read the volumes, remove the outlines. On the
// guided demo's CT (guides/slides/abdomen-ct.zip, CC BY 4.0).
//
//   scripts/build-web.sh
//   cargo build -p patina-server
//   node e2e/radiology/anatomy.mjs
//
// The server downloads the model from its authors (205 MB), unless
// ANATOMY_MODEL is the file. One run takes some minutes on a laptop's
// processor and 6 GB of memory. ANATOMY_READY=1 skips it and starts from the
// demo's own outlines, which the same model drew: the rest in a minute. Screenshots go to e2e-out/anatomy-*.png.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, renameSync, symlinkSync } from "node:fs";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { launchArgs, radiologyServer, signedIn, seriesState, until } from "./server.mjs";

const { chromium, devices } = createRequire(import.meta.url)("playwright");
mkdirSync("e2e-out", { recursive: true });
const failures = [];
const check = (ok, what) => {
  if (!ok) failures.push(what);
  console.log(`${ok ? "ok  " : "FAIL"} ${what}`);
};
const shot = (page, name) => page.screenshot({ path: `e2e-out/anatomy-${name}.png` });

const work = mkdtempSync(join(tmpdir(), "patina-anatomy-"));
execFileSync("unzip", ["-q", "guides/slides/abdomen-ct.zip", "-d", work]);
const ready = !!process.env.ANATOMY_READY;
if (ready) renameSync(join(work, "outlines.dcm"), join(work, "scan/outlines.dcm"));
process.env.RAD_FILES = join(work, "scan");
process.env.RAD_DATA ||= join(work, "server");
// The study's UID, from the first slice: tag (0020,000D), a UI of explicit VR.
const slice = readFileSync(join(work, "scan/001.dcm"));
const tag = slice.indexOf(Buffer.from([0x20, 0, 0x0d, 0, 0x55, 0x49]));
process.env.RAD_STUDY = slice.toString("latin1", tag + 8, tag + 8 + slice.readUInt16LE(tag + 6)).replace(/\0/g, "");
if (process.env.ANATOMY_MODEL) {
  mkdirSync(join(process.env.RAD_DATA, "models"), { recursive: true });
  symlinkSync(resolve(process.env.ANATOMY_MODEL), join(process.env.RAD_DATA, "models/totalsegmentator-1.5mm.safetensors"));
}

const srv = await radiologyServer();
const browser = await chromium.launch({ args: launchArgs });
const at = `${srv.url}/app/shell/#/projects/${srv.project}/studies/${srv.study}`;
const shown = (page) => until(page, () => window.patina?.page?.()?.series?.shown && !document.querySelector(".busy"));
try {
  const { page, errors } = await signedIn(browser, srv, { viewport: { width: 1280, height: 800 } });
  await page.goto(at);
  await shown(page);
  const start = page.getByRole("button", { name: "Outline anatomy", exact: true }).last();
  if (!ready) {
    await start.waitFor({ timeout: 5000 });
    await shot(page, "before");
    await start.click();
    const stop = page.getByRole("button", { name: "Stop", exact: true });
    await stop.waitFor({ timeout: 10000 });
    await page.getByText(/Outlining anatomy: \d+%/).waitFor({ timeout: 400000 });
    await shot(page, "running");
    await stop.click();
    await stop.waitFor({ state: "detached", timeout: 200000 });
    await start.waitFor({ timeout: 5000 });
    check(!(await seriesState(page)).outlines.length, "Stop ends it, and nothing is outlined");
    await start.click();
    await page.getByText(/structures outlined\. Nobody has checked them/).waitFor({ timeout: 580000 });
  }
  await until(page, () => window.patina.page().series.outlines[0]?.status === "ready");
  const mask = (await seriesState(page)).outlines[0];
  check(mask.structures.length > 60 && mask.structures.length < 80, `${mask.structures.length} structures are listed`);
  check(mask.structures.every((x) => !x.on), "they start hidden");
  await page.getByRole("button", { name: /\d+ structures$/ }).click();
  const liver = page.getByRole("button", { name: /^Liver\s*9\d\d\.\d mL$/ });
  await liver.click();
  await until(page, () => window.patina.page().series.outlines[0].structures.find((x) => x.name === "Liver").on);
  check(true, "the liver has its volume, and a click goes to it");
  await page.waitForTimeout(800);
  await shot(page, "done");
  const [file] = await Promise.all([page.waitForEvent("download"), page.getByRole("button", { name: "Save volumes" }).click()]);
  const table = readFileSync(await file.path(), "utf8").trim().split("\n");
  check(table.length === mask.structures.length + 1 && table.every((l) => l.split(",").length === 7), "the volumes save as a table");

  await page.locator("label", { hasText: /^Structure/ }).locator("select").selectOption({ label: "Liver" });
  await page.getByRole("button", { name: "Measure", exact: true }).click();
  await page.getByText("Measured. The numbers are in").waitFor({ timeout: 200000 });
  const liverMl = mask.structures.find((x) => x.name === "Liver").volume_ml;
  const numbers = await page.locator("dl.numbers").innerText();
  const [, measured] = numbers.match(/Volume\s+([\d.]+) mL/);
  check(Math.abs(measured / liverMl - 1) < 0.02, `the liver's features are listed (${numbers.replace(/\s+/g, " ")})`);
  const [saved] = await Promise.all([page.waitForEvent("download"), page.getByRole("button", { name: "Save all features" }).click()]);
  check(readFileSync(await saved.path(), "utf8").trim().split("\n").length > 80, "all features save as a table");
  await page.getByText("Measure features").first().scrollIntoViewIfNeeded();
  await shot(page, "features");

  // The same as a workflow over the project: the model's outlines are there,
  // so a person accepts them, and the scan is measured.
  await page.goto(`${srv.url}/app/shell/#/projects/${srv.project}`);
  await page.getByRole("button", { name: "Set up…" }).click();
  await page.getByLabel("Structures to measure").fill("Liver, Spleen, Unicorn");
  await shot(page, "workflow-set-up");
  await page.getByRole("button", { name: "Set up", exact: true }).click();
  await page.getByRole("link", { name: "Check 1 scan" }).waitFor({ timeout: 10000 });
  await shot(page, "workflow-to-check");
  await page.goto(`${srv.url}/app/shell/#/work`);
  await page.getByRole("link", { name: /To check/ }).first().click();
  await shown(page);
  await page.getByText("Not outlined on this scan: Unicorn.").waitFor({ timeout: 10000 });
  await page.getByRole("button", { name: "Show Spleen" }).click();
  await until(page, () => window.patina.page().series.outlines[0].structures.find((x) => x.name === "Spleen").on);
  await page.getByLabel("Accept").check();
  await page.getByLabel("Accept").scrollIntoViewIfNeeded();
  await page.waitForTimeout(800);
  await shot(page, "workflow-check");
  await page.getByRole("button", { name: "Save", exact: true }).click();
  await page.getByText("Accepted. The scan can be measured.").waitFor({ timeout: 10000 });
  await page.getByRole("link", { name: "Back to the project" }).click();
  await page.getByRole("button", { name: "Measure 1 scan" }).click();
  await page.getByText(/1 CT series · 1 outlined · 0 to check · 1 measured/).waitFor({ timeout: 200000 });
  await page.getByText("Scans", { exact: true }).click();
  await shot(page, "workflow-done");
  await page.goto(at);
  await shown(page);
  await page.getByText("Outline checked by a person: yes").first().waitFor({ timeout: 10000 });
  check(true, "a workflow measures the outlines a person accepted, and the numbers say so");

  const phone = await signedIn(browser, srv, devices["Pixel 7"]);
  await phone.page.goto(at);
  await shown(phone.page);
  await phone.page.getByRole("button", { name: "Look", exact: true }).tap();
  await phone.page.getByRole("button", { name: "Outline again" }).waitFor({ timeout: 5000 });
  check(await phone.page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1), "it fits a phone");
  await phone.page.getByRole("button", { name: "Outline again" }).scrollIntoViewIfNeeded();
  await shot(phone.page, "phone");

  await phone.page.goto(`${srv.url}/app/shell/#/projects/${srv.project}`);
  await phone.page.getByText(/1 measured/).waitFor({ timeout: 10000 });
  check(await phone.page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1), "the workflow fits a phone");
  await shot(phone.page, "workflow-phone");

  await page.getByRole("button", { name: "Remove…" }).click();
  await page.getByRole("button", { name: "Remove outlines" }).click();
  await until(page, () => !window.patina.page().series.outlines.length);
  await page.getByText(/^A model outlines up to/).waitFor({ timeout: 5000 });
  check(!(await seriesState(page)).outlines.length, "Remove takes them away");
  check(!errors.length && !phone.errors.length, `no page errors (${[...errors, ...phone.errors].join("; ")})`);
} catch (e) {
  failures.push(String(e));
  console.error(e);
}
await browser.close();
srv.stop();
console.log(failures.length ? `${failures.length} failed` : "all passed");
process.exit(failures.length ? 1 : 0);
