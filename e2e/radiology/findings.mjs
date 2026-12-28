// Findings shared by a patient's CT and slide, end to end on a server
// holding a real CT study from the Imaging Data Commons and a slide of the
// same patient (see server.mjs): draw one on the CT, outline it on the
// slide, go from either outline to the other, side by side, rename it, take
// marks off and delete it. At a laptop and a phone size.
//
//   scripts/build-web.sh
//   cargo build -p patina-server
//   node e2e/radiology/findings.mjs [--part laptop|phone]
//
// Screenshots go to e2e-out/findings-*.png.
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
const api = async (method, path, body) => {
  const r = await fetch(base + path, { method, headers: { authorization: `Bearer ${srv.token}`, "content-type": "application/json" }, body: body && JSON.stringify(body) });
  if (!r.ok) throw new Error(`${method} ${path}: ${r.status} ${await r.text()}`);
  return r.status === 204 ? null : r.json();
};
const slide = (await api("GET", "/slides"))[0].id;
/// A reused data folder keeps what an earlier run drew.
async function clean() {
  for (const f of (await api("GET", "/findings")).findings) await api("DELETE", `/findings/${f.id}`);
  const { revision } = await api("GET", `/slides/${slide}/annotations`);
  await api("PUT", `/slides/${slide}/annotations`, { base_revision: revision, features: { type: "FeatureCollection", features: [] } });
}
const kept = async () => (await api("GET", "/findings")).findings;
async function eventually(what, fn) {
  let last;
  for (let i = 0; i < 200; i++) {
    last = await fn();
    if (last) break;
    await new Promise((r) => setTimeout(r, 50));
  }
  check(!!last, what);
  return last;
}

const browser = await chromium.launch({ args: launchArgs });
/// Where the scan and the slide are on the page. Patina gives places on its
/// canvas, which starts beside the rail.
const parts = (page) =>
  page.evaluate(() => {
    const { left, top } = document.querySelector("#patina").getBoundingClientRect();
    return Object.fromEntries(Object.entries(window.patina.page().parts).map(([k, r]) => [k, r && [r[0] + left, r[1] + top, r[2] + left, r[3] + top]]));
  });
const scanUp = (page) => until(page, () => window.patina?.page?.()?.series?.shown && window.patina.page().parts.series && !document.querySelector(".busy"));
const slideUp = (page) => until(page, () => window.patina?.page?.()?.parts?.slide && window.patina.page().place.view && !document.querySelector(".busy"));
const middle = ([x0, y0, x1, y1]) => [(x0 + x1) / 2, (y0 + y1) / 2];
const shot = (page, name) => page.screenshot({ path: `e2e-out/findings-${name}.png` });
/// Controls of the card that are cut off, and floating parts that overlap.
const untidy = (page) =>
  page.evaluate(() => {
    const out = [];
    for (const e of document.querySelectorAll(".findings button, .findings input, .newfinding button")) {
      const r = e.getBoundingClientRect();
      if (r.width && (r.left < 0 || r.right > innerWidth + 1)) out.push(`${e.textContent.trim() || e.ariaLabel} is cut off`);
    }
    if (document.documentElement.scrollWidth > innerWidth + 1) out.push("the page scrolls sideways");
    const tip = document.querySelector(".stage-tip")?.getBoundingClientRect();
    if (tip)
      for (const e of document.querySelectorAll(".vw .float")) {
        const b = e.getBoundingClientRect();
        if (Math.min(b.right, tip.right) - Math.max(b.left, tip.left) > 1 && Math.min(b.bottom, tip.bottom) - Math.max(b.top, tip.top) > 1) out.push(`the drawing tip is over ${e.className}`);
      }
    return out.join("; ");
  });
async function tidy(page, where) {
  const u = await untidy(page);
  check(!u, `${where}: tidy${u ? ` (${u})` : ""}`);
}

