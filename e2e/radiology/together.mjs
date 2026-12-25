// Scans and slides as one viewer, on the view-only site (patina.bio) as a
// visitor uses it: the project page by patient, the CT | H&E button, side
// by side, each image keeping its place, and what scrolling, dragging and
// swiping do, with the hint that lets people switch it. At a laptop and a
// phone size.
//
//   scripts/build-web.sh
//   node e2e/radiology/together.mjs SNAPSHOT [DIST] [--part laptop|phone]
//
// SNAPSHOT as for site.mjs. Screenshots go to e2e-out/together-*.png.
import { existsSync, mkdirSync } from "node:fs";
import { createRequire } from "node:module";
import { join } from "node:path";
import { launchArgs, seriesState, until } from "./server.mjs";
import { serveSnapshot } from "./snapshot-site.mjs";

const { chromium, devices } = createRequire(import.meta.url)("playwright");
const args = process.argv.slice(2);
const pi = args.indexOf("--part");
const part = pi < 0 ? null : args.splice(pi, 2)[1];
const [snap, dist = "crates/patina-app/dist"] = args;
if (!snap || !existsSync(join(snap, "current.json"))) {
  console.error("usage: node e2e/radiology/together.mjs SNAPSHOT [DIST] [--part laptop|phone]");
  process.exit(2);
}
mkdirSync("e2e-out", { recursive: true });
const failures = [];
const check = (ok, what) => {
  if (!ok) failures.push(what);
  console.log(`${ok ? "ok  " : "FAIL"} ${what}`);
};

const KIDNEY = "770d3e4f-8ddb-4006-be01-50bcd4c9b890";
const LUNG = "43421f96-9917-43da-923d-bc9b2010873a";
const CT = "efd0e3b8-aa47-432e-b9b7-247943a22e84";

const { origin, close } = await serveSnapshot(snap, dist);
const proxy = process.env.HTTPS_PROXY ? { server: process.env.HTTPS_PROXY, bypass: "127.0.0.1" } : undefined;
const browser = await chromium.launch({ args: launchArgs, proxy });

const state = (page) => page.evaluate(() => window.patina.page());
const shot = (page, name) => page.screenshot({ path: `e2e-out/together-${name}.png` });
const noSideways = (page) => page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1);
const flip = (page, name) => page.getByRole("group", { name: "Which image" }).getByRole("button", { name, exact: true });
const scanUp = (page) => until(page, () => window.patina?.page?.()?.series?.shown && window.patina.page().parts.series && !document.querySelector(".busy"));
const slideUp = (page) => until(page, () => window.patina?.page?.()?.parts?.slide && window.patina.page().place.view && !document.querySelector(".busy"));
const only = (page, what) => until(page, (w) => { const p = window.patina.page().parts; return !!p[w] && !p[w === "slide" ? "series" : "slide"]; }, what, 20000);
const both = (page) => until(page, () => { const p = window.patina.page().parts; return p.slide && p.series && p.slide[0] + p.slide[1] > 0; });
const middle = ([x0, y0, x1, y1]) => [(x0 + x1) / 2, (y0 + y1) / 2];
/// Buttons and cards that lie on top of each other, or off the page.
const clashes = (page) =>
  page.evaluate(() => {
    const seen = [...document.querySelectorAll(".vw .float, .vw .toast")].filter((e) => e.offsetParent && !e.classList.contains("topbar"));
    const r = seen.map((e) => [e.className, e.getBoundingClientRect()]);
    const out = r.filter(([, b]) => b.left < -1 || b.right > innerWidth + 1 || b.top < -1 || b.bottom > innerHeight + 1).map(([n]) => `${n} leaves the page`);
    for (let i = 0; i < r.length; i++)
      for (let j = i + 1; j < r.length; j++) {
        const [a, b] = [r[i][1], r[j][1]];
        if (Math.min(a.right, b.right) - Math.max(a.left, b.left) > 1 && Math.min(a.bottom, b.bottom) - Math.max(a.top, b.top) > 1) out.push(`${r[i][0]} over ${r[j][0]}`);
      }
    return out.join("; ");
  });
async function visitor(options) {
  const context = await browser.newContext(options);
  const page = await context.newPage();
  page.errors = [];
  page.on("pageerror", (e) => page.errors.push(String(e)));
  return page;
}
async function tidy(page, where) {
  const c = await clashes(page);
  check(!c, `${where}: nothing overlaps${c ? ` (${c})` : ""}`);
  check(await noSideways(page), `${where}: no sideways scroll`);
}

