// What has gone wrong in the scan viewer, on made-up scans of one patient (a
// CT with outlines of two structures of one name, and a PET), so that nothing
// is fetched and it takes a minute:
//
// - structures of one name are listed, hidden and measured each on its own (#815);
// - a scan comes back with the window, zoom and slice it was left with (#784);
// - a message leaves the text over the scan readable (#797);
// - a freehand line that encloses nothing files no finding, and says so (#796);
// - a slide's drawing tool does nothing to the scan beside it, and says so (#695).
//   At a laptop and a phone size;
// - a scan opened by itself says whose it is, and which kind (#1121);
// - a finding outlined on one CT is found on the patient's later CT, and a
//   person outlines it there, keeps the place alone or takes it off;
// - "not for diagnosis" covers no outline's name on a phone held sideways (#969).
//
//   scripts/build-web.sh
//   cargo build -p patina-server
//   cargo build -p patina-radiology --example made_up_scans
//   node e2e/radiology/made-up-scans.mjs
//
// MADE_UP_SCANS is the example's program, if it is elsewhere. Screenshots go
// to e2e-out/made-up-*.png.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync } from "node:fs";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { launchArgs, radiologyServer, signedIn, storeFolder, until } from "./server.mjs";

const { chromium, devices } = createRequire(import.meta.url)("playwright");
mkdirSync("e2e-out", { recursive: true });
const failures = [];
const check = (ok, what) => {
  if (!ok) failures.push(what);
  console.log(`${ok ? "ok  " : "FAIL"} ${what}`);
};
const files = mkdtempSync(join(tmpdir(), "made-up-scans-"));
execFileSync(process.env.MADE_UP_SCANS || "target/debug/examples/made_up_scans", [files]);
const CT = "1.2.826.0.1.3680043.10.1234", PET = "1.2.826.0.1.3680043.10.1235";
const TWINS = ["Trachea and bronchus (1)", "Trachea and bronchus (2)"];

const srv = await radiologyServer({
  fill: async (api, at) => {
    const p = await api("POST", "/projects", { name: "Made-up scans", description: "A made-up patient." });
    const id = p.id ?? p.info.id;
    for (const scan of ["ct", "pet"]) await storeFolder(at.url, at.token, id, join(files, scan));
    await api("POST", `/projects/${id}/slides`, { name: "PHANTOM-001 H&E", uri: "patina:demo" });
    return id;
  },
});
const api = async (path) => (await fetch(`${srv.url}/api/v1/projects/${srv.project}${path}`, { headers: { authorization: `Bearer ${srv.token}` } })).json();
const [slide] = await api("/slides");
const browser = await chromium.launch({ args: launchArgs });

