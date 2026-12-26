// From a patient's CT into the slide and back by zooming, end to end on a
// server holding a real CT study from the Imaging Data Commons and a slide
// of the same patient (see server.mjs): put the slide's box on the CT, zoom
// into it until the slide opens, zoom back out until the CT returns. At a
// laptop and a phone size.
//
//   scripts/build-web.sh
//   cargo build -p patina-server
//   node e2e/radiology/zoom-in.mjs [--part laptop|phone]
//
// Screenshots go to e2e-out/zoom-in-*.png.
import { mkdirSync } from "node:fs";
import { createRequire } from "node:module";
import { launchArgs, radiologyServer, seriesState, signedIn, until } from "./server.mjs";

const { chromium, devices } = createRequire(import.meta.url)("playwright");
const pi = process.argv.indexOf("--part");
const part = pi < 0 ? null : process.argv[pi + 1];
mkdirSync("e2e-out", { recursive: true });
const failures = [];
const check = (ok, what) => {
  if (!ok) failures.push(what);
  console.log(`${ok ? "ok  " : "FAIL"} ${what}`);
};

const srv = await radiologyServer();
const base = `${srv.url}/api/v1/projects/${srv.project}`;
const api = async (method, path) => {
  const r = await fetch(base + path, { method, headers: { authorization: `Bearer ${srv.token}` } });
  if (!r.ok) throw new Error(`${method} ${path}: ${r.status} ${await r.text()}`);
  return r.status === 204 ? null : r.json();
};
const slide = (await api("GET", "/slides"))[0].id;
const kept = async () => (await api("GET", "/findings")).findings;
/// A reused data folder keeps what an earlier run drew.
async function clean() {
  for (const f of await kept()) await api("DELETE", `/findings/${f.id}`);
}

const browser = await chromium.launch({ args: launchArgs });
const parts = (page) =>
  page.evaluate(() => {
    const { left, top } = document.querySelector("#patina").getBoundingClientRect();
    return Object.fromEntries(Object.entries(window.patina.page().parts).map(([k, r]) => [k, r && [r[0] + left, r[1] + top, r[2] + left, r[3] + top]]));
  });
const scanUp = (page) => until(page, () => window.patina?.page?.()?.series?.shown && window.patina.page().parts.series && !window.patina.page().parts.slide && !document.querySelector(".busy"), null, 20000);
const slideUp = (page) => until(page, () => window.patina?.page?.()?.parts?.slide && !window.patina.page().parts.series && window.patina.page().place.view && !document.querySelector(".busy"), null, 20000);
const middle = ([x0, y0, x1, y1]) => [(x0 + x1) / 2, (y0 + y1) / 2];
const shot = (page, name) => page.screenshot({ path: `e2e-out/zoom-in-${name}.png` });
const zoomOf = (page) => page.evaluate(() => window.patina.page().place.view[2]);
/// The one box kept, checked: on the slice shown, as large as the slide.
async function placed(slice) {
  let list = [];
  for (let i = 0; i < 100 && !list.length; i++) {
    await new Promise((r) => setTimeout(r, 50));
    list = await kept();
  }
  const m = list[0]?.marks[0];
  check(m?.slide === slide && m.slice === slice, "the slide's box is kept, on the slice it was put on");
  return m;
}

/// Zoom with `step` until `there`, at most `most` times.
async function until_(page, step, there, most) {
  for (let i = 0; i < most; i++) {
    if (await page.evaluate(there)) return true;
    await step();
    await page.waitForTimeout(60);
  }
  return page.evaluate(there);
}
const onSlide = () => !!window.patina.page().parts.slide && !window.patina.page().parts.series;
const onScan = () => !!window.patina.page().parts.series && !window.patina.page().parts.slide;