async function laptop() {
  await clean();
  const { context, page, errors } = await signedIn(browser, srv, { viewport: { width: 1280, height: 800 } });
  const drag = async ([x, y], dx, dy) => {
    await page.mouse.move(x, y);
    await page.mouse.down();
    await page.mouse.move(x + dx, y + dy, { steps: 8 });
    await page.mouse.up();
  };
  await page.goto(`${srv.url}/app/shell/#/projects/${srv.project}`);
  await page.locator("a.tile.scan").click();
  await scanUp(page);
  const list = page.getByRole("list", { name: "Findings" });
  await page.getByRole("button", { name: "New finding on the CT" }).click();
  await page.locator(".stage-tip").waitFor();
  await tidy(page, "drawing on the CT");
  const before = await seriesState(page);
  await drag(middle((await parts(page)).series), 70, 50);
  await list.waitFor();
  const [f] = await eventually("a drag on the CT makes a finding", async () => ((await kept()).length === 1 ? kept() : null));
  const m = f.marks[0];
  check(m.on === "scan" && m.slice === before.slice && m.points.length === 64 && m.spacing?.length === 2, "kept with its slice, outline and scale");
  check(String((await seriesState(page)).window) === String(before.window), "drawing leaves the contrast alone");
  check(/CT\s*\d+(\.\d+)? (mm|cm)/.test(await list.innerText()), `its size shows (${(await list.innerText()).replace(/\s+/g, " ")})`);
  await list.getByLabel("Finding's name").fill("Nodule");
  await list.getByLabel("Finding's name").press("Enter");
  await eventually("it can be renamed", async () => (await kept())[0].name === "Nodule");
  await tidy(page, "a finding on the CT");
  // The study has more series: on another the size is not of that one.
  const which = list.getByRole("button", { name: "Go to Nodule on the CT, " });
  check(/this scan/.test(await which.innerText()), "it says it is on the series shown");
  const shown = (await seriesState(page)).current;
  await page.evaluate((k) => window.patina.act("series.choose", { index: k }), shown ? 0 : 1);
  await until(page, (k) => window.patina.page().series.current !== k, shown, 5000);
  const label = (await seriesState(page)).series[shown];
  await eventually(`and on another series names its own, ${label}`, async () => (await which.innerText()).includes(`on ${label}`));
  await which.click();
  await until(page, (k) => window.patina.page().series.current === k, shown, 5000);
  await until(page, () => [...document.querySelectorAll(".strip img, .slides img, .dock img, .vw img")].every((i) => i.naturalWidth), null, 15000);
  check(true, "every picture in the strip loads");
  await shot(page, "laptop-ct");

  // The same finding on the slide.
  await list.getByRole("button", { name: "Outline it on the H&E" }).click();
  await slideUp(page);
  await page.locator(".stage-tip").waitFor();
  check((await page.locator(".stage-tip").innerText()).includes("on the H&E: Nodule"), "the slide opens, ready to draw it there");
  await drag(middle((await parts(page)).slide), 90, 60);
  const two = await eventually("its outline on the slide joins the same finding", async () => (await kept()).find((x) => x.marks.length === 2));
  const ann = two?.marks[1].annotation;
  check((await kept()).length === 1, "still one finding");
  await eventually("the outline is one of the slide's annotations", async () => (await api("GET", `/slides/${slide}/annotations`)).features.features.some((x) => x.id === ann));
  await until(page, () => window.patina.page().slide.tool === "move", null, 5000);
  check(true, "and drawing stops after one");
  await tidy(page, "a finding on the slide");
  await shot(page, "laptop-he");

  // From the slide's outline to the CT's.
  await page.evaluate(() => window.patina.act("series.slice", { index: 2 }));
  await list.getByRole("button", { name: "Go to Nodule on the CT" }).click();
  await scanUp(page);
  await until(page, (k) => window.patina.page().series.slice === k, m.slice, 10000);
  check(true, "its CT button goes to the slice it is on");

  // Side by side, a click on one outline picks both.
  await page.getByRole("button", { name: "Side by side" }).click();
  await until(page, () => window.patina.page().parts.slide?.[0] > 0 && window.patina.page().parts.series?.[2] < 700);
  await page.waitForTimeout(500);
  await page.evaluate(() => window.patina.act("objects.select", { ids: [] }));
  const p = (await parts(page)).series;
  await page.mouse.click(p[0] + 30, (p[1] + p[3]) / 2);
  await until(page, () => window.patina.page().series.marks.picked?.id === null, null, 5000);
  const at = await page.evaluate((pts) => {
    // The outline's middle, from the image's place in its part.
    const s = window.patina.page();
    return { zoom: s.series.zoom, mid: [(Math.min(...pts.map((q) => q[0])) + Math.max(...pts.map((q) => q[0]))) / 2, (Math.min(...pts.map((q) => q[1])) + Math.max(...pts.map((q) => q[1]))) / 2] };
  }, m.points);
  check(at.zoom === 1, "the scan fits its half");
  // The left half less the scrollbar, under the top bar and over the strip.
  const clear = [p[0], 118, p[2] - 14, 800 - 80];
  const k = Math.min((clear[2] - clear[0]) / 512, (clear[3] - clear[1]) / 512);
  const [cx, cy] = middle(clear);
  await page.mouse.click(cx + (at.mid[0] - 256) * k, cy + (at.mid[1] - 256) * k);
  await until(page, (a) => window.patina.page().slide.selected?.includes(a), ann, 5000);
  check(true, "a click on the CT's outline picks the slide's");
  await page.waitForTimeout(300);
  check(String((await parts(page)).series) === String(p), "and the scan stays where it was");
  await page.mouse.click(p[0] + 30, (p[1] + p[3]) / 2);
  await until(page, () => !window.patina.page().slide.selected?.length, null, 5000);
  check(true, "a click beside it lets go of both");
  await page.mouse.click(cx + (at.mid[0] - 256) * k, cy + (at.mid[1] - 256) * k);
  await until(page, (a) => window.patina.page().slide.selected?.includes(a), ann, 5000);
  await page.getByRole("button", { name: "On these images" }).click();
  await shot(page, "laptop-beside");

  // Esc stops drawing; nothing is made.
  await page.getByRole("button", { name: "New finding on the CT" }).click();
  await page.locator(".stage-tip").waitFor();
  await page.keyboard.press("Escape");
  await page.locator(".stage-tip").waitFor({ state: "detached" });
  await until(page, () => window.patina.page().series.marks.draw === null, null, 5000);
  check(true, "Esc stops drawing");

  // All there after a reload; an outline deleted from the slide says so.
  await flipTo(page, "H&E");
  await page.reload();
  await slideUp(page);
  await list.getByRole("button", { name: "Nodule", exact: true }).click();
  await until(page, (a) => window.patina.page().slide.selected?.includes(a), ann, 10000);
  check(true, "picked in the list, it is picked on the slide after a reload");
  await page.getByRole("region", { name: "Selected annotation" }).getByText("Finding: Nodule").waitFor({ timeout: 5000 });
  await list.getByRole("button", { name: "Delete Nodule" }).click();
  const both = await page.getByRole("dialog", { name: "Delete “Nodule”?" }).innerText();
  check(/on the CT is deleted too\. Its outline on the H&E stays as an annotation/.test(both), `deleting it would say what stays (${both.replace(/\s+/g, " ")})`);
  await page.keyboard.press("Escape");

  // An outline on the scan is kept only in the finding (UNDO-2): taking it
  // off asks, and says which one goes and how big it is.
  const off = list.getByRole("button", { name: "Take the CT outline off Nodule" });
  const askOff = page.getByRole("dialog", { name: "Delete the CT outline of “Nodule”?" });
  await off.click();
  const asked = await askOff.waitFor({ timeout: 5000 }).then(() => askOff.innerText(), () => "");
  check(/longest diameter \d+(\.\d+)? (mm|cm)/.test(asked) && /can't undo/.test(asked), `taking the CT outline off asks first, with its size (${asked.replace(/\s+/g, " ")})`);
  await shot(page, "laptop-take-off");
  await page.keyboard.press("Escape");
  await askOff.waitFor({ state: "hidden", timeout: 5000 });
  await off.click();
  await askOff.getByRole("button", { name: "Cancel" }).click();
  await askOff.waitFor({ state: "hidden", timeout: 5000 });
  await page.waitForTimeout(500);
  const whole = (await kept())[0];
  check(whole.marks.length === 2, "Esc and Cancel keep the outline");
  await off.click();
  await askOff.getByRole("button", { name: "Delete outline" }).click();
  await eventually("and then only the CT's outline goes", async () => {
    const [n] = await kept();
    return n.marks.length === 1 && n.marks[0].annotation === ann;
  });
  // Back for the rest: as it was, by the server.
  await api("PUT", `/findings/${whole.id}`, { base_revision: (await kept())[0].revision, finding: { name: whole.name, color: whole.color, marks: whole.marks } });
  await page.reload();
  await slideUp(page);
  await list.getByRole("button", { name: "Nodule", exact: true }).click();
  await until(page, (a) => window.patina.page().slide.selected?.includes(a), ann, 10000);

  await page.evaluate(() => window.patina.act("edit.delete"));
  await list.getByText("deleted").waitFor({ timeout: 5000 });
  check(true, "an outline deleted from the slide is marked so");
  await list.getByRole("button", { name: "Take the H&E outline off Nodule" }).click();
  await eventually("and can be taken off", async () => (await kept())[0].marks.length === 1);

  // An annotation there before becomes a finding.
  await page.evaluate(() => window.patina.act("tools.rectangle"));
  await drag(middle((await parts(page)).slide), 60, 60);
  await page.evaluate(() => window.patina.act("tools.move"));
  await list.getByRole("button", { name: "Nodule", exact: true }).click(); // put it back
  await page.getByRole("button", { name: "Make it a finding" }).click();
  await eventually("an annotation can be made a finding", async () => (await kept()).length === 2);

  await list.getByRole("button", { name: "Nodule", exact: true }).click();
  // Deleting can't be undone (UNDO-2): it asks, names the finding and says
  // what goes with it.
  const bin = list.getByRole("button", { name: "Delete Nodule" });
  const ask = page.getByRole("dialog", { name: "Delete “Nodule”?" });
  await bin.click();
  await ask.waitFor({ timeout: 5000 });
  check(/outline on the CT is deleted too/.test(await ask.innerText()), "deleting a finding asks first, and says what goes with it");
  await shot(page, "laptop-delete");
  await page.keyboard.press("Escape");
  await ask.waitFor({ state: "hidden", timeout: 5000 });
  await bin.click();
  await ask.getByRole("button", { name: "Cancel" }).click();
  await ask.waitFor({ state: "hidden", timeout: 5000 });
  await page.waitForTimeout(500);
  check((await kept()).length === 2, "Esc and Cancel keep it");
  await bin.click();
  await ask.getByRole("button", { name: "Delete finding" }).click();
  await eventually("a finding can be deleted", async () => (await kept()).length === 1);

  // What an agent outlines on the CT is listed apart; keeping it makes it
  // a finding under its own name.
  await page.getByRole("group", { name: "Which image" }).getByRole("button", { name: "CT", exact: true }).click();
  await scanUp(page);
  check(!(await page.getByRole("navigation", { name: "Task" }).count()), "a scan shows no task that works on slides only");
  await page.evaluate(async () => {
    const s = await window.patina.run("series.state");
    await window.patina.run("series.marks", { marks: [{ id: "a", name: "Aorta", color: "#ff66cc", series: s.series_instance_uid, instance: s.sop_instance_uid, points: [[200, 200], [240, 200], [240, 240]] }] });
  });
  const agents = page.getByRole("list", { name: "Drawn by an agent" });
  await agents.getByRole("button", { name: "Aorta" }).click();
  await page.getByRole("button", { name: "Keep “Aorta” as a finding" }).click();
  await eventually("an agent's outline can be kept as a finding", async () => (await kept()).find((x) => x.name === "Aorta" && x.color === "#ff66cc" && x.marks[0].on === "scan"));
  await agents.waitFor({ state: "detached", timeout: 5000 });
  check(true, "and then it is no longer among the agent's");

  // A box says its width × height: its longest diameter would be the
  // diagonal, longer than what it was drawn around.
  await page.getByRole("group", { name: "Shape to draw" }).getByRole("button", { name: "Box" }).click();
  await page.getByRole("button", { name: "New finding on the CT" }).click();
  await until(page, () => window.patina.page().series.marks.draw === "rectangle", null, 5000);
  await drag(middle((await parts(page)).series), 90, 30);
  const boxed = await eventually("a box on the CT is kept", async () => (await kept()).find((x) => x.marks[0].points?.length === 4));
  const { points, spacing } = boxed.marks[0];
  const cm = (i) => ((Math.max(...points.map((q) => q[i])) - Math.min(...points.map((q) => q[i]))) * spacing[1 - i]) / 10;
  const said = `${cm(0).toFixed(1)} × ${cm(1).toFixed(1)} cm`;
  await eventually(`and shows its width × height, ${said}`, async () => (await list.innerText()).includes(said));
  check(!errors.length, `no page errors (${errors.join("; ")})`);
  await context.close();
}
const flipTo = async (page, name) => {
  await page.getByRole("group", { name: "Which image" }).getByRole("button", { name, exact: true }).click();
  await slideUp(page);
};

async function phone() {
  await clean();
  const { context, page, errors } = await signedIn(browser, srv, devices["Pixel 7"]);
  const cdp = await context.newCDPSession(page);
  /// A finger going round `r` pixels from a point.
  const circle = async ([x, y], r) => {
    const at = (type, touchPoints) => cdp.send("Input.dispatchTouchEvent", { type, touchPoints });
    const on = (i) => [{ x: x + r * Math.cos((i / 24) * 2 * Math.PI), y: y + r * Math.sin((i / 24) * 2 * Math.PI) }];
    await at("touchStart", on(0));
    for (let i = 1; i < 24; i++) {
      await at("touchMove", on(i));
      await page.waitForTimeout(16);
    }
    await at("touchEnd", []);
  };
  await page.goto(`${srv.url}/app/shell/#/projects/${srv.project}`);
  await page.locator("a.tile.scan").tap();
  await scanUp(page);
  const look = () => page.getByRole("button", { name: "Look", exact: true }).tap();
  const sheet = page.locator(".sheet");
  await look();
  await sheet.getByRole("button", { name: "Freehand" }).tap();
  await tidy(page, "phone sheet");
  await sheet.getByRole("button", { name: "New finding on the CT" }).tap();
  await page.getByRole("button", { name: /^Freehand on the CT/ }).waitFor();
  const before = await seriesState(page);
  const mid = middle((await parts(page)).series);
  await circle([mid[0] - 55, mid[1] + 20], 28);
  const got = await eventually("a finger draws on the CT", async () => ((await kept()).length === 1 ? kept() : null));
  check((await seriesState(page)).slice === before.slice && got[0].marks[0].points.length > 3, "without moving through slices");
  await shot(page, "phone-ct");
  await look();
  await shot(page, "phone-list");
  await tidy(page, "phone list");
  await sheet.getByRole("button", { name: "Outline it on the H&E" }).tap();
  await slideUp(page);
  await page.getByRole("button", { name: /^Freehand on the H&E/ }).waitFor();
  await circle(middle((await parts(page)).slide), 40);
  await eventually("and on the slide, for the same finding", async () => (await kept())[0].marks.length === 2);
  await page.waitForTimeout(500);
  await shot(page, "phone-he");
  await look();
  await sheet.getByRole("button", { name: /^Go to .* on the CT/ }).tap();
  await scanUp(page);
  check((await sheet.count()) === 0, "going to an outline closes the sheet");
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
console.log(failures.length ? `${failures.length} failed` : "all finding checks passed");
process.exit(failures.length ? 1 : 0);