async function laptop() {
  const page = await visitor({ viewport: { width: 1280, height: 800 } });
  await page.goto(`${origin}/app/#/projects/${KIDNEY}`);
  const patient = page.getByRole("region", { name: "TCGA-CJ-6033" });
  await patient.waitFor({ timeout: 30000 });
  check((await patient.locator("a.tile").count()) === 2, "the project page shows the patient's CT and H&E slide together");
  check((await page.getByText("Radiology studies").count()) === 0, "and has no radiology section of its own");
  await shot(page, "laptop-project");

  await patient.locator("a.tile.scan").click();
  await scanUp(page);
  let s = await seriesState(page);
  check(s.slice === 48 && s.slices === 171, `the CT opens on its slice (${s.slice + 1} of ${s.slices})`);
  check(page.url().includes(`/scans/${CT}`), "at an address in the project");
  check((await flip(page, "CT").getAttribute("aria-pressed")) === "true", "the button says CT");
  await tidy(page, "CT");
  await shot(page, "laptop-ct");

  // Scrolling moves through slices; the first time, a hint offers zoom.
  const [cx, cy] = middle((await state(page)).parts.series);
  await page.mouse.move(cx, cy);
  for (let i = 0; i < 4; i++) await page.mouse.wheel(0, 120);
  await until(page, () => window.patina.page().series.slice > 48, null, 5000);
  const hint = page.locator(".toast.ask");
  check((await hint.innerText()).startsWith("Scrolling moves through the slices on a scan."), "the first scroll says what it does");
  await shot(page, "laptop-hint");
  await hint.getByRole("button", { name: "Zoom instead" }).click();
  await page.waitForTimeout(800);
  s = await seriesState(page);
  await page.mouse.move(cx, cy);
  await page.mouse.wheel(0, -240);
  await until(page, () => window.patina.page().series.zoom > 1.2, null, 5000);
  check((await seriesState(page)).slice === s.slice, "switched, scrolling zooms and the slice stays");
  await page.getByRole("group", { name: "Scroll on a scan" }).getByRole("button", { name: "Slices" }).click();
  const w0 = (await seriesState(page)).window;
  await page.mouse.move(cx, cy);
  await page.mouse.down();
  await page.mouse.move(cx + 60, cy + 30, { steps: 6 });
  await page.mouse.up();
  await page.waitForTimeout(200);
  check(String((await seriesState(page)).window) !== String(w0), "dragging sets the contrast");
  check((await hint.innerText()).startsWith("Dragging changes the window width and level"), "the first drag says so");
  await page.keyboard.press("Escape");
  check(!(await hint.count()), "Esc closes the hint");
  const ct = await seriesState(page);

  // To the slide and back: each as it was left.
  await flip(page, "H&E").click();
  await slideUp(page);
  await only(page, "slide");
  check(page.url().includes("/slides/1"), "H&E opens the patient's slide");
  await tidy(page, "H&E");
  await shot(page, "laptop-he");
  const z0 = (await state(page)).place.view[2];
  await page.mouse.move(cx, cy);
  await page.mouse.wheel(0, -480);
  await until(page, (z) => window.patina.page().place.view[2] > z * 1.5, z0, 5000);
  await page.waitForTimeout(500);
  check(!(await hint.count()), "with one closed, no more hints come");
  const he = (await state(page)).place.view;
  let t = Date.now();
  await flip(page, "CT").click();
  await only(page, "series");
  const ms = Date.now() - t;
  s = await seriesState(page);
  check(s.slice === ct.slice && s.zoom === ct.zoom && String(s.window) === String(ct.window), `CT comes back as it was left, in ${ms} ms`);
  await page.mouse.click(cx, cy);
  t = Date.now();
  await page.keyboard.press("x");
  await only(page, "slide");
  check(String((await state(page)).place.view) === String(he), `X brings the slide back as it was left, in ${Date.now() - t} ms`);

  // Side by side.
  await page.keyboard.press("\\");
  await both(page);
  await page.waitForTimeout(600);
  let p = (await state(page)).parts;
  check(p.series[2] < p.slide[0] + 1 && p.slide[2] === 1280, "side by side: the scan left, the slide right");
  check(page.url().includes(`with=idc%3A${CT}`), "and the address says so");
  await tidy(page, "side by side");
  await shot(page, "laptop-beside");
  const [sx, sy] = middle(p.series);
  const [lx, ly] = middle(p.slide);
  const z1 = (await state(page)).place.view[2];
  const k1 = (await seriesState(page)).slice;
  await page.mouse.move(sx, sy);
  for (let i = 0; i < 3; i++) await page.mouse.wheel(0, 120);
  await until(page, (k) => window.patina.page().series.slice > k, k1, 5000);
  check((await state(page)).place.view[2] === z1, "scrolling the scan leaves the slide alone");
  await page.waitForTimeout(500);
  const k2 = (await seriesState(page)).slice;
  await page.mouse.move(lx, ly);
  await page.mouse.wheel(0, -240);
  await until(page, (z) => window.patina.page().place.view[2] > z, z1, 5000);
  check((await seriesState(page)).slice === k2, "and scrolling the slide leaves the scan alone");
  const url = page.url();
  await page.reload();
  await both(page);
  await scanUp(page);
  check(new URL(page.url()).hash.split("&view")[0] === new URL(url).hash.split("&view")[0], "the address reopens both");
  await page.getByRole("button", { name: "Side by side" }).click();
  await only(page, "slide");
  check(!page.url().includes("with="), "the button again leaves the slide alone");

  // An old link to the scan alone lands in its project, on its slice.
  await page.goto("about:blank");
  await page.goto(`${origin}/app/#radiology=idc:${CT}&slice=50&window=1500,-600`);
  await scanUp(page);
  s = await seriesState(page);
  check(s.slice === 50 && String(s.window) === "1500,-600", `a link to a scan alone keeps its slice and window (${s.slice}, ${s.window})`);
  check(page.url().includes(`/projects/${KIDNEY}/scans/`) && (await flip(page, "H&E").count()) === 1, "and finds the patient it belongs to");

  // CT, PET and H&E of one patient.
  await page.goto(`${origin}/app/#/projects/${LUNG}`);
  await page.getByRole("link", { name: "Open side by side" }).click();
  await both(page);
  await scanUp(page);
  const names = await page.getByRole("group", { name: "Which image" }).getByRole("button").allInnerTexts();
  check(names.join().startsWith("CT,PET,H&E"), `the lung patient flips between ${names.filter(Boolean).join(", ")}`);
  await flip(page, "PET").click();
  await only(page, "series");
  await scanUp(page);
  check((await seriesState(page)).modality === "PT", "PET opens the PET");
  await tidy(page, "PET");
  await shot(page, "laptop-pet");
  check(!page.errors.length, `no page errors (${page.errors.join("; ")})`);
  await page.context().close();
}