/// In and out again with `zoomIn` and `zoomOut`, from the scan.
async function there_and_back(page, how, zoomIn, zoomOut) {
  const before = await seriesState(page);
  check(await until_(page, zoomIn, onSlide, 80), `${how}: zooming into the box opens the slide`);
  await slideUp(page);
  await until(page, () => /opened from its box, which was placed by hand/.test(document.querySelector(".toast")?.textContent ?? ""), null, 5000);
  check(true, `${how}: and says that the box was placed by hand`);
  await page.waitForTimeout(700);
  // A quarter in, then out: a small zoom out does not leave the slide.
  const fit = await zoomOf(page);
  await zoomIn();
  await zoomOut();
  await page.waitForTimeout(300);
  check(await page.evaluate(onSlide), `${how}: the slide stays while it is zoomed about its fitted size`);
  check(fit > 0 && (await until_(page, zoomOut, onScan, 80)), `${how}: zooming out returns to the scan`);
  await scanUp(page);
  await page.waitForTimeout(800);
  const after = await seriesState(page);
  check(after.slice === before.slice, `${how}: on the same slice (${before.slice}, now ${after.slice})`);
  check(await page.evaluate(onScan), `${how}: and it stays there`);
}

async function laptop() {
  await clean();
  const { context, page, errors } = await signedIn(browser, srv, { viewport: { width: 1280, height: 800 } });
  await page.goto(`${srv.url}/app/shell/#/projects/${srv.project}`);
  await page.locator("a.tile.scan").click();
  await scanUp(page);
  await page.getByRole("button", { name: "Place the H&E slide on the CT" }).click();
  const tip = page.locator(".stage-tip");
  await tip.waitFor();
  check(/Its box is the size of the slide/.test(await tip.innerText()), `the box takes the slide's own size (${await tip.innerText()})`);
  const mid = middle((await parts(page)).series);
  const at = [mid[0] + 210, mid[1] + 40];
  await page.mouse.move(...at, { steps: 4 });
  await shot(page, "laptop-placing");
  const { slice } = await seriesState(page);
  await page.mouse.click(...at);
  const m = await placed(slice);
  const mm = [0, 1].map((i) => (Math.max(...m.points.map((q) => q[i])) - Math.min(...m.points.map((q) => q[i]))) * m.spacing[1 - i]);
  const size = await page.evaluate(async ([p, s]) => {
    const all = await fetch(`/api/v1/projects/${p}/slides/query`).then((r) => r.json());
    const uri = all.find((x) => x.id === s).uri;
    return { uri, info: await fetch(`/api/v1/images/${uri.split("/").pop()}/info`).then((r) => (r.ok ? r.json() : null)) };
  }, [srv.project, slide]);
  const want = size.info && [size.info.levels[0].width, size.info.levels[0].height].map((px) => (px * size.info.microns_per_pixel) / 1000);
  check(want && mm.every((v, i) => Math.abs(v - want[i]) < 0.05), `${mm.map((v) => v.toFixed(2))} mm on the CT, ${want?.map((v) => v.toFixed(2))} mm as the slide has it`);
  const list = page.getByRole("list", { name: "Findings" });
  await list.getByText("The scan and the slide are not registered").waitFor({ timeout: 5000 });
  check((await list.getByRole("button", { name: /Outline it on/ }).count()) === 0, "a slide's box is not offered an outline on the slide");
  check((await page.getByRole("button", { name: /^Place .* on the CT$/ }).count()) === 0, "a slide has one box on a scan");
  // Its button brings the box to the middle, at a size to see around it.
  await list.getByRole("button", { name: /^Go to .* on the CT/ }).click();
  await until(page, () => window.patina.page().series.zoom > 1.5, null, 5000);
  check(await page.evaluate(onScan), "going to the box does not open the slide yet");
  await page.waitForTimeout(400);
  await shot(page, "laptop-box");

  // With the pointer: Ctrl and the wheel on a scan, the wheel on a slide.
  // The buttons are at the middle of what no card covers.
  const buttons = (page, name) => page.getByRole("button", { name, exact: true }).click();
  await there_and_back(page, "buttons", () => buttons(page, "Zoom in"), () => buttons(page, "Zoom out"));
  await shot(page, "laptop-back");
  const clear = await page.evaluate(() => [(312 + innerWidth) / 2, innerHeight / 2]);
  await page.mouse.move(...clear);
  const wheel = async (dy) => {
    const scan = await page.evaluate(onScan);
    if (scan) await page.keyboard.down("Control");
    await page.mouse.wheel(0, dy);
    if (scan) await page.keyboard.up("Control");
  };
  await there_and_back(page, "wheel", () => wheel(-60), () => wheel(60));

  // Opened in any other way, a slide has no way back by zooming.
  await page.getByRole("group", { name: "Which image" }).getByRole("button", { name: "H&E", exact: true }).click();
  await slideUp(page);
  for (let i = 0; i < 6; i++) await buttons(page, "Zoom out");
  await page.waitForTimeout(500);
  check(await page.evaluate(onSlide), "a slide opened with the CT | H&E button stays when it is zoomed out");
  check(!errors.length, `no page errors (${errors.join("; ")})`);
  await context.close();
}

