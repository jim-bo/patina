// Outlines stored with a scan in a project's DICOM archive: a real CT study
// from the Imaging Data Commons whose masks (DICOM Segmentation) and
// radiotherapy contours (RTSTRUCT) were pulled along with it. They are drawn
// and listed by themselves, each with what its file says about how it was
// made. At a laptop and a phone size.
//
//   scripts/build-web.sh
//   cargo build -p patina-server
//   node e2e/radiology/stored-outlines.mjs
//
// Give it its own RAD_DATA: the study is not the one the other checks use
// (CPTAC-PDA, CC BY 4.0, 64 MB). Screenshots go to e2e-out/stored-*.png.
import { mkdirSync } from "node:fs";
import { createRequire } from "node:module";
import { launchArgs, radiologyServer, signedIn, seriesState, until } from "./server.mjs";

process.env.RAD_STUDY ||= "1.3.6.1.4.1.14519.5.2.1.3320.3273.169391583962999379678551500250";
const { chromium, devices } = createRequire(import.meta.url)("playwright");
mkdirSync("e2e-out", { recursive: true });
const failures = [];
const check = (ok, what) => {
  if (!ok) failures.push(what);
  console.log(`${ok ? "ok  " : "FAIL"} ${what}`);
};
const shot = (page, name) => page.screenshot({ path: `e2e-out/stored-${name}.png` });
const noneCut = (page) =>
  page.evaluate(() => ![...document.querySelectorAll(".published *")].some((e) => { const r = e.getBoundingClientRect(); return r.width && (r.left < 0 || r.right > innerWidth + 1); }) && document.documentElement.scrollWidth <= innerWidth + 1);
const read = (page) =>
  until(page, () => {
    const s = window.patina?.page?.()?.series;
    return s?.shown && s.outlines.length && s.outlines.every((m) => m.status !== "loading") && !document.querySelector(".busy");
  });

const srv = await radiologyServer();
const browser = await chromium.launch({ args: launchArgs });
const at = `${srv.url}/app/shell/#/projects/${srv.project}/studies/${srv.study}`;
try {
  {
    const { page, errors } = await signedIn(browser, srv, { viewport: { width: 1280, height: 800 }, deviceScaleFactor: 2 });
    const t0 = Date.now();
    await page.goto(at);
    await read(page);
    console.log(`     read ${Date.now() - t0} ms after opening the study`);
    const s = await seriesState(page);
    const ready = s.outlines.filter((m) => m.status === "ready");
    for (const m of s.outlines) console.log(`     ${m.status} "${m.title ?? ""}" ${m.how ?? m.error ?? ""} ${(m.structures ?? []).map((x) => x.name)}`);
    check(s.outlines.length > 1 && s.outlines.every((m) => m.stored), `the study's ${s.outlines.length} files of outlines are found`);
    check(ready.flatMap((m) => m.structures).every((x) => x.on === (x.made !== "automatic")), "what software made starts hidden");
    check(ready.every((m) => !m.structures.some((x) => x.name === m.title)), "each structure has its own name");
    check((await page.getByRole("group", { name: "Which image" }).getByRole("button", { name: "CT", exact: true }).count()) === 1, "the scan is called CT, not after its masks");
    check(ready.length > 1 && ready.every((m) => m.how.startsWith("The file")), "each one read says how it was made");
    await page.getByRole("button", { name: "Outlines stored with the scan" }).waitFor({ timeout: 5000 });
    check(!(await page.getByRole("button", { name: "Published outlines" }).count()), "and they are not called published");
    const m = ready.find((m) => m.here && m.structures.some((x) => x.slices));
    const x = m.structures.find((x) => x.slices);
    const card = page.locator(".published").nth(s.outlines.filter((o) => o.status !== "elsewhere").indexOf(m));
    await card.getByRole("button", { name: x.name }).first().click();
    await until(page, (n) => window.patina.page().series.slice === n && window.patina.page().series.shown, x.best, 10000);
    check(true, `a click on ${x.name} goes to the slice with most of it (${x.best + 1})`);
    await page.waitForTimeout(500);
    check(await noneCut(page), "nothing is cut off at 1280");
    await shot(page, "laptop");
    const big = ready.findIndex((m) => m.structures.length > 8);
    const all = page.locator(".published").filter({ hasText: ready[big].title });
    await all.getByRole("button", { name: /^Show all of/ }).click();
    await until(page, (src) => window.patina.page().series.outlines.find((m) => m.source === src).structures.every((x) => x.on), ready[big].source, 5000);
    await all.getByRole("button", { name: / structures$/ }).click();
    await all.locator("li").first().waitFor({ timeout: 5000 });
    check(await noneCut(page), "a long file shows at once and unfolds");
    await page.waitForTimeout(800);
    await shot(page, "laptop-all");
    await card.getByRole("button", { name: `Hide ${x.name}` }).first().click();
    await card.getByRole("button", { name: `Show ${x.name}` }).first().waitFor({ timeout: 5000 });
    check(true, "the eye hides it");
    check(!errors.length, `no page errors (${errors.join("; ")})`);
    await page.context().close();
  }
  {
    const { page, errors } = await signedIn(browser, srv, devices["Pixel 7"]);
    await page.goto(at);
    await read(page);
    await page.getByRole("button", { name: "Look", exact: true }).tap();
    await page.locator(".published").first().waitFor({ timeout: 5000 });
    check(await noneCut(page), "nothing is cut off on a phone");
    await shot(page, "phone-list");
    await page.locator(".published li button").first().tap();
    await page.locator(".published").first().waitFor({ state: "detached", timeout: 5000 });
    await page.waitForTimeout(800);
    await shot(page, "phone");
    check(!errors.length, `no page errors on a phone (${errors.join("; ")})`);
    await page.context().close();
  }
} catch (e) {
  failures.push(String(e));
  console.error(e);
}
await browser.close();
srv.stop();
console.log(failures.length ? `${failures.length} failed` : "all passed");
process.exit(failures.length ? 1 : 0);