async function run(size, options) {
  const phone = size === "phone";
  const { context, page, errors } = await signedIn(browser, srv, options);
  const ok = (what, name) => check(what, `${size}: ${name}`);
  const shot = (name) => page.screenshot({ path: `e2e-out/made-up-${size}-${name}.png` });
  const act = (id, args = {}) => page.evaluate(([i, a]) => window.patina.run(i, a), [id, args]);
  const up = (study) =>
    until(page, (uid) => {
      const s = window.patina?.page?.()?.series;
      return location.hash.includes(uid) && s?.shown && !s.opening && s.outlines.every((m) => m.status !== "loading") && !document.querySelector(".busy");
    }, study, 30000);
  const open = async (path, study) => {
    await page.goto("about:blank");
    await page.goto(`${srv.url}/app/shell/#/projects/${srv.project}/${path}`);
    await up(study);
  };
  const drag = async (points) => {
    const [x0, y0, x1, y1] = await page.evaluate(() => window.patina.page().parts.series);
    const at = ([x, y]) => [x0 + x * (x1 - x0), y0 + y * (y1 - y0)];
    await page.mouse.move(...at(points[0]));
    await page.mouse.down();
    for (const p of points.slice(1)) await page.mouse.move(...at(p), { steps: 4 });
    await page.mouse.up();
  };
  const said = (words) => page.locator(".toasts .toast", { hasText: words }).first().waitFor({ timeout: 5000 }).then(() => true, () => false);

  await open(`studies/${CT}`, CT);
  if (phone) await page.getByRole("button", { name: "Look", exact: true }).tap();

  // Whose scan it is, by itself (issue 1121).
  const titled = async (kind) => {
    const title = page.locator(".slidename strong");
    const want = `PHANTOM-001 ${kind} · `;
    const says = await title.innerText();
    ok(says.startsWith(want) && says.length > want.length, `the ${kind}'s title says whose it is: ${says}`);
    ok((await page.title()).startsWith(want), `and so does the tab's: ${await page.title()}`);
    // A narrow screen may cut the study's name off, not the patient's.
    const seen = await title.evaluate((el, n) => {
      const text = document.createTreeWalker(el, NodeFilter.SHOW_TEXT).nextNode(), r = document.createRange();
      r.setStart(text, 0);
      r.setEnd(text, n);
      return r.getBoundingClientRect().right <= el.getBoundingClientRect().right + 1;
    }, want.length - 3);
    ok(seen, `with the patient and the kind in sight (${kind})`);
    await shot(`title-${kind}`);
  };
  await titled("CT");

  // The search finds a scan by its patient and by its kind.
  for (const words of ["phantom-001", "PET"]) {
    await page.getByRole("button", { name: /^Find anything/ }).click();
    await page.getByRole("textbox", { name: "Find anything" }).fill(words);
    const found = (await page.getByRole("option").allInnerTexts()).filter((o) => o.startsWith("PHANTOM-001 PET · "));
    ok(found.length === 1, `the search for ${words} finds the PET: ${found}`);
    await page.keyboard.press("Escape");
  }

  // Two structures of one name.
  const list = page.locator(".published").first();
  await list.waitFor({ timeout: 10000 }).catch(() => {});
  const listed = await page.evaluate(() => window.patina.page().series.outlines[0]?.structures.map((s) => s.name));
  ok(String(listed) === String(TWINS), `the two structures of one name are told apart: ${listed}`);
  await list.getByRole("button", { name: `Hide ${TWINS[0]}` }).click({ timeout: 5000 });
  const on = await until(page, () => { const s = window.patina.page().series.outlines[0].structures; return !s[0].on && s.map((x) => x.on); }, null, 5000);
  ok(on[1], "one is hidden without the other");
  const measure = page.getByLabel(/^Structure Trachea/);
  if (!(await measure.count())) await page.getByRole("button", { name: "Measure features" }).first().click();
  await measure.waitFor({ timeout: 5000 });
  const choices = await measure.locator("option").allInnerTexts();
  ok(String(choices) === String(TWINS), `and each can be chosen to be measured: ${choices}`);

  // A message of three lines, over the text in the scan's corner.
  const long = "It could not be measured: the outline has slices that the scan does not have, so its volume would be too small. Outline it again on this scan, or choose another structure, and then measure again. ".repeat(phone ? 1 : 2);
  await page.route("**/features", (r) => (r.request().method() === "POST" ? r.fulfill({ status: 400, json: { error: "bad_request", message: long.trim() } }) : r.continue()));
  await page.getByRole("button", { name: "Measure", exact: true }).click();
  const toast = page.getByRole("alert").filter({ hasText: "could not be measured" });
  await toast.waitFor({ timeout: 5000 });
  if (phone) {
    await shot("message-sheet");
    await page.keyboard.press("Escape");
    await page.evaluate(() => document.querySelector(".sheet [aria-label^=Close]")?.click());
  }
  await page.waitForTimeout(500);
  const at = await toast.boundingBox();
  const stage = await page.locator("canvas").first().boundingBox();
  const d = await page.evaluate(() => window.patina.page().parts.details);
  const text = d && { x: stage.x + d[0], y: stage.y + d[1], x1: stage.x + d[2], y1: stage.y + d[3] };
  const over = (a, b) => a.x < b.x1 && a.x + a.width > b.x && a.y < b.y1 && a.y + a.height > b.y;
  ok(at.height >= 60, `the message takes three lines or more (${Math.round(at.height)} px)`);
  ok(text && !over(at, text), `and leaves the text over the scan readable (${JSON.stringify([at, text])})`);
  const width = page.viewportSize().width;
  ok(at.x >= 0 && at.x + at.width <= width + 1, "within the screen");
  for (const c of await page.locator(".corner.scan, .flip, .dock, .bar").all()) {
    const b = (await c.isVisible()) && (await c.boundingBox());
    if (b) ok(!over(at, { x: b.x, y: b.y, x1: b.x + b.width, y1: b.y + b.height }), `and off the buttons (${await c.getAttribute("class")})`);
  }
  await shot("message");
  await toast.getByRole("button", { name: "Close message" }).click();

  // To the PET and back.
  const state = async () => {
    const s = await act("series.state");
    return JSON.stringify([s.modality, s.window, s.slice, s.zoom]);
  };
  const flip = async (label, study) => {
    await page.getByRole("group", { name: "Which image" }).getByRole("button", { name: label, exact: true }).click();
    const which = page.getByRole("dialog");
    await Promise.race([up(study), which.waitFor({ timeout: 30000 }).then(() => which.getByRole("button").filter({ hasText: label }).first().click())]);
    await up(study);
  };
  // The person's own keys: an agent may not move what they look at.
  const keys = async (...all) => {
    await page.locator("canvas").first().focus();
    for (const k of all) {
      await page.keyboard.press(k);
      await page.waitForTimeout(150);
      // Until it is drawn: a slow computer takes longer.
      await page.evaluate(() => new Promise((go) => requestAnimationFrame(() => requestAnimationFrame(go))));
    }
  };
  // A busy machine draws a key press late: wait for the slice it leads to.
  const slices = async (by, ...all) => {
    const to = (await act("series.state")).slice + by;
    await keys(...all);
    for (const end = Date.now() + 30000; (await act("series.state")).slice !== to; await page.waitForTimeout(50)) {
      if (Date.now() > end) throw new Error(`${all} did not lead to slice ${to}: ${await state()}`);
    }
  };
  const fresh = await state();
  await act("series.window", { width: 1500, center: -600 });
  await keys("+", "+");
  await slices(3, "ArrowDown", "ArrowDown", "ArrowDown");
  const ct = await state();
  const [, , slice, zoom] = JSON.parse(ct), [, , middle] = JSON.parse(fresh);
  ok(slice !== middle && zoom > 1, `the CT is moved and zoomed (${ct}, opened as ${fresh})`);
  await flip("PET", PET);
  await titled("PET");
  await act("series.window", { width: 9000, center: 3000 });
  await slices(-2, "ArrowUp", "ArrowUp");
  const pet = await state();
  ok(!pet.includes("-600"), `the PET has a window of its own (${pet})`);
  await flip("CT", CT);
  ok((await state()) === ct, `the CT comes back as it was left (${await state()} for ${ct})`);
  await flip("PET", PET);
  ok((await state()) === pet, `and so does the PET (${await state()} for ${pet})`);
  await flip("CT", CT);
  await keys("0");

  // Loaded again, or from a copied link, it shows the same slice in the same
  // window (issue 1136).
  const seen = async (p) => p.evaluate(() => { const s = window.patina?.page?.()?.series; return s && JSON.stringify([s.slice, s.window]); });
  const there = await seen(page);
  await until(page, () => /[?&]slice=\d+/.test(location.hash) && /[?&]window=/.test(location.hash), null, 5000).catch(() => null);
  const address = page.url();
  await page.reload();
  await up(CT);
  const again = await until(page, (w) => { const s = window.patina.page().series; return JSON.stringify([s.slice, s.window]) === w; }, there, 8000).catch(() => null);
  ok(again, `a reload shows the same slice and window (${await seen(page)} for ${there}, ${address.split("?")[1]})`);
  const copy = await page.context().newPage();
  await copy.goto(address);
  const copied = await until(copy, (w) => { const s = window.patina?.page?.()?.series; return !!s?.shown && JSON.stringify([s.slice, s.window]) === w; }, there, 30000).catch(() => null);
  ok(copied, `and so does a copied link (${await seen(copy)} for ${there})`);
  await copy.close();

  // A command's name and why it can't be used here don't overlap (issue 1203).
  await page.getByRole("button", { name: /^Find anything/ }).click();
  await page.locator(".palette input").fill("link");
  const off = page.locator(".palette li[aria-disabled=true]");
  await off.first().waitFor();
  const covered = await off.evaluateAll((all) => all.filter((li) => {
    const around = (e) => { const r = document.createRange(); r.selectNodeContents(e); return r.getBoundingClientRect(); };
    const [a, b] = [around(li.querySelector("span")), around(li.querySelector("small"))];
    return (a.bottom > b.top + 2 && b.bottom > a.top + 2 && a.right > b.left) || b.right > li.getBoundingClientRect().right + 1;
  }).map((li) => li.innerText.replaceAll("\n", " / ")));
  ok(!covered.length, `in Find anything no reason covers a name (${await off.count()} commands; ${covered.slice(0, 3).join("; ")})`);
  await shot("find");
  await page.keyboard.press("Escape");
  await page.locator(".palette").waitFor({ state: "detached" });

  // A freehand line that goes nowhere, then one around something.
  if (phone) await page.getByRole("button", { name: "Look", exact: true }).tap();
  const before = (await api("/findings")).findings.length;
  // Picking a shape is enough: it looks picked, so a drag must draw (issue 939).
  const shapes = page.getByRole("group", { name: "Shape to draw" });
  ok(!(await shapes.locator("[aria-pressed=true]").count()), "no shape looks picked before one is");
  const plain = await state();
  await shapes.getByRole("button", { name: "Freehand" }).click();
  await page.locator(".stage-tip, button.wide", { hasText: "Freehand" }).waitFor({ timeout: 5000 });
  await page.waitForTimeout(300);
  await drag([[0.35, 0.5], [0.5, 0.52], [0.65, 0.55]]);
  ok(await said("encloses nothing"), "a freehand line that encloses nothing is not kept, and it says so");
  await shot("freehand");
  await page.waitForTimeout(1000);
  ok((await api("/findings")).findings.length === before, "and no finding is filed");
  await drag(Array.from({ length: 13 }, (_, i) => [0.5 + 0.1 * Math.cos((i * Math.PI) / 6.2), 0.5 + 0.1 * Math.sin((i * Math.PI) / 6.2)]));
  let now = before;
  for (let i = 0; i < 40 && now === before; i++) {
    await page.waitForTimeout(250);
    now = (await api("/findings")).findings.length;
  }
  ok(now === before + 1, "one drawn around something is, with the same tool");
  ok((await state()) === plain, `and none of it changed the scan's window (${await state()} for ${plain})`);

  // A finding's name leads to its slice, not only the button with its size
  // (issue 940).
  const at0 = (await act("series.state")).slice;
  await keys("Escape");
  await slices(3, "ArrowDown", "ArrowDown", "ArrowDown");
  if (phone) await page.getByRole("button", { name: "Look", exact: true }).tap();
  // What was just drawn may still be the one picked: a press lets it go.
  const named = page.locator(".pickf").last();
  if ((await named.getAttribute("aria-pressed")) === "true") await named.click();
  await named.click();
  const back = await until(page, (n) => { const s = window.patina.page().series; return s.slice === n && [s.slice]; }, at0, 8000).catch(() => null);
  ok(back, `its name goes to its slice, ${at0} (${await state()})`);
  ok(await page.getByLabel("Finding's name").isVisible(), "and its entry stays open");
  // The ruler was used last, and the PET still gets an outline (issue 1141).
  // On a phone the sheet closes for the drawing, and a line says the shape.
  const inHand = (shape) => page.locator(".stage-tip, button.wide", { hasText: shape }).first().waitFor({ timeout: 8000 }).then(() => true, () => false);
  await shapes.getByRole("button", { name: "Ruler" }).click();
  ok(await inHand("Ruler"), "the ruler is in hand");
  await keys("Escape");
  if (phone) await page.getByRole("button", { name: "Look", exact: true }).tap();
  const onPet = page.getByRole("button", { name: "Outline it on the PET" });
  if (!(await onPet.isVisible())) await named.click();
  await onPet.click();
  // Nothing says that the two are of one examination, so it asks.
  await page.getByRole("dialog").getByRole("button").filter({ hasText: "Phantom study" }).click();
  await up(PET);
  ok(await inHand("Freehand"), "outlining it on the PET takes the last shape that goes round something");
  await shot("outline-after-ruler");
  await keys("Escape");
  if (phone) await page.evaluate(() => document.querySelector(".sheet [aria-label^=Close]")?.click());

  // A slide's tool, with a scan beside the slide.
  if (!phone) {
    await open(`slides/${slide.id}?with=${encodeURIComponent(`study:${CT}`)}`, CT);
    await until(page, () => window.patina.page().parts.series && window.patina.page().parts.slide, null, 20000);
    await act("tools.ellipse");
    const was = await state();
    await drag([[0.4, 0.4], [0.6, 0.6]]);
    ok(await said("draws on slides"), "a slide's tool on the scan says where it draws");
    ok((await state()) === was, "and leaves the scan's window alone");
    await shot("beside");
  }
  ok(!errors.length, `no page errors (${errors.join("; ")})`);
  await context.close();
}

