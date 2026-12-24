// Outlines others published for a scan, on the view-only site (patina.bio):
// read from the Imaging Data Commons, drawn on the slices they were made on,
// and listed beside the scan with who made them. Also that a link to the
// kidney CT the site showed before still opens. At a laptop and a phone size.
//
//   scripts/build-web.sh
//   node e2e/radiology/outlines.mjs SNAPSHOT [DIST] [--part laptop|phone]
//
// SNAPSHOT as for site.mjs. Screenshots go to e2e-out/outlines-*.png.
import { existsSync, mkdirSync } from "node:fs";
import { createRequire } from "node:module";
import { join } from "node:path";
import { launchArgs, until } from "./server.mjs";
import { serveSnapshot } from "./snapshot-site.mjs";

const { chromium, devices } = createRequire(import.meta.url)("playwright");
const args = process.argv.slice(2);
const pi = args.indexOf("--part");
const part = pi < 0 ? null : args.splice(pi, 2)[1];
const [snap, dist = "crates/patina-app/dist"] = args;
if (!snap || !existsSync(join(snap, "current.json"))) {
  console.error("usage: node e2e/radiology/outlines.mjs SNAPSHOT [DIST] [--part laptop|phone]");
  process.exit(2);
}
mkdirSync("e2e-out", { recursive: true });
const failures = [];
const check = (ok, what) => {
  if (!ok) failures.push(what);
  console.log(`${ok ? "ok  " : "FAIL"} ${what}`);
};

const KIDNEY = "770d3e4f-8ddb-4006-be01-50bcd4c9b890";
const CT = "efd0e3b8-aa47-432e-b9b7-247943a22e84";
const MASK = "31a66a0f-0c87-4bcb-9b1c-2c8828af0640";
/// The kidney CT shown before the one with outlines: people have its links.
const BEFORE = "233c2e3c-2f02-493d-9ed8-c5f215502fab";
const { origin, close } = await serveSnapshot(snap, dist);
const proxy = process.env.HTTPS_PROXY ? { server: process.env.HTTPS_PROXY, bypass: "127.0.0.1" } : undefined;
const browser = await chromium.launch({ args: launchArgs, proxy });

const scanUp = (page) => until(page, () => window.patina?.page?.()?.series?.shown && window.patina.page().parts.series && !document.querySelector(".busy"));
const list = (page) => page.getByRole("list", { name: "Published outlines" });
const row = (page, name) => list(page).getByRole("button", { name: new RegExp(`^${name}`) });
const flip = (page, name) => page.getByRole("group", { name: "Which image" }).getByRole("button", { name, exact: true });
const shot = (page, name) => page.screenshot({ path: `e2e-out/outlines-${name}.png` });
const slice = (page) => page.evaluate(() => window.patina.page().series.slice);
const mask = (page) => page.evaluate(() => window.patina.page().series.outlines[0]);
const drawn = async (page) => {
  await until(page, () => window.patina?.page?.()?.series?.outlines?.[0]?.status === "ready");
  await page.waitForTimeout(500);
};
const tidy = async (page, where) => {
  const wide = await page.evaluate(() => {
    const cut = [...document.querySelectorAll(".published *")].some((e) => { const r = e.getBoundingClientRect(); return r.width && (r.left < 0 || r.right > innerWidth + 1); });
    return cut || document.documentElement.scrollWidth > innerWidth + 1;
  });
  check(!wide, `${where}: nothing is cut off`);
};
async function open(options, at) {
  const context = await browser.newContext(options);
  const page = await context.newPage();
  page.errors = [];
  page.on("pageerror", (e) => page.errors.push(String(e)));
  await page.goto(`${origin}/app/${at}`);
  await scanUp(page);
  return page;
}
const HERE = `#/projects/${KIDNEY}/scans/${CT}`;

