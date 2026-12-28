// What could make a reader believe something wrong about a scan, on public
// scans of one patient (TCGA-50-5072, read from the Imaging Data Commons):
//
// - PET opens with one window whichever slice comes first (#688);
// - PET without attenuation correction, whose values are far below 1, opens
//   as a picture, with one level in the card and the corner (#689);
// - PET values carry the files' unit (#690);
// - with two CT series of one name, a finding says which one its size was
//   measured on (#696). At a laptop and a phone size.
//
//   scripts/build-web.sh
//   cargo build -p patina-server
//   node e2e/radiology/scan-display.mjs
//
// Screenshots go to e2e-out/scan-display-*.png.
import { mkdirSync } from "node:fs";
import { createRequire } from "node:module";
import { launchArgs, radiologyServer, seriesState, signedIn, until } from "./server.mjs";

const { chromium, devices } = createRequire(import.meta.url)("playwright");
mkdirSync("e2e-out", { recursive: true });
const failures = [];
const check = (ok, what) => {
  if (!ok) failures.push(what);
  console.log(`${ok ? "ok  " : "FAIL"} ${what}`);
};
const scan = (id, name, modality, images) => ({ key: `idc:${id}`, case: "TCGA-50-5072", name, modality, images });
const AC = scan("8e79d73c-56c1-4f2a-991e-1d4bcfe679c4", "WB_2D AC", "PT", 267);
const NAC = scan("4603af76-4c01-476e-bce9-f84485f6ca54", "WB_2D NAC", "PT", 267);
const LUNG = [scan("60fff144-e00b-426d-acf6-90a3ac806e7a", "LUNG WINDOWS", "CT", 348), scan("e099202c-836d-48d1-bb06-fed1566c96d8", "LUNG WINDOWS", "CT", 348)];

const srv = await radiologyServer({
  fill: async (api) => {
    const p = await api("POST", "/projects", { name: "Scan display", description: "Public scans of one patient." });
    const id = p.id ?? p.info.id;
    await api("PUT", `/projects/${id}/scans/tcga-luad`, { catalog: "tcga-luad", title: "TCGA-LUAD", scans: [...LUNG, AC, NAC] });
    return id;
  },
});
const at = (s, slice) => `${srv.url}/app/shell/#/projects/${srv.project}/scans/${s.key.slice(4)}${slice == null ? "" : `?slice=${slice}`}`;
const browser = await chromium.launch({ args: launchArgs });
/// Open a scan afresh and wait until its slice and window are final.
async function open(page, s, slice) {
  await page.goto("about:blank");
  await page.goto(at(s, slice));
  await until(page, () => window.patina?.page?.()?.series?.shown && !document.querySelector(".busy"));
  for (let i = 0; i < 1200; i++) {
    const st = await page.evaluate(() => window.patina.run("series.state"));
    if (!st.window_settling) return st;
    await page.waitForTimeout(50);
  }
  throw new Error(`the window of ${s.name} did not settle`);
}
const shot = (page, name) => page.screenshot({ path: `e2e-out/scan-display-${name}.png` });
/// Shares of the slice shown that are black and white.
const greys = (page) =>
  page.evaluate(async () => {
    const { png } = await window.patina.run("series.rendered", { png: true });
    const img = new Image();
    img.src = `data:image/png;base64,${png}`;
    await img.decode();
    const c = new OffscreenCanvas(img.width, img.height).getContext("2d");
    c.drawImage(img, 0, 0);
    const v = c.getImageData(0, 0, img.width, img.height).data.filter((_, i) => i % 4 === 0);
    return { black: v.filter((x) => x === 0).length / v.length, white: v.filter((x) => x === 255).length / v.length };
  });

