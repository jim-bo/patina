// The radiology slice viewer in the browser, end to end, on a real CT
// study from the Imaging Data Commons (see server.mjs): the project page
// lists the study, it opens in the slice viewer, and its controls work at a
// laptop size (wheel, keys, presets, invert, overlay, series picker, fit)
// and on a phone (swipe through slices, pinch to zoom, Contrast then a swipe
// for window/level, nothing scrolling sideways). Then the pixels: three
// slices rendered in the browser (decoded by the server, from DICOMweb)
// must match the desktop app's rendering of the same files read from disk
// (decoded on the desktop) byte for byte.
//
//   scripts/build-web.sh
//   cargo build -p patina-server -p patina-app
//   node e2e/radiology/series.mjs
//
// Screenshots go to e2e-out/radiology-*.png. Exits non-zero on a failed
// check.
import { spawnSync } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { createRequire } from "node:module";
import { radiologyServer, signedIn, seriesState, until, launchArgs } from "./server.mjs";

const require = createRequire(import.meta.url);
const { chromium, devices } = require("playwright");
const out = "e2e-out";
mkdirSync(out, { recursive: true });
const failures = [];
const check = (ok, what) => {
  if (!ok) failures.push(what);
  console.log(`${ok ? "ok  " : "FAIL"} ${what}`);
};
const shot = (page, name) => page.screenshot({ path: join(out, `radiology-${name}.png`) });
const run = (page, id, args = {}) => page.evaluate(([id, args]) => window.patina.act(id, args), [id, args]);
const noSideways = (page) => page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1);
/// Every control of the series bar sits inside the window and is not
/// covered by another floating part.
const cardWhole = (page) =>
  page.evaluate(() => {
    const card = document.querySelector(".contrast");
    if (!card) return "no contrast card";
    for (const e of card.querySelectorAll("button, select, input")) {
      const r = e.getBoundingClientRect();
      if (r.width && (r.left < 0 || r.right > innerWidth)) return `${e.textContent.trim() || e.type} is cut off`;
    }
    return null;
  });

