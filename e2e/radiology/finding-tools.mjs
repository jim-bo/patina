// The shape picked is the shape drawn, also when it is picked after "New
// finding" (#767), on a scan and on a slide; and a message about one image
// names it over another (#768). On small public scans of two patients, read
// from the Imaging Data Commons, and a made-up slide.
//
//   scripts/build-web.sh
//   cargo build -p patina-server
//   node e2e/radiology/finding-tools.mjs
//
// Screenshots go to e2e-out/finding-tools-*.png.
import { mkdirSync } from "node:fs";
import { createRequire } from "node:module";
import { launchArgs, radiologyServer, signedIn, until } from "./server.mjs";

const { chromium } = createRequire(import.meta.url)("playwright");
mkdirSync("e2e-out", { recursive: true });
const failures = [];
let nameless;
const check = (ok, what) => {
  if (!ok) failures.push(what);
  console.log(`${ok ? "ok  " : "FAIL"} ${what}`);
};
const CT = { key: "idc:e6a8f997-9c5e-4147-baff-72b7930cfcb4", case: "TCGA-50-5072", name: "Recon 2:", modality: "CT", images: 65 };
const OTHER = { key: "idc:5de6ba40-cc12-46e0-a41c-eefe47f2a1f4", case: "TCGA-50-5946", name: "Recon 2:", modality: "CT", images: 66 };
// Without a patient's name, as a scan of patient data is.
const NAMELESS = { key: "idc:e6a8f997-9c5e-4147-baff-72b7930cfcb4", case: "", name: "Study", modality: "CT", images: 65 };
const srv = await radiologyServer({
  fill: async (api) => {
    const p = await api("POST", "/projects", { name: "Finding tools", description: "Public scans of two patients." });
    const id = p.id ?? p.info.id;
    await api("PUT", `/projects/${id}/scans/tcga-luad`, { catalog: "tcga-luad", title: "TCGA-LUAD", scans: [CT, OTHER] });
    await api("POST", `/projects/${id}/slides`, { name: "TCGA-50-5072 H&E", uri: "patina:demo" });
    const q = await api("POST", "/projects", { name: "Follow-up", description: "One public scan." });
    await api("PUT", `/projects/${q.id ?? q.info.id}/scans/tcga-luad`, { catalog: "tcga-luad", title: "TCGA-LUAD", scans: [NAMELESS] });
    nameless = q.id ?? q.info.id;
    return id;
  },
});
const browser = await chromium.launch({ args: launchArgs });
const { page, errors } = await signedIn(browser, srv, { viewport: { width: 1280, height: 800 } });
const api = async (path) => (await fetch(`${srv.url}/api/v1/projects/${srv.project}${path}`, { headers: { authorization: `Bearer ${srv.token}` } })).json();
const go = async (path, ready) => {
  await page.goto(`${srv.url}/app/shell/#/projects/${srv.project}/${path}`);
  await until(page, ready, null, 60000);
};
const scanUp = () => window.patina?.page?.()?.series?.shown && !document.querySelector(".busy");
const slideUp = () => window.patina?.page?.()?.parts?.slide && window.patina.page().place.view && !document.querySelector(".busy");
const shape = (name) => page.getByRole("group", { name: "Shape to draw" }).getByRole("button", { name }).click();
const drag = async (part) => {
  const [x0, y0, x1, y1] = await page.evaluate((k) => window.patina.page().parts[k], part);
  const [x, y] = [(x0 + x1) / 2, (y0 + y1) / 2];
  await page.mouse.move(x, y);
  await page.mouse.down();
  await page.mouse.move(x + 70, y + 50, { steps: 8 });
  await page.mouse.up();
};
const next = async (n) => {
  for (let i = 0; i < 60; i++) {
    const { findings } = await api("/findings");
    if (findings.length === n) return findings.at(-1).marks[0];
    await page.waitForTimeout(250);
  }
  throw new Error(`no finding number ${n}`);
};