async function laptop() {
  let page = await open({ viewport: { width: 1280, height: 800 }, deviceScaleFactor: 2 }, HERE);
  await drawn(page);
  await list(page).waitFor({ timeout: 5000 });
  const says = await page.locator(".published").innerText();
  check(/Drawn by AI, then corrected by a radiologist\. Published by BAMF Health/.test(says) && /CC BY 4\.0/.test(says), "it says who made the outlines, who checked them and their licence");
  const m = await mask(page);
  check(m.here && !m.off_slices, "they belong to this scan, and all of them are on its slices");
  check(m.structures.map((s) => s.name).join() === "Kidney,Mass,Cyst", `each structure is listed (${m.structures.map((s) => s.name)})`);
  await tidy(page, "laptop");
  await shot(page, "laptop");

  await row(page, "Mass").click();
  const best = m.structures[1].best;
  await until(page, (n) => window.patina.page().series.slice === n, best, 5000);
  check((await slice(page)) === best, `a click goes to the slice with most of it (${best + 1})`);
  await scanUp(page);
  await page.waitForTimeout(500);
  await shot(page, "laptop-mass");

  await list(page).getByRole("button", { name: "Hide Kidney" }).click();
  await list(page).getByRole("button", { name: "Show Kidney" }).waitFor({ timeout: 5000 });
  check(!(await mask(page)).structures[0].on, "the eye hides one structure");
  await flip(page, "H&E").click();
  await until(page, () => window.patina.page().parts.slide && !document.querySelector(".busy"));
  await flip(page, "CT").click();
  await scanUp(page);
  await drawn(page);
  check(!(await mask(page)).structures[0].on, "and it is still hidden after a look at the slide");
  check(!page.errors.length, `no page errors (${page.errors.join("; ")})`);
  await page.context().close();

  // A mask that does not come says so, and can be asked for again.
  const context = await browser.newContext({ viewport: { width: 1280, height: 800 } });
  page = await context.newPage();
  await page.route((u) => u.href.includes(MASK), (r) => r.abort());
  await page.goto(`${origin}/app/${HERE}`);
  await scanUp(page);
  const failed = page.locator(".published [role=alert]");
  await failed.waitFor({ timeout: 60000 });
  check((await failed.innerText()).startsWith("These outlines could not be shown"), "a mask that can't be read says so");
  await shot(page, "laptop-failed");
  await page.unrouteAll();
  await page.getByRole("button", { name: "Try again" }).click();
  await drawn(page);
  check(await row(page, "Mass").isVisible(), "and Try again reads it");
  await context.close();

  for (const at of [`#/projects/${KIDNEY}/scans/${BEFORE}`, `#radiology=idc:${BEFORE}&slice=44`]) {
    page = await open({ viewport: { width: 1280, height: 800 } }, at);
    const s = await page.evaluate(() => window.patina.page().series);
    check(s.slices === 132, `the CT shown before still opens at ${at.slice(0, 12)}… (${s.slices} slices)`);
    check(!(await page.locator(".published").count()), "without another scan's outlines");
    await page.context().close();
  }
}

async function phone() {
  const page = await open(devices["Pixel 7"], HERE);
  await drawn(page);
  await shot(page, "phone");
  await page.getByRole("button", { name: "Look", exact: true }).tap();
  await list(page).waitFor({ timeout: 5000 });
  await tidy(page, "phone");
  await shot(page, "phone-list");
  const { best } = (await mask(page)).structures[1];
  await row(page, "Mass").tap();
  await until(page, (n) => window.patina.page().series.slice === n, best, 5000);
  check(!(await list(page).count()), "a tap goes to its slice and puts the sheet away");
  await scanUp(page);
  await page.waitForTimeout(500);
  await shot(page, "phone-mass");
  check(!page.errors.length, `no page errors (${page.errors.join("; ")})`);
  await page.context().close();
}

try {
  if (part !== "phone") await laptop();
  if (part !== "laptop") await phone();
} catch (e) {
  failures.push(String(e));
  console.error(e);
}
await browser.close();
close();
console.log(failures.length ? `${failures.length} failed` : "all passed");
process.exit(failures.length ? 1 : 0);