async function phone() {
  const page = await visitor(devices["Pixel 7"]);
  await page.goto(`${origin}/app/#/projects/${KIDNEY}`);
  await page.locator("a.tile.scan").tap();
  await scanUp(page);
  await page.waitForTimeout(500);
  await tidy(page, "phone CT");
  await shot(page, "phone-ct");
  const cdp = await page.context().newCDPSession(page);
  const swipe = async ([x, y], dy) => {
    const at = (type, points) => cdp.send("Input.dispatchTouchEvent", { type, touchPoints: points });
    await at("touchStart", [{ x, y }]);
    for (let i = 1; i <= 10; i++) {
      await at("touchMove", [{ x, y: y + (dy * i) / 10 }]);
      await page.waitForTimeout(16);
    }
    await at("touchEnd", []);
    await page.waitForTimeout(250);
  };
  const at = middle((await state(page)).parts.series);
  let a = await seriesState(page);
  await swipe(at, -120);
  let b = await seriesState(page);
  check(b.slice > a.slice, `a swipe moves through slices (${a.slice} → ${b.slice})`);
  check((await page.locator(".toast.ask").innerText()).startsWith("Swiping moves through the slices"), "and the first one says so");
  await tidy(page, "phone hint");
  await shot(page, "phone-hint");
  await page.getByRole("button", { name: "Close hint" }).tap();
  check(!(await page.locator(".toast.ask").count()), "a tap on × closes it");
  await swipe(at, 60);
  check(!(await page.locator(".toast.ask").count()), "and it stays away");
  await page.getByRole("group", { name: "Swipe on a scan" }).getByRole("button", { name: "Window" }).tap();
  a = await seriesState(page);
  await swipe(at, -100);
  b = await seriesState(page);
  check(b.slice === a.slice && String(b.window) !== String(a.window), "switched, a swipe sets the contrast");
  await page.getByRole("group", { name: "Swipe on a scan" }).getByRole("button", { name: "Slices" }).tap();

  await page.getByRole("button", { name: "Look", exact: true }).tap();
  await page.getByRole("button", { name: "Lung", exact: true }).tap();
  await until(page, () => window.patina.page().series.preset === "Lung", null, 5000);
  check(true, "the Look sheet sets the contrast");
  await shot(page, "phone-look");
  await page.getByRole("button", { name: "Close panel" }).tap();

  await flip(page, "H&E").tap();
  await slideUp(page);
  await only(page, "slide");
  await page.waitForTimeout(500);
  await tidy(page, "phone H&E");
  await shot(page, "phone-he");
  await page.getByRole("region", { name: "Privacy notice" }).getByRole("button", { name: "OK" }).tap();
  await page.getByRole("button", { name: "Side by side" }).tap();
  await both(page);
  await page.waitForTimeout(1000);
  const p = (await state(page)).parts;
  check(p.series[3] < p.slide[1] + 1, "side by side stacks: the scan above, the slide below");
  await tidy(page, "phone side by side");
  await shot(page, "phone-beside");
  a = await seriesState(page);
  const v = (await state(page)).place.view;
  await swipe(middle(p.slide), -60);
  check((await seriesState(page)).slice === a.slice && String((await state(page)).place.view) !== String(v), "a swipe below moves the slide, not the scan");
  check(!page.errors.length, `no page errors (${page.errors.join("; ")})`);
  await page.context().close();
}

try {
  for (const [name, f] of [["laptop", laptop], ["phone", phone]]) {
    if (part && part !== name) continue;
    console.log(`---- ${name}`);
    await f().catch((e) => check(false, `${name}: ${e.stack}`));
  }
} finally {
  await browser.close();
  close();
}
if (failures.length) {
  console.error(`${failures.length} checks failed`);
  process.exit(1);
}
console.log("all scan and slide checks passed");