async function phone() {
  await clean();
  const { context, page, errors } = await signedIn(browser, srv, devices["Pixel 7"]);
  const cdp = await context.newCDPSession(page);
  const touch = (type, touchPoints) => cdp.send("Input.dispatchTouchEvent", { type, touchPoints });
  /// Two fingers about `c`, from `a` to `b` pixels apart.
  const pinch = async (c, a, b) => {
    const at = (d) => [{ x: c[0], y: c[1] - d / 2, id: 0 }, { x: c[0], y: c[1] + d / 2, id: 1 }];
    await touch("touchStart", at(a));
    for (let i = 1; i <= 10; i++) {
      await touch("touchMove", at(a + ((b - a) * i) / 10));
      await page.waitForTimeout(16);
    }
    // One finger lifts just before the other.
    await touch("touchEnd", at(b).slice(0, 1));
    await touch("touchMove", [{ x: c[0], y: c[1] - b / 2 - 40, id: 0 }]);
    await touch("touchEnd", []);
  };
  await page.goto(`${srv.url}/app/shell/#/projects/${srv.project}`);
  await page.locator("a.tile.scan").tap();
  await scanUp(page);
  const sheet = page.locator(".sheet");
  const look = () => page.getByRole("button", { name: "Look", exact: true }).tap();
  await look();
  await shot(page, "phone-sheet");
  await sheet.getByRole("button", { name: "Place the H&E slide on the CT" }).tap();
  await page.getByRole("button", { name: /^Click|^Tap/ }).waitFor();
  const mid = middle((await parts(page)).series);
  const { slice } = await seriesState(page);
  await page.touchscreen.tap(mid[0] - 40, mid[1] + 20);
  await placed(slice);
  await look();
  await sheet.getByRole("button", { name: /^Go to .* on the CT/ }).tap();
  await until(page, () => window.patina.page().series.zoom > 1.5, null, 5000);
  await page.waitForTimeout(400);
  check((await seriesState(page)).slice === slice, "a tap puts the box down without moving through slices");
  await shot(page, "phone-box");
  // The middle of the picture, between the bars.
  const c = await page.evaluate(() => [innerWidth / 2, (114 + innerHeight - 128) / 2]);
  await there_and_back(page, "pinch", () => pinch(c, 90, 180), () => pinch(c, 180, 90));
  await shot(page, "phone-back");
  check(!errors.length, `no page errors (${errors.join("; ")})`);
  await context.close();
}

try {
  if (part !== "phone") await laptop();
  if (part !== "laptop") await phone();
} catch (e) {
  failures.push(String(e));
  console.error(e);
  for (const c of browser.contexts()) for (const p of c.pages()) await shot(p, "failed");
} finally {
  await browser.close();
  srv.stop();
}
console.log(failures.length ? `${failures.length} failed` : "all zoom checks passed");
process.exit(failures.length ? 1 : 0);