for (const [size, options] of [["laptop", { viewport: { width: 1280, height: 800 } }], ["phone", devices["Pixel 7"]]]) {
  const { context, page, errors } = await signedIn(browser, srv, options);
  const look = async () => {
    if (size === "phone" && !(await page.locator(".sheet").count())) await page.getByRole("button", { name: "Look", exact: true }).tap();
  };
  const windows = [];
  for (const k of size === "phone" ? [60] : [null, 60, 200]) {
    const s = await open(page, AC, k);
    windows.push(JSON.stringify(s.window));
    check(s.preset === "Auto" && s.unit === "Bq/mL", `${size}: PET at slice ${s.slice}: Auto, W ${s.window.width.toFixed(0)}, ${s.unit}`);
  }
  check(new Set(windows).size === 1, `${size}: one window at every slice`);
  const probe = await page.evaluate(() => window.patina.run("series.probe", { x: 64, y: 64 }));
  check(probe.unit === "Bq/mL", `${size}: a value has its unit (${probe.value} ${probe.unit})`);
  await shot(page, `${size}-pet`);

  await open(page, NAC, 130);
  const g = await greys(page);
  check(g.white < 0.1 && g.black < 0.9, `${size}: uncorrected PET is a picture (${(100 * g.white).toFixed(1)}% white, ${(100 * g.black).toFixed(0)}% black)`);
  await look();
  const [w, l] = (await seriesState(page)).window_text;
  const adjust = page.locator(".contrast .adjust output");
  check(String(await adjust.allInnerTexts()) === String([w, l]) && Number(l) > 0, `${size}: the card has the corner's window, W ${w} L ${l}`);
  const slider = page.locator(".contrast .adjust input").first();
  await slider.press("ArrowLeft");
  await until(page, (was) => Number(window.patina.page().series.window_text[0]) < Number(was), w, 5000);
  check(true, `${size}: and its slider moves it finely`);
  const fits = await adjust.evaluateAll((all) => all.every((o) => o.scrollWidth <= o.clientWidth + 1));
  check(fits, `${size}: and the numbers fit beside it`);
  await shot(page, `${size}-uncorrected`);

  // Measured on one of two alike.
  const s = await open(page, LUNG[0], 60);
  const base = `/projects/${srv.project}/findings`;
  const auth = { authorization: `Bearer ${srv.token}`, "content-type": "application/json" };
  const mark = { on: "scan", scan: LUNG[0].key, series: s.series_instance_uid, instance: s.sop_instance_uid, slice: s.slice, closed: false, points: [[200, 200], [260, 200]], spacing: s.pixel_spacing_mm };
  const made = await (await fetch(`${srv.url}/api/v1${base}`, { method: "POST", headers: auth, body: JSON.stringify({ name: "Mass", color: "#ffb224", marks: [mark] }) })).json();
  for (const [k, said] of [[0, "this scan"], [1, "on LUNG WINDOWS (1st with this name)"]]) {
    await open(page, LUNG[k], 60);
    const name = `LUNG WINDOWS (${["1st", "2nd"][k]} with this name)`;
    check((await page.title()).startsWith(name), `${size}: the scan on screen is called ${name}`);
    const line = page.locator(".slidename small");
    check((await line.innerText()).startsWith(["1st", "2nd"][k]) && (await line.evaluate((o) => { const r = document.createRange(); r.setStart(o.firstChild, 0); r.setEnd(o.firstChild, o.firstChild.length); return r.getBoundingClientRect().right <= o.getBoundingClientRect().right + 1; })), `${size}: and its card says which, in full`);
    await look();
    const spot = page.getByRole("button", { name: "Go to Mass on the CT" });
    await spot.waitFor();
    const text = (await spot.innerText()).replace(/\s+/g, " ");
    check(text.includes(said), `${size}: scan ${k + 1} of the two: ${text}`);
    await shot(page, `${size}-finding-${k + 1}`);
  }
  await fetch(`${srv.url}/api/v1${base}/${made.id}`, { method: "DELETE", headers: auth });
  check(!errors.length, `${size}: no page errors (${errors.join("; ")})`);
  await context.close();
}
await browser.close();
srv.stop();
console.log(failures.length ? `${failures.length} failed` : "all passed");
process.exit(failures.length ? 1 : 0);