try {
  await run("laptop", { viewport: { width: 1280, height: 800 }, deviceScaleFactor: 1 });
} catch (e) {
  failures.push(String(e));
  console.error(e);
}
/// One body on two dates: a finding outlined on the first CT is looked for on
/// the later one, and the circle there waits for a person.
async function followed(size, options) {
  const phone = size === "phone";
  const ok = (what, name) => check(what, `${size}: ${name}`);
  const [FIRST, LATER] = ["1.2.826.0.1.3680043.10.1236", "1.2.826.0.1.3680043.10.1237"];
  const call = async (method, path, body) => {
    const r = await fetch(`${srv.url}/api/v1/projects${path}`, { method, headers: { authorization: `Bearer ${srv.token}`, "content-type": "application/json" }, body: body && JSON.stringify(body) });
    if (!r.ok) throw new Error(`${method} ${path}: ${r.status} ${await r.text()}`);
    return r.status === 204 ? null : r.json();
  };
  if (!two) {
    const p = await call("POST", "", { name: "Two dates", description: "One made-up body, scanned twice." });
    two = p.id ?? p.info.id;
    for (const scan of ["first", "later"]) await storeFolder(srv.url, srv.token, two, join(files, scan));
  }
  for (const f of (await call("GET", `/${two}/findings`)).findings) await call("DELETE", `/${two}/findings/${f.id}`);
  const marks = async () => (await call("GET", `/${two}/findings`)).findings[0].marks;
  const { context, page, errors } = await signedIn(browser, srv, options);
  const act = (id, args = {}) => page.evaluate(([i, a]) => window.patina.run(i, a), [id, args]);
  const up = (study) => until(page, (uid) => location.hash.includes(uid) && window.patina?.page?.()?.series?.shown && !document.querySelector(".busy"), study, 60000);
  const look = async () => phone && !(await page.getByRole("list", { name: "Findings" }).isVisible()) && page.getByRole("button", { name: "Look", exact: true }).tap();
  const button = (name) => page.getByRole("button", { name });
  const shot = (name) => page.screenshot({ path: `e2e-out/made-up-${size}-follow-${name}.png` });
  await page.goto(`${srv.url}/app/shell/#/projects/${two}/studies/${FIRST}`);
  await up(FIRST);
  // The rod is at column 24 and row 32 of slice 10.
  await page.evaluate(() => window.patina.act("series.slice", { index: 10 }));
  await until(page, () => window.patina.page().series.slice === 10, null, 8000);
  const instance = (await act("series.state")).sop_instance_uid;
  await call("POST", `/${two}/findings`, { name: "Rod", color: "#ffb224", marks: [{ on: "scan", scan: `study:${FIRST}`, series: `${FIRST}.1`, instance, slice: 10, closed: true, points: [[20, 28], [28, 28], [28, 36], [20, 36]], spacing: [4, 4] }] });
  await page.reload();
  await up(FIRST);
  const proposed = async () => {
    await look();
    ok(await page.getByText(/1st by date/).first().isVisible(), "the older scan is the 1st");
    if (!(await page.getByLabel("Finding's name").isVisible())) await button("Rod").first().click();
    await look();
    await button("Find it on the CT 74 days later").click();
    const there = button(/^Go to Rod on the CT, .*74 days later$/);
    await there.waitFor({ timeout: 60000 });
    await look();
    ok(/to check/.test(await there.innerText()), "the place found says that it is to be checked");
    await there.click();
    await up(LATER);
    await look();
    await button("Outline it here").waitFor({ timeout: 10000 });
  };

  await proposed();
  const [, m] = await marks();
  ok(m.carried && !m.carried.checked && !m.spacing && Math.abs(m.slice - 21) <= 1, `it is on the right slice and has no size (${m.slice})`);
  const shows = await until(page, (k) => window.patina.page().series.slice === k, m.slice, 8000).catch(() => false);
  ok(shows, "its button goes to that slice");
  await shot("place");
  const wide = await page.evaluate(() => [...document.querySelectorAll(".findings button, .findings select")].filter((e) => { const r = e.getBoundingClientRect(); return r.width && (r.left < 0 || r.right > innerWidth + 1); }).length);
  ok(!wide, "and nothing of it is cut off");

  // Outlined: the outline takes the circle's place, and has a size.
  await button("Outline it here").click();
  await page.locator(".stage-tip, button.wide").first().waitFor({ timeout: 8000 });
  if (!phone) {
    // Another shape is for the same finding, and nothing says otherwise (issue 1234).
    await page.getByRole("group", { name: "Shape to draw" }).getByRole("button", { name: "Box" }).click();
    await page.waitForTimeout(300);
    ok(!(await page.getByText(/Now press New finding/).count()), "another shape doesn't ask for a new finding");
    ok(/Rod/.test(await page.locator(".stage-tip").innerText()), "it is still for the finding");
  }
  const r = await page.evaluate(() => { const c = document.querySelector("#patina").getBoundingClientRect(), [x0, y0, x1, y1] = window.patina.page().parts.series; return [c.left + x0, c.top + y0, c.left + x1, c.top + y1]; });
  const at = (x, y) => [r[0] + (r[2] - r[0]) * x, r[1] + (r[3] - r[1]) * y];
  await page.mouse.move(...at(0.4, 0.45));
  await page.mouse.down();
  await page.mouse.move(...at(0.5, 0.5), { steps: 4 });
  await page.mouse.move(...at(0.55, 0.55), { steps: 4 });
  await page.mouse.up();
  let now = await marks();
  for (let i = 0; i < 40 && now[1]?.carried; i++) {
    await page.waitForTimeout(200);
    now = await marks();
  }
  ok(now.length === 2 && !now[1].carried && now[1].spacing, "an outline drawn there takes the circle's place");
  await shot("outlined");

  // Once more: the place alone, and then taken off.
  for (const way of ["It is here, don't outline", "Take the circle off"]) {
    const f = (await call("GET", `/${two}/findings`)).findings[0];
    await call("PUT", `/${two}/findings/${f.id}`, { base_revision: f.revision, finding: { name: f.name, color: f.color, marks: [f.marks[0]] } });
    await page.goto(`${srv.url}/app/shell/#/projects/${two}/studies/${FIRST}`);
    await page.reload();
    await up(FIRST);
    await proposed();
    await button(way).click();
    await button("Outline it here").waitFor({ state: "detached", timeout: 8000 });
    await page.waitForTimeout(300);
    const left = await marks();
    if (way.startsWith("It is")) ok(left[1]?.carried.checked && !left[1].spacing, "a person can keep the place without a size");
    else ok(left.length === 1, "or take it off");
  }
  ok(!errors.length, `no page errors in the follow-up (${errors.join("; ")})`);
  await context.close();
}
let two = null;
for (const [size, options] of [["laptop", { viewport: { width: 1280, height: 800 } }], ["phone", devices["Pixel 7"]]]) {
  await followed(size, options).catch((e) => {
    failures.push(String(e));
    console.error(e);
  });
}

