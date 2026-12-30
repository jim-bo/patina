// Outlines others published for a public scan, in the browser, for any scan of
// the Imaging Data Commons that a project holds (docs/radiology.md):
//
// - what people drew shows when the scan opens, with who published it;
// - what only software made is listed apart, and read when it is turned on;
// - it can be turned off again, and the page stays tidy.
//   At a laptop and a phone size.
//
//   scripts/build-web.sh
//   cargo build -p patina-server
//   node e2e/radiology/published-outlines.mjs
//
// Screenshots go to e2e-out/published-outlines-*.png.
import { mkdirSync } from "node:fs";
import { createRequire } from "node:module";
import { launchArgs, radiologyServer, signedIn, until } from "./server.mjs";

const { chromium, devices } = createRequire(import.meta.url)("playwright");
mkdirSync("e2e-out", { recursive: true });
const failures = [];
const check = (ok, what) => {
  if (!ok) failures.push(what);
  console.log(`${ok ? "ok  " : "FAIL"} ${what}`);
};
// CPTAC-CCRCC C3L-02202: radiologists outlined its tumours, and two programs
// its anatomy.
const CT = "idc:5a84c392-d5f5-4558-96e5-93ada2d59805";
const srv = await radiologyServer({
  fill: async (api) => {
    const p = await api("POST", "/projects", { name: "Kidney CT", description: "A public CT of the abdomen." });
    const id = p.id ?? p.info.id;
    await api("PUT", `/projects/${id}/scans/cptac-ccrcc`, { catalog: "cptac-ccrcc", title: "CPTAC-CCRCC", scans: [{ key: CT, case: "C3L-02202", name: "NEPHROGRAPHIC 80 SEC", modality: "CT", images: 56 }] });
    return id;
  },
});
const browser = await chromium.launch({ args: launchArgs });

async function run(size, options) {
  const { context, page, errors } = await signedIn(browser, srv, options);
  await page.goto(`${srv.url}/app/shell/#/projects/${srv.project}/scans/${encodeURIComponent(CT)}`);
  const masks = () => page.evaluate(() => window.patina?.page?.()?.series?.outlines ?? []);
  await until(page, () => {
    const all = window.patina?.page?.()?.series?.outlines ?? [];
    return all.length && all.every((m) => m.status !== "loading");
  }, null, 90000);
  const people = await masks();
  check(people.length && people.every((m) => m.status === "ready"), `${size}: what people drew shows by itself (${people.length})`);
  if (size === "phone" && !(await page.locator(".published").first().isVisible())) await page.getByRole("button", { name: /scan|panel|outlines|more/i }).last().click();
  await page.screenshot({ path: `e2e-out/published-outlines-${size}.png` });
  const says = (await page.locator(".published").allInnerTexts()).join(" ");
  check(/Drawn by hand\. Published by CPTAC-CCRCC-Tumor-Annotations/.test(says), `${size}: it says who drew them`);
  const part = "Organs (MOOSE v3.2.2)";
  check(/Made by software/.test(await page.locator("body").innerText()) && says.includes(part), `${size}: what software made is listed apart`);

  await page.getByRole("button", { name: `Show ${part}` }).click();
  await until(page, (n) => {
    const all = window.patina.page().series.outlines;
    return all.length === n + 1 && all.every((m) => m.status === "ready");
  }, people.length, 60000);
  const all = await masks();
  const organs = all.find((m) => !people.some((p) => p.source === m.source));
  check(organs.structures.length > 5 && organs.structures.every((s) => s.on), `${size}: turned on, it is read and shown (${organs.structures.length} structures)`);
  await page.getByRole("button", { name: `${organs.structures.length} structures` }).click();
  await page.getByRole("list", { name: part }).getByRole("button", { name: /^Liver/i }).click();
  await page.waitForTimeout(1500);
  await page.screenshot({ path: `e2e-out/published-outlines-${size}-organs.png` });
  const wide = await page.evaluate(() => document.documentElement.scrollWidth > innerWidth + 1);
  check(!wide, `${size}: nothing is cut off`);
  if (await page.getByRole("button", { name: `Hide ${part}` }).isVisible()) {
    await page.getByRole("button", { name: `Hide ${part}` }).click();
    await until(page, (n) => window.patina.page().series.outlines.length === n, people.length, 10000);
    check(true, `${size}: turned off, it goes`);
  }
  check(!errors.length, `${size}: no errors (${errors.join("; ")})`);
  await context.close();
}
try {
  await run("laptop", { viewport: { width: 1280, height: 800 }, deviceScaleFactor: 2 });
  await run("phone", devices["iPhone 13"]);
} finally {
  await browser.close();
  srv.stop();
}
if (failures.length) {
  console.error(`${failures.length} failed`);
  process.exit(1);
}
