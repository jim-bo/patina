// From a patient's CT to the PET of the same examination, on public scans of
// one patient with two (TCGA-50-5072, read from the Imaging Data Commons;
// #766). Each has two CTs or PETs of one name, and nothing in the names says
// which go together:
//
// - the CT | PET switch opens the one of the same examination, both ways;
// - "Outline it on the PET" does too, at the level of the outline;
// - with none of the same examination, both ask or say so.
//   At a laptop and a phone size.
//
//   scripts/build-web.sh
//   cargo build -p patina-server
//   node e2e/radiology/same-exam.mjs
//
// Screenshots go to e2e-out/same-exam-*.png.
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
const scan = (id, name, modality, images) => ({ key: `idc:${id}`, case: "TCGA-50-5072", name, modality, images });
const CT = [scan("60fff144-e00b-426d-acf6-90a3ac806e7a", "LUNG WINDOWS", "CT", 348), scan("e099202c-836d-48d1-bb06-fed1566c96d8", "LUNG WINDOWS", "CT", 348)];
const PET = [scan("8e79d73c-56c1-4f2a-991e-1d4bcfe679c4", "WB_2D AC", "PET", 267), scan("635e3337-7179-4e97-9438-9dbf9fa4b9f4", "WB_2D AC", "PET", 267)];
// Of a third examination, which has no PET.
const ALONE = scan("e6a8f997-9c5e-4147-baff-72b7930cfcb4", "Recon 2:", "CT", 65);

const srv = await radiologyServer({
  fill: async (api) => {
    const p = await api("POST", "/projects", { name: "Same examination", description: "Public scans of one patient." });
    const id = p.id ?? p.info.id;
    await api("PUT", `/projects/${id}/scans/tcga-luad`, { catalog: "tcga-luad", title: "TCGA-LUAD", scans: [...CT, ALONE, ...PET] });
    return id;
  },
});
const browser = await chromium.launch({ args: launchArgs });
const base = `${srv.url}/api/v1/projects/${srv.project}/findings`;
const auth = { authorization: `Bearer ${srv.token}`, "content-type": "application/json" };

async function run(size, options) {
  const { context, page, errors } = await signedIn(browser, srv, options);
  const phone = size === "phone";
  const shot = (name) => page.screenshot({ path: `e2e-out/same-exam-${size}-${name}.png` });
  const up = (s) =>
    until(page, (key) => location.hash.includes(key) && window.patina?.page?.()?.series?.shown && !window.patina.page().series.opening && !document.querySelector(".busy"), s.key.slice(4), 60000);
  const open = async (s, slice) => {
    await page.goto("about:blank");
    await page.goto(`${srv.url}/app/shell/#/projects/${srv.project}/scans/${s.key.slice(4)}${slice == null ? "" : `?slice=${slice}`}`);
    await up(s);
    return page.evaluate(() => window.patina.run("series.state"));
  };
  const flip = (label) => page.getByRole("group", { name: "Which image" }).getByRole("button", { name: label, exact: true }).click();
  const opens = async (want, what) => {
    await page.waitForFunction((others) => others.some((k) => location.hash.includes(k)), [...CT, ALONE, ...PET].filter((s) => s.modality === want.modality).map((s) => s.key.slice(4)), { timeout: 30000 });
    const got = page.url();
    check(got.includes(want.key.slice(4)), `${size}: ${what}`);
    await up([...CT, ALONE, ...PET].find((s) => got.includes(s.key.slice(4))));
  };
  const asked = page.getByRole("dialog", { name: "Which PET?" });

  for (const k of [1, 0]) {
    await open(CT[k]);
    await flip("PET");
    await opens(PET[k], `from CT ${k + 1} the switch opens the PET of that examination`);
  }
  const pet = await open(PET[1], 192);
  await flip("CT");
  await opens(CT[1], "and from PET 2 the CT of its own");
  const near = (what, a, b) => check(Math.abs(a.location_mm - b.location_mm) <= a.slice_spacing_mm, `${size}: ${what} (${a.location_mm.toFixed(1)} mm for ${b.location_mm.toFixed(1)} mm)`);
  const state = () => page.evaluate(() => window.patina.run("series.state"));
  await page.waitForTimeout(500);
  near("at the level that was shown", await state(), pet);

  // A finding on CT 2, drawn on another slice than the one that is shown.
  const s = await open(CT[1], 250);
  const mark = { on: "scan", scan: CT[1].key, series: s.series_instance_uid, instance: s.sop_instance_uid, slice: s.slice, closed: false, points: [[200, 200], [260, 200]], spacing: s.pixel_spacing_mm };
  const made = await (await fetch(base, { method: "POST", headers: auth, body: JSON.stringify({ name: `Mass, ${size}`, color: "#ffb224", marks: [mark] }) })).json();
  const outline = async () => {
    if (phone) await page.getByRole("button", { name: "Look", exact: true }).click();
    await page.getByRole("button", { name: `Mass, ${size}`, exact: true }).click();
    await page.getByRole("button", { name: "Outline it on the PET" }).click();
  };
  await open(CT[1], 100);
  await outline();
  await opens(PET[1], "a finding on CT 2 is outlined on the PET of that examination");
  await until(page, () => window.patina.page().series.marks?.drawing ?? document.querySelector(".stage-tip, .dock .wide"), null, 20000);
  near("at its level", await state(), s);
  await shot("outline");
  await page.keyboard.press("Escape");
  await fetch(`${base}/${made.id}`, { method: "DELETE", headers: auth });

  // No PET is of this one's examination.
  await open(ALONE);
  await flip("PET");
  await asked.waitFor({ timeout: 20000 });
  check((await asked.getByRole("listitem").count()) === 2, `${size}: with no PET of the examination it asks which`);
  await page.waitForTimeout(300);
  await shot("asks");
  await asked.getByRole("button", { name: "Cancel" }).click();
  check(page.url().includes(ALONE.key.slice(4)), `${size}: Cancel stays`);
  await flip("PET");
  await asked.getByRole("button", { name: /2nd with this name/ }).click();
  await opens(PET[1], "and opens the one chosen");
  await open(ALONE);
  await flip("PET");
  await asked.waitFor({ timeout: 20000 }).then(() => check(true, `${size}: it asks again the next time`), () => check(false, `${size}: it asks again the next time`));
  await asked.getByRole("button", { name: /2nd with this name/ }).click();
  await opens(PET[1], "and again opens the one chosen");
  await flip("CT");
  await opens(CT[1], "whose own CT is the one it goes back to");
  check(!errors.length, `${size}: no page errors (${errors.join("; ")})`);
  await context.close();
}

try {
  await Promise.all([run("laptop", { viewport: { width: 1280, height: 800 } }), run("phone", devices["Pixel 7"])]);
} catch (e) {
  check(false, String(e.stack ?? e));
}
await browser.close();
srv.stop();
console.log(failures.length ? `${failures.length} failed` : "all passed");
process.exit(failures.length ? 1 : 0);