/// At every zoom and place of the scan, upright and sideways.
async function namesAndNotice() {
  for (const [way, options] of [["sideways", devices["Pixel 7 landscape"]], ["upright", devices["Pixel 7"]]]) {
    const { context, page } = await signedIn(browser, srv, options);
    await page.goto(`${srv.url}/app/shell/#/projects/${srv.project}/studies/${CT}`);
    await until(page, () => { const s = window.patina?.page?.()?.series; return s?.shown && s.outlines.length && s.outlines.every((m) => m.status !== "loading"); }, null, 60000);
    let seen = 0, near = 0;
    const under = [];
    const { width, height } = page.viewportSize();
    const cdp = await context.newCDPSession(page);
    // Two fingers move the scan, a little at a time.
    const touch = (type, y) => cdp.send("Input.dispatchTouchEvent", { type, touchPoints: y === null ? [] : [{ x: width / 2 - 40, y, id: 0 }, { x: width / 2 + 40, y, id: 1 }] });
    for (const to of [0.25, 0.75]) {
      await touch("touchStart", height * 0.5);
      for (let k = 1; k <= 24; k++) {
        await touch("touchMove", height * (0.5 + ((to - 0.5) * k) / 24));
        await page.evaluate(() => new Promise((go) => requestAnimationFrame(() => requestAnimationFrame(go))));
        const { names, notice } = await page.evaluate(() => window.patina.page().parts);
        seen += names.length;
        for (const n of names) {
          if (n[0] < notice[2] && n[2] > notice[0] && n[1] < notice[3] && n[3] > notice[1]) under.push(n);
          if (n[0] < notice[2] && n[2] > notice[0] && n[1] < notice[3] + 30 && n[3] > notice[1] - 30) near++;
        }
      }
      await touch("touchEnd", null);
      await page.keyboard.press("0");
      await page.waitForTimeout(200);
    }
    await page.screenshot({ path: `e2e-out/made-up-notice-${way}.png` });
    // The texts of the two left corners, on the scan as it opened (issue 1016).
    const { heading, details } = await page.evaluate(() => window.patina.page().parts);
    check(heading && details && heading[3] <= details[1] && details[3] <= height, `${way}: the lower left text (${details}) is below the upper left one (${heading})`);
    check(seen > 0 && !under.length, `${way}: no name is under "not for diagnosis" (${seen} names, ${near} close to it, ${under.length} under it)`);
    await context.close();
  }
}
try {
  await namesAndNotice();
} catch (e) {
  failures.push(String(e));
  console.error(e);
}
try {
  await run("phone", devices["Pixel 7"]);
} catch (e) {
  failures.push(String(e));
  console.error(e);
}
await browser.close();
srv.stop();
console.log(failures.length ? `${failures.length} failed` : "all passed");
process.exit(failures.length ? 1 : 0);