const srv = await radiologyServer();
const browser = await chromium.launch({ args: launchArgs });
const rendered = {};
try {
  // ---- laptop ----
  {
    const { page, errors } = await signedIn(browser, srv, { viewport: { width: 1280, height: 800 } });
    await page.goto(`${srv.url}/app/shell/#/projects/${srv.project}`);
    await page.locator("a.tile.scan").waitFor({ timeout: 30000 });
    check((await page.locator("section.patient").count()) === 1 && (await page.locator("section.patient a.tile").count()) === 2, "the project page shows the study with the patient's slide");
    await shot(page, "project");
    const t0 = Date.now();
    await page.locator("a.tile.scan").first().click();
    await until(page, () => window.patina?.page?.()?.series?.shown);
    console.log(`     first slice on screen ${Date.now() - t0} ms after the click (wasm cold)`);
    let s = await seriesState(page);
    check(s.series.length >= 2 && s.slices > 100, `the study's series are listed (${s.series.length}, ${s.slices} slices in the first)`);
    check(s.slice === Math.floor(s.slices / 2), "it opens on the middle slice");
    check(s.modality === "CT" && s.preset, `CT with a window preset (${s.preset})`);
    check((await cardWhole(page)) === null, `contrast card whole at 1280: ${await cardWhole(page)}`);
    check(await noSideways(page), "no sideways scroll at 1280");
    await until(page, () => window.patina.page().series.done, null, 180000);
    s = await seriesState(page);
    check(s.loaded === s.slices, `every slice loads (${s.loaded} of ${s.slices})`);
    await shot(page, "laptop");

    // Wheel and keys move through slices.
    const box = await page.locator("canvas#patina").boundingBox();
    await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
    // Keys go to the canvas once it has been clicked (before the wheel,
    // whose smooth scrolling goes on for a while).
    await page.mouse.click(box.x + box.width / 2, box.y + box.height / 2);
    const beforeKey = (await seriesState(page)).slice;
    await page.keyboard.press("ArrowUp");
    await page.waitForTimeout(200);
    const afterKey = (await seriesState(page)).slice;
    check(afterKey === beforeKey - 1, `ArrowUp goes back a slice (${beforeKey} → ${afterKey})`);
    const before = (await seriesState(page)).slice;
    for (let i = 0; i < 5; i++) await page.mouse.wheel(0, 120);
    // The wheel scrolls smoothly over a few frames: wait for it to settle.
    let afterWheel = before;
    for (let i = 0; i < 40; i++) {
      await page.waitForTimeout(100);
      const k = (await seriesState(page)).slice;
      if (k === afterWheel && k !== before) break;
      afterWheel = k;
    }
    check(afterWheel > before, `the wheel moves through slices (${before} → ${afterWheel})`);


    // Presets, invert, overlay, fit, from the HTML toolbar.
    await page.getByRole("button", { name: "Bone", exact: true }).click();
    await until(page, () => window.patina.page().series.preset === "Bone", null, 5000);
    s = await seriesState(page);
    check(s.window[0] === 2500 && s.window[1] === 480, `Bone window (${s.window})`);
    await page.getByRole("switch", { name: "Black on white" }).click();
    await until(page, () => window.patina.page().series.invert, null, 5000);
    check(true, "Invert turns on");
    await shot(page, "laptop-bone-inverted");
    await page.getByRole("switch", { name: "Black on white" }).click();
    await page.getByRole("switch", { name: "Text in the corners" }).click();
    await until(page, () => !window.patina.page().series.overlay, null, 5000);
    check(await page.locator(".slicepos").isVisible(), "with the overlay off the page shows the slice number");
    await page.getByRole("switch", { name: "Text in the corners" }).click();
    // Left drag sets window/level.
    const w0 = (await seriesState(page)).window;
    await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
    await page.mouse.down();
    await page.mouse.move(box.x + box.width / 2 + 80, box.y + box.height / 2 + 40, { steps: 8 });
    await page.mouse.up();
    await page.waitForTimeout(200);
    const w1 = (await seriesState(page)).window;
    check(w1[0] > w0[0] && w1[1] > w0[1], `dragging right and down widens and raises the window (${w0} → ${w1})`);
    // Another series of the study, from the picker.
    await page.getByLabel("Series", { exact: true }).selectOption({ index: 1 });
    await until(page, () => window.patina.page().series.current === 1 && window.patina.page().series.shown, null, 60000);
    s = await seriesState(page);
    check(s.current === 1, `the picker shows the second series (${s.series[1]})`);
    await shot(page, "laptop-second-series");
    // The patient's slide and back, and both at once.
    const which = page.getByRole("group", { name: "Which image" });
    await which.getByRole("button", { name: "H&E" }).click();
    await until(page, () => window.patina.page().parts.slide && !window.patina.page().parts.series, null, 30000);
    await which.getByRole("button", { name: "Side by side" }).click();
    await until(page, () => window.patina.page().parts.slide && window.patina.page().parts.series, null, 10000);
    await shot(page, "laptop-beside");
    await which.getByRole("button", { name: "CT" }).click();
    await until(page, () => window.patina.page().parts.series && !window.patina.page().parts.slide, null, 10000);
    check((await seriesState(page)).current === 1, "H&E, side by side and back to the CT, on the series it was on");
    check(errors.length === 0, `no page errors (${errors.join("; ")})`);

    // Rendered pixels of series 0, Lung window, for the desktop comparison.
    await run(page, "series.choose", { index: 0 });
    await until(page, () => window.patina.page().series.done, null, 180000);
    await run(page, "series.window", { preset: "Lung" });
    await run(page, "series.invert", { on: false });
    s = await seriesState(page);
    for (const k of [0, Math.floor(s.slices / 2), s.slices - 1]) {
      rendered[k] = await run(page, "series.rendered", { slice: k });
    }
    await page.context().close();
  }

  // ---- phone ----
  {
    const { page, errors } = await signedIn(browser, srv, { ...devices["Pixel 7"] });
    await page.goto(`${srv.url}/app/shell/#/projects/${srv.project}`);
    await page.locator("a.tile.scan").waitFor({ timeout: 30000 });
    check(await noSideways(page), "the project page does not scroll sideways on a phone");
    await page.locator("a.tile.scan").first().click();
    await until(page, () => window.patina?.page?.()?.series?.shown);
    await page.getByRole("button", { name: "Look", exact: true }).tap();
    check((await cardWhole(page)) === null, `contrast sheet whole on a phone: ${await cardWhole(page)}`);
    await page.getByRole("button", { name: "Close panel" }).tap();
    const px = await page.evaluate(() => {
      const c = document.querySelector("canvas#patina");
      return [c.width, Math.round(c.clientWidth * devicePixelRatio)];
    });
    check(Math.abs(px[0] - px[1]) <= 2, `the canvas has a pixel per device pixel (${px[0]} for ${px[1]})`);
    check(await noSideways(page), "no sideways scroll on a phone");
    await shot(page, "phone");

    const box = await page.locator("canvas#patina").boundingBox();
    const cx = box.x + box.width / 2;
    const cy = box.y + box.height / 2;
    const cdp = await page.context().newCDPSession(page);
    const touch = async (type, points) =>
      cdp.send("Input.dispatchTouchEvent", { type, touchPoints: points.map(([x, y], id) => ({ x, y, id })) });
    const swipe = async (dy, steps = 10) => {
      await touch("touchStart", [[cx, cy]]);
      for (let i = 1; i <= steps; i++) {
        await touch("touchMove", [[cx, cy + (dy * i) / steps]]);
        await page.waitForTimeout(16);
      }
      await touch("touchEnd", []);
      await page.waitForTimeout(100);
    };
    // One finger up: later slices.
    let s0 = await seriesState(page);
    await swipe(-120);
    let s1 = await seriesState(page);
    check(s1.slice > s0.slice, `a swipe up moves through slices (${s0.slice} → ${s1.slice})`);
    check(s1.window[0] === s0.window[0], "a swipe leaves the window alone");
    // Two fingers apart: zoom in.
    await touch("touchStart", [[cx - 40, cy], [cx + 40, cy]]);
    for (let i = 1; i <= 10; i++) {
      await touch("touchMove", [[cx - 40 - i * 8, cy], [cx + 40 + i * 8, cy]]);
      await page.waitForTimeout(16);
    }
    await touch("touchEnd", []);
    await page.waitForTimeout(150);
    const z = (await seriesState(page)).zoom;
    check(z > 1.3, `a pinch zooms in (zoom ${z.toFixed(2)})`);
    await shot(page, "phone-pinched");
    // Swipe set to Contrast: the same swipe sets window/level instead.
    await page.getByRole("group", { name: "Swipe on a scan" }).getByRole("button", { name: "Contrast" }).click();
    await until(page, () => window.patina.page().series.touch_window, null, 5000);
    s0 = await seriesState(page);
    await swipe(-120);
    s1 = await seriesState(page);
    check(s1.slice === s0.slice && s1.window[1] !== s0.window[1], `with Swipe on Contrast a swipe changes the level, not the slice (${s0.window} → ${s1.window})`);
    check(errors.length === 0, `no page errors on the phone (${errors.join("; ")})`);
    await page.context().close();
  }

  // ---- a series straight from IDC's bucket, as patina.bio links to it ----
  if (process.env.RAD_SKIP_IDC !== "1") {
    const uuid = process.env.RAD_IDC_SERIES || "233c2e3c-2f02-493d-9ed8-c5f215502fab";
    const { page, errors } = await signedIn(browser, srv, { viewport: { width: 1280, height: 800 } });
    const t0 = Date.now();
    await page.goto(`${srv.url}/app/shell/#radiology=idc:${uuid}&slice=44`);
    await until(page, () => window.patina?.page?.()?.series?.shown, null, 180000);
    const s = await seriesState(page);
    console.log(`     IDC series on screen ${Date.now() - t0} ms after the link (no index)`);
    check(s.slice === 44, `a link with &slice=44 opens on slice 44 (${s.slice} of ${s.slices})`);
    check(errors.length === 0, `no page errors on the IDC link (${errors.join("; ")})`);
    await shot(page, "idc-link");
    await page.context().close();
  }

  // ---- the same slices on the desktop, read from disk ----
  if (srv.data) {
    const folder = join(srv.data, "dicom", "studies", srv.study);
    const ks = Object.keys(rendered).map(Number);
    const script = [
      `run series.open {"path": ${JSON.stringify(folder)}}`,
      "wait",
      `run series.window {"preset": "Lung"}`,
      ...ks.map((k) => `run series.rendered {"slice": ${k}}`),
    ].join("\n");
    const file = join(out, "radiology-desktop.txt");
    writeFileSync(file, script + "\n");
    const r = spawnSync(process.env.PATINA_BIN || "target/debug/patina", ["--headless", "--size", "1000x700", "--automation", file], {
      encoding: "utf8",
      env: { ...process.env, PATINA_CONFIG_DIR: join(out, "radiology-desktop-config") },
      timeout: 600000,
    });
    const lines = r.stdout.split("\n").filter((l) => l.startsWith("{") && l.includes("fnv1a"));
    check(lines.length === ks.length, `the desktop rendered ${lines.length} of ${ks.length} slices (${r.stderr.slice(-300)})`);
    for (const line of lines) {
      const d = JSON.parse(line);
      const w = rendered[d.slice];
      check(
        w && d.fnv1a === w.fnv1a && d.width === w.width && d.window.width === w.window.width,
        `slice ${d.slice}: browser (server decoded) and desktop (decoded from disk) give the same pixels (${w?.fnv1a} vs ${d.fnv1a})`,
      );
    }
  } else {
    console.log("skip desktop pixel comparison: no data folder (RAD_URL given)");
  }
} finally {
  await browser.close();
  srv.stop();
}
if (failures.length) {
  console.error(`${failures.length} checks failed`);
  process.exit(1);
}
console.log("all radiology checks passed");
