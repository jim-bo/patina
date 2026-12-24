// Outlines an agent draws on a scan, on the view-only site (patina.bio):
// listed beside the scan as the agent's and as not saved, tied to their
// slices, hidden, cleared, and still there after a look at the slide. Also
// that a scan offers no task that works on slides only. At a laptop and a
// phone size.
//
//   scripts/build-web.sh
//   node e2e/radiology/agent-marks.mjs SNAPSHOT [DIST] [--part laptop|phone]
//
// SNAPSHOT as for site.mjs. Screenshots go to e2e-out/agent-marks-*.png.
// Keeping one as a finding needs a server: see findings.mjs.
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
  console.error("usage: node e2e/radiology/agent-marks.mjs SNAPSHOT [DIST] [--part laptop|phone]");
  process.exit(2);
}
mkdirSync("e2e-out", { recursive: true });
const failures = [];
const check = (ok, what) => {
  if (!ok) failures.push(what);
  console.log(`${ok ? "ok  " : "FAIL"} ${what}`);
};

const KIDNEY = "770d3e4f-8ddb-4006-be01-50bcd4c9b890";
const CT = "233c2e3c-2f02-493d-9ed8-c5f215502fab";
const { origin, close } = await serveSnapshot(snap, dist);
const proxy = process.env.HTTPS_PROXY ? { server: process.env.HTTPS_PROXY, bypass: "127.0.0.1" } : undefined;
const browser = await chromium.launch({ args: launchArgs, proxy });

const scanUp = (page) => until(page, () => window.patina?.page?.()?.series?.shown && window.patina.page().parts.series && !document.querySelector(".busy"));
const slideUp = (page) => until(page, () => window.patina?.page?.()?.parts?.slide && window.patina.page().place.view && !document.querySelector(".busy"));
const flip = (page, name) => page.getByRole("group", { name: "Which image" }).getByRole("button", { name, exact: true });
const shot = (page, name) => page.screenshot({ path: `e2e-out/agent-marks-${name}.png` });
const tasks = (page) => page.getByRole("navigation", { name: "Task" }).getByRole("button").evaluateAll((all) => all.map((b) => b.ariaLabel || b.innerText.trim()));
const list = (page) => page.getByRole("list", { name: "Drawn by an agent" });
const tidy = async (page, where) => {
  const wide = await page.evaluate(() => {
    const cut = [...document.querySelectorAll(".anns button, .agentdo button")].some((e) => { const r = e.getBoundingClientRect(); return r.left < 0 || r.right > innerWidth + 1; });
    return cut || document.documentElement.scrollWidth > innerWidth + 1;
  });
  check(!wide, `${where}: nothing is cut off`);
};
/// As an agent does: outlines on the slice shown and on the tenth.
const agentDraws = (page) =>
  page.evaluate(async () => {
    const { patina } = window;
    const here = await patina.run("series.state");
    await patina.act("series.slice", { index: 9 });
    const tenth = await patina.run("series.state");
    await patina.act("series.slice", { index: here.slice });
    const box = (s, id, name, color, [x0, y0, x1, y1]) => ({ id, name, color, series: s.series_instance_uid, instance: s.sop_instance_uid, points: [[x0, y0], [x1, y0], [x1, y1], [x0, y1]] });
    return patina.run("series.marks", { marks: [
      box(here, "kidney", "Right kidney and mass", "#ffd93b", [60, 150, 230, 350]),
      box(here, "bone", "Vertebra", "#5aa0ff", [215, 260, 290, 340]),
      box(tenth, "liver", "Liver", "#6fd36f", [80, 150, 260, 300]),
    ] });
  });

async function open(options, press) {
  const context = await browser.newContext(options);
  const page = await context.newPage();
  page.errors = [];
  page.on("pageerror", (e) => page.errors.push(String(e)));
  await page.goto(`${origin}/app/#/projects/${KIDNEY}/scans/${CT}`);
  await scanUp(page);
  await press?.(page);
  return page;
}

async function laptop() {
  const page = await open({ viewport: { width: 1280, height: 800 } });
  check(!(await page.getByRole("navigation", { name: "Task" }).count()), "a scan shows no tabs, since only Look works on it");
  await page.keyboard.press("Control+k");
  const found = await page.getByRole("listbox", { name: "Results" }).innerText();
  check(!/^(Cells|Compare)$/m.test(found), "nor does Find anything list the others");
  await page.keyboard.press("Escape");
  check(!(await list(page).count()), "and nothing is listed before an agent draws");

  await agentDraws(page);
  await list(page).waitFor({ timeout: 5000 });
  const text = (await list(page).innerText()).replace(/\s+/g, " ");
  check(/Right kidney and mass .*slice 45 Vertebra .*slice 45 Liver .*slice 10/.test(text), `each is listed with its slice (${text})`);
  check(await page.getByText("Not saved: it goes when you leave this scan").isVisible(), "and the list says none is saved");
  check(!(await page.getByRole("button", { name: /as a finding/ }).count()), "nothing here offers to save one");
  await tidy(page, "laptop");
  await shot(page, "laptop");

  await list(page).getByRole("button", { name: "Liver" }).click();
  await until(page, () => window.patina.page().series.slice === 9, null, 5000);
  await list(page).locator("[aria-pressed=true]", { hasText: "Liver" }).waitFor({ timeout: 5000 });
  check(true, "a click goes to its slice and picks it");

  await flip(page, "H&E").click();
  await slideUp(page);
  check((await tasks(page)).join() === "Look,Cells,Compare", "the tabs are back on the slide");
  await flip(page, "CT").click();
  await scanUp(page);
  await page.waitForTimeout(500);
  check((await list(page).getByRole("listitem").count()) === 3, "the outlines are still there after a look at the slide");

  await page.getByRole("button", { name: "Hide what an agent drew" }).click();
  await page.getByRole("button", { name: "Show what an agent drew" }).waitFor({ timeout: 5000 });
  const seen = () => page.evaluate(() => window.patina.act("series.agent-marks"));
  check((await seen()).visible === false, "the eye hides them");
  await page.getByRole("button", { name: "Show what an agent drew" }).click();

  await page.getByRole("button", { name: "Clear all" }).click();
  await page.getByRole("button", { name: "Cancel" }).click();
  check((await seen()).marks.length === 3, "Clear asks first");
  await page.getByRole("button", { name: "Clear all" }).click();
  await page.getByRole("button", { name: "Clear", exact: true }).click();
  await list(page).waitFor({ state: "detached", timeout: 5000 });
  check((await seen()).marks.length === 0, "and clears them");
  check(!page.errors.length, `no page errors (${page.errors.join("; ")})`);
  await page.context().close();
}

async function phone() {
  const page = await open(devices["Pixel 7"]);
  check((await tasks(page)).join() === "Look", "a scan on a phone offers Look alone");
  await agentDraws(page);
  await page.getByRole("button", { name: "Look", exact: true }).tap();
  await list(page).waitFor({ timeout: 5000 });
  await tidy(page, "phone");
  await shot(page, "phone-list");
  await list(page).getByRole("button", { name: "Liver" }).tap();
  await until(page, () => window.patina.page().series.slice === 9, null, 5000);
  check(!(await list(page).count()), "a tap goes to its slice and puts the sheet away");
  await scanUp(page);
  await shot(page, "phone-scan");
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