try {
  await go(`scans/${CT.key.slice(4)}`, scanUp);
  for (const [n, first, then, points] of [[1, "Ellipse", "Ruler", 2], [2, "Ruler", "Box", 4]]) {
    await shape(first);
    await page.getByRole("button", { name: "New finding on the CT" }).click();
    await page.locator(".stage-tip", { hasText: first }).waitFor();
    await shape(then);
    await page.locator(".stage-tip", { hasText: then }).waitFor();
    await page.waitForTimeout(300);
    await drag("series");
    const m = await next(n);
    check(m.points.length === points, `${then} picked after ${first} on a scan draws a ${then} (${m.points.length} points)`);
  }

  const [slide] = await api("/slides");
  await go(`slides/${slide.id}`, slideUp);
  await shape("Ellipse");
  await page.getByRole("button", { name: "New finding on the H&E" }).click();
  await page.locator(".stage-tip", { hasText: "Ellipse" }).waitFor();
  await shape("Box");
  await page.waitForTimeout(500);
  await drag("slide");
  const m = await next(3);
  let ring = null;
  // Annotations are saved a moment later.
  for (let i = 0; i < 60 && !ring; i++) {
    const { features } = (await api(`/slides/${slide.id}/annotations`)).features;
    ring = features.find((f) => f.id === m.annotation)?.geometry.coordinates[0];
    if (!ring) await page.waitForTimeout(250);
  }
  check(ring?.length === 5, `and on a slide a Box (${ring?.length} points)`);

  // A message about the first patient's scan.
  await go(`scans/${CT.key.slice(4)}`, scanUp);
  const said = "This series can't be outlined: slices 44 and 45 are 10.00 mm apart";
  await page.route("**/findings/*", (r) => (r.request().method() === "PUT" ? r.fulfill({ status: 400, json: { error: "bad_request", message: said } }) : r.continue()));
  await page.locator(".pickf").first().click();
  await page.getByLabel("Finding's name").fill("Another name");
  await page.getByLabel("Finding's name").press("Enter");
  const toast = page.getByRole("alert").filter({ hasText: "slices 44 and 45" });
  await toast.waitFor({ timeout: 10000 });
  check(!(await toast.innerText()).includes("About"), "over its own scan a message is as it was");
  await go(`scans/${OTHER.key.slice(4)}`, () => location.hash.includes("5de6ba40") && window.patina?.page?.()?.series?.shown && !document.querySelector(".busy"));
  await page.waitForTimeout(300);
  const text = (await toast.count()) ? await toast.innerText() : "";
  check(!text || text.includes("TCGA-50-5072"), `over another patient's it says whose it is of: ${text}`);
  await page.screenshot({ path: "e2e-out/finding-tools-elsewhere.png" });
  await go(`scans/${CT.key.slice(4)}`, () => location.hash.includes("e6a8f997") && window.patina?.page?.()?.series?.shown && !document.querySelector(".busy"));
  await page.waitForTimeout(300);
  check((await toast.count()) === 1 && !(await toast.innerText()).includes("About"), "and back on its own it is as it was, until it is closed");

  // One whose patient has no name to show is told apart by its project.
  await toast.getByRole("button", { name: "Close message" }).click();
  await page.evaluate((h) => (location.hash = h), `#/projects/${nameless}/scans/${CT.key.slice(4)}`);
  await page.locator(".slidename", { hasText: "Follow-up" }).waitFor();
  await page.waitForFunction(scanUp, null, { timeout: 60000 });
  await shape("Ruler");
  await page.getByRole("button", { name: "New finding on the CT" }).click();
  await page.waitForTimeout(300);
  await page.route("**/findings", (r) => (r.request().method() === "POST" ? r.fulfill({ status: 400, json: { error: "bad_request", message: said } }) : r.continue()));
  await page.route("**/findings/*", (r) => (r.request().method() === "PUT" ? r.fulfill({ status: 400, json: { error: "bad_request", message: said } }) : r.continue()));
  await drag("series");
  await toast.waitFor({ timeout: 10000 });
  await page.evaluate((h) => (location.hash = h), `#/projects/${srv.project}/scans/${OTHER.key.slice(4)}`);
  await page.locator(".slidename", { hasText: "Finding tools" }).waitFor();
  await page.waitForTimeout(500);
  check((await toast.innerText()).includes("“Study” in Follow-up"), `a scan without a patient's name is told by its project: ${await toast.innerText()}`);

  // Escape closes the list of images.
  await page.locator(".slidename").click();
  await page.locator(".slidemenu").waitFor();
  await page.keyboard.press("Escape");
  await page.waitForTimeout(200);
  check((await page.locator(".slidemenu").count()) === 0, "Escape closes the list of images");
  check(!errors.length, `no page errors (${errors.join("; ")})`);
} catch (e) {
  check(false, String(e.stack ?? e));
}
await browser.close();
srv.stop();
console.log(failures.length ? `${failures.length} failed` : "all passed");
process.exit(failures.length ? 1 : 0);
