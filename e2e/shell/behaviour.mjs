// How the browser keeps to the rules in docs/design.md: the browser's side
// of crates/patina-app/tests/behaviour. Each behaviour below names its rule,
// starts from a freshly opened slide and is played with a real pointer and
// real keys in headless Chromium, against `patina serve`.
//
//   (cd crates/patina-app && trunk build --release)
//   (cd web-shell && npm ci && npm run build)
//   node e2e/shell/behaviour.mjs [target/debug/patina] [crates/patina-app/dist] [web-shell/dist] [pattern of the titles to play]
//
// A behaviour the browser doesn't keep to yet has a `gap` with its issue: it
// must then fail, and the run fails on the day it doesn't, so the gap is
// taken out here and in docs/design.md. A picture of every failure goes to
// e2e-out/behaviour-*.png.
import { spawn } from "node:child_process";
import { cpSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { createRequire } from "node:module";
import { freePort } from "../port.mjs";

const require = createRequire(import.meta.url);
const { chromium } = require("playwright");

const bin = process.argv[2] || "target/debug/patina";
const dist = process.argv[3] || "crates/patina-app/dist";
const shellDist = process.argv[4] || "web-shell/dist";
const wanted = process.argv[5] || "";
const out = "e2e-out";
mkdirSync(out, { recursive: true });

const LAPTOP = { width: 1280, height: 800 };
const SMALL = { width: 1024, height: 640 };
const PHONE = { width: 390, height: 844 };
const LITTLE = { width: 320, height: 568 };
const SIDEWAYS = { width: 844, height: 390 };

/// Every behaviour. `play` gets the page (see `tools` below) and throws when
/// the rule is not kept. `slide` is the one that is open, `also` more
/// slides in the project, `size` the window, and `touch` a touch screen. `wholeSlide` marks one that
/// starts a whole-slide run: the server starts one run at a time, so another's
/// would keep it waiting (issue 679).
const BEHAVIOURS = [
  {
    rule: "NAV-4",
    title: "one click in the strip opens the slide",
    async play(t) {
      await t.strip("H&E").click();
      await t.until("the H&E slide is open", async () => (await t.look()).open === "H&E");
    },
  },
  ...[["a laptop", LAPTOP], ["a small laptop", SMALL]].map(([on, size]) => ({
    rule: "CTRL-4",
    title: `the open slide's name is in view in the strip, however long the others are, on ${on}`,
    size,
    slide: "CRC-0007",
    also: ["CRC-0006 primary tumour, block 3, section 12, repeat stain after the first one faded", "CRC-0007", "CRC-0008 lymph node, block 1, section 4, H&E", "CRC-0009 with a name that goes on for longer than the whole strip is wide, which a scanner that writes everything it knows into the name can do: block 3, section 12, repeat stain, second scanner, 40x"],
    async play(t) {
      const inView = (name) => t.until(`the name ${JSON.stringify(name.slice(0, 8))} is in view`, () =>
        t.page.evaluate((name) => {
          const now = document.querySelector('.strip [aria-current="true"]');
          const strip = now.closest(".strip").getBoundingClientRect(), text = now.querySelector("strong").getBoundingClientRect();
          return now.textContent.includes(name) && text.left >= strip.left && text.right <= strip.right + 1;
        }, name), 5000);
      await inView("CRC-0007");
      // Picked with only its edge showing, it comes into view too.
      for (const name of ["CRC-0008", "CRC-0009", "CRC-0006"]) {
        await t.strip(name).click();
        await inView(name);
      }
      // And it is there when the strip has been put away and taken out.
      await t.button("Hide the slides").click();
      await t.button("Slides").click();
      await inView("CRC-0006");
    },
  })),
  ...[["a laptop", LAPTOP], ["a phone", PHONE]].map(([on, size]) => ({
    rule: "PAR-1",
    title: `a project is organised in the browser, and all of it can be undone, on ${on}`,
    size,
    async play(t) {
      const { page, until } = t, { id, slides } = t.project;
      const press = (name) => page.getByRole("button", { name, exact: true }).click();
      const names = () => page.locator(".grid .name").evaluateAll((all) => all.map((e) => e.firstChild.textContent).sort());
      const shows = (...want) => until(`the page shows ${want.join(", ") || "no slides"}`, async () => JSON.stringify(await names()) === JSON.stringify(want.sort()));
      const said = (text) => page.getByRole("status").filter({ hasText: text }).waitFor();
      const undo = () => page.locator(".said").getByRole("button", { name: "Undo" }).click();
      const record = async (name) => (await api("GET", `/projects/${id}/slides/query`)).find((s) => s.id === slides[name]);
      // A phone folds the list of datasets and tags.
      const place = async (name) => {
        if (size === PHONE) await page.getByRole("button", { name: /^Show:/ }).click();
        await page.getByRole("navigation", { name: "Datasets and tags" }).getByRole("listitem").getByRole("button", { name }).click();
      };
      const tick = (name) => page.getByLabel(`Tick ${name}`).check();
      await page.goto(`${page.url().split("#")[0]}#/projects/${id}`);
      await shows("Damaged", "H&E", "Multiplex");

      // A dataset of two slides, looked at by itself.
      await tick("H&E");
      await tick("Damaged");
      await press("Add to dataset");
      await page.getByLabel("Name of the new dataset").fill("First cut");
      await press("Make dataset");
      await said("Made First cut with 2 slides");
      await place(/^First cut/);
      await shows("Damaged", "H&E");
      await page.screenshot({ path: join(out, `organise-${size.width}.png`) });
      await tick("Damaged");
      await press("Take out of First cut");
      await shows("H&E");
      await undo();
      await shows("Damaged", "H&E");
      await press("Rename dataset");
      await page.getByLabel("Name", { exact: true }).fill("Second cut");
      await press("Rename");
      await said("Renamed to Second cut");
      await press("Delete dataset");
      await shows("Damaged", "H&E", "Multiplex");
      same(0, (await api("GET", `/projects/${id}/datasets`)).length, "datasets");
      await page.keyboard.press("Control+z");
      await until("the dataset is back with its slides", async () => (await api("GET", `/projects/${id}/datasets`)).some((d) => d.name === "Second cut" && d.slide_count === 2));

      // A tag on a slide, shown with it.
      await tick("Multiplex");
      await press("Tags");
      await page.getByLabel("New tag").fill("check again");
      await press("Save tags");
      await page.getByRole("link", { name: /Multiplex.*check again/ }).waitFor();
      same("check again", (await record("Multiplex")).tags.join(), "its tags");
      await undo();
      await until("the tag is gone", async () => !(await api("GET", `/projects/${id}/tags`)).some((x) => x.name === "check again"));

      // A slide renamed, removed and put back from the trash.
      await tick("H&E");
      await press("Rename slide");
      await page.getByLabel("Name", { exact: true }).fill("Block 7");
      await press("Rename");
      await shows("Block 7", "Damaged", "Multiplex");
      await tick("Block 7");
      await press("Remove from project");
      await shows("Damaged", "Multiplex");
      await press("Trash");
      await page.screenshot({ path: join(out, `organise-trash-${size.width}.png`) });
      await press("Put back slide Block 7");
      await until("the trash lets go of it", async () => !(await page.getByRole("button", { name: "Put back slide Block 7" }).count()));
      await press("Close");
      await shows("Block 7", "Damaged", "Multiplex");

      // The project itself.
      await press("Edit project");
      await page.getByLabel("Name", { exact: true }).fill("Colon study");
      await page.getByLabel("Description").fill("Two stains of one block");
      await press("Save");
      await page.getByRole("heading", { name: "Colon study" }).waitFor();
      same("Two stains of one block", (await api("GET", `/projects/${id}`)).description, "its description");
      await undo();
      await page.getByRole("heading", { name: "My study" }).waitFor();
      await press("Delete project");
      await press("Keep it");
      await press("Delete project");
      await press("Delete it");
      await until("it is gone", async () => !(await api("GET", "/projects")).some((p) => p.id === id));
    },
  })),
  ...[["a laptop", LAPTOP], ["a phone", PHONE]].map(([on, size]) => ({
    rule: "PAR-1",
    title: `a slide's case is set, changed, removed, undone and counted in the browser, on ${on}`,
    size,
    async play(t) {
      const { page, until } = t, { id, slides } = t.project;
      const press = (name) => page.getByRole("button", { name, exact: true }).click();
      const said = (text) => page.getByRole("status").filter({ hasText: text }).waitFor();
      const undo = () => page.locator(".said").getByRole("button", { name: "Undo" }).click();
      const record = async (name) => (await api("GET", `/projects/${id}/slides/query`)).find((s) => s.id === slides[name]);
      const caseOf = async (name) => (await record(name))?.metadata?.find((kv) => kv.source === "user" && kv.key === "Case")?.value ?? (await record(name))?.metadata?.find((kv) => kv.key.toLowerCase() === "case")?.value ?? null;
      const tick = (name) => page.getByLabel(`Tick ${name}`).check();
      await page.goto(`${page.url().split("#")[0]}#/projects/${id}`);
      await page.getByRole("link", { name: /^H&E/ }).waitFor();

      // Set a single slide's case; check study-code hint and no horizontal overflow.
      await tick("H&E");
      await press("Set case");
      const dlg = page.locator("dialog[open]").last();
      await dlg.getByText("Use a study code, not a patient's name or medical record number.").waitFor();
      check(await dlg.getByRole("button", { name: "Save case" }).isDisabled(), "Save case is disabled while blank");
      check(!(await dlg.getByRole("button", { name: "Remove case" }).count()), "Remove case is hidden when slide has no case");
      await dlg.getByLabel("Case").fill("CASE-01");
      await dlg.getByRole("button", { name: "Save case" }).click();
      await said("Set case of H&E to CASE-01");
      await page.getByRole("link", { name: /H&E.*Case: CASE-01/ }).waitFor();
      same("CASE-01", await caseOf("H&E"), "H&E case");

      // Set two slides at once; existing cases are offered as datalist suggestions.
      await tick("Multiplex");
      await tick("Damaged");
      await press("Set case");
      const offered = await page.locator("dialog[open] datalist option").evaluateAll((all) => all.map((o) => o.value));
      check(offered.includes("CASE-01"), `existing cases should suggest CASE-01, got ${JSON.stringify(offered)}`);
      await dlg.getByLabel("Case").fill("CASE-02");
      await dlg.getByRole("button", { name: "Save case" }).click();
      await said("Set case of 2 slides to CASE-02");
      same("CASE-02", await caseOf("Multiplex"), "Multiplex case");
      same("CASE-02", await caseOf("Damaged"), "Damaged case");

      // Mixed cases: change both to CASE-01, then undo restores each slide's prior case.
      await tick("H&E");
      await tick("Multiplex");
      await press("Set case");
      await dlg.getByText(/do not all have the same case/).waitFor();
      check(await dlg.getByRole("button", { name: "Save case" }).isDisabled(), "Save case stays disabled when mixed-case input is blank");
      check(await dlg.getByRole("button", { name: "Remove case" }).isVisible(), "Remove case stays available as a secondary action on mixed cases");
      await dlg.getByLabel("Case").fill("CASE-01");
      await dlg.getByRole("button", { name: "Save case" }).click();
      await said("Set case of 2 slides to CASE-01");
      same("CASE-01", await caseOf("Multiplex"), "Multiplex changed to CASE-01");
      await undo();
      await until("Multiplex reverts to CASE-02", async () => (await caseOf("Multiplex")) === "CASE-02" && (await caseOf("H&E")) === "CASE-01");

      // Remove a slide's case (including an imported/catalog source), undo it, then remove via clearing.
      await api("POST", `/projects/${id}/metadata/set`, { slides: [slides.Damaged], source: "catalog:demo", pairs: [["Case", "CAT-99"]] });
      await page.reload();
      await page.getByRole("link", { name: /Damaged.*Case: CASE-02/ }).waitFor();
      await tick("Damaged");
      await press("Set case");
      check(await dlg.getByRole("button", { name: "Save case" }).isDisabled(), "Save case is disabled until value changes");
      await dlg.getByRole("button", { name: "Remove case" }).click();
      await said("Removed case from Damaged");
      same(null, await caseOf("Damaged"), "Damaged case removed from all sources");
      await undo();
      await until("Damaged case restored", async () => (await caseOf("Damaged")) === "CASE-02");
      await tick("Damaged");
      await press("Set case");
      await dlg.getByLabel("Case").fill("");
      await dlg.getByRole("button", { name: "Remove case" }).click();
      await said("Removed case from Damaged");
      same(null, await caseOf("Damaged"), "Damaged case removed by clearing field");
      await until("the page is no wider than the window", () => page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));

      // Put detected cells on Damaged (which has no case) and H&E (which has CASE-01),
      // verify both the 0-slide no-case error recovery AND the left-out report recovery.
      const u32 = (v) => { const b = Buffer.alloc(4); b.writeUInt32LE(v); return b; };
      const text = (s) => (s == null ? u32(0xffffffff) : Buffer.concat([u32(Buffer.byteLength(s)), Buffer.from(s)]));
      const ring = (pts) => Buffer.concat([u32(pts.length), Buffer.from(new Float32Array(pts.flat()).buffer)]);
      const oneCell = (k) => {
        const at = Buffer.alloc(8);
        at.writeUInt32LE(k + 1);
        return Buffer.concat([at, text("Lymphocyte"), text(null), ring([[20 + k * 20, 20], [28 + k * 20, 20], [20 + k * 20, 28]]), ring([])]);
      };
      const pdet = Buffer.concat([Buffer.from("PDET"), u32(3), u32(0), u32(5), ...Array.from({ length: 5 }, (_, k) => oneCell(k)), text(JSON.stringify([{ model: "Test", region: [0, 0, 512, 512] }])), text(null), text(null)]);
      const putCells = async (slideName) => {
        const put = await fetch(`${origin}/api/v1/projects/${id}/slides/${slides[slideName]}/detections`, {
          method: "PUT",
          headers: { authorization: `Bearer ${token}`, "content-type": "application/octet-stream" },
          body: pdet,
        });
        check(put.ok, `put detections (${slideName}): ${put.status}`);
      };
      await putCells("Damaged");

      // 1) All slides with cells lack a case -> inline Set case right under the error, then Count succeeds.
      await page.getByRole("link", { name: "Summary", exact: true }).click();
      await page.getByRole("button", { name: "Count cells on slides…" }).click();
      const countDlg = page.locator("dialog[open]").first();
      await countDlg.getByRole("button", { name: "Count", exact: true }).click();
      await countDlg.getByText(/it has no case/).waitFor({ timeout: 30000 });
      await countDlg.getByRole("button", { name: "Set case for Damaged" }).click();
      const caseDlg = page.locator("dialog[open]").last();
      await caseDlg.getByLabel("Case").fill("CASE-03");
      await caseDlg.getByRole("button", { name: "Save case" }).click();
      await countDlg.getByRole("button", { name: "Count", exact: true }).click();
      await countDlg.getByText("Counted the cells of 1 slide.").waitFor({ timeout: 30000 });
      same("CASE-03", await caseOf("Damaged"), "Damaged case set from 0-slide error");
      await countDlg.getByRole("button", { name: "Close", exact: true }).click();

      // 2) One slide counted and another with cells has no case -> set case from "left out" and Count again.
      await api("POST", `/projects/${id}/metadata/remove`, { slides: [slides.Multiplex], keys: ["Case"] });
      await putCells("Multiplex");
      await page.reload();
      await page.getByRole("button", { name: "Patient data…" }).click();
      await page.locator("dialog[open]").first().getByRole("button", { name: "Count cells on slides…" }).click();
      await page.locator("dialog[open]").first().getByRole("button", { name: "Count", exact: true }).click();
      const report = page.locator("dialog[open]").first();
      await report.getByText("Counted the cells of 1 slide.").waitFor({ timeout: 30000 });
      await report.getByText("2 slides left out").click();
      await report.getByRole("button", { name: "Set case for Multiplex" }).click();
      await page.locator("dialog[open]").last().getByLabel("Case").fill("CASE-04");
      await page.locator("dialog[open]").last().getByRole("button", { name: "Save case" }).click();
      await report.getByText("Case: CASE-04").waitFor();
      await report.getByRole("button", { name: "Count again", exact: true }).click();
      await report.getByText("Counted the cells of 2 slides.").waitFor({ timeout: 30000 });
      same("CASE-04", await caseOf("Multiplex"), "Multiplex case set from left-out report");

      // 3) The counts go with a slide to its new case (#1126).
      const field = "measured:cells/Cells counted";
      const counted = async () => (await api("POST", `/projects/${id}/patient-data/find`, { measured: [field] })).shown.flatMap((p) => p.measured?.length ? [p.id] : []).sort();
      same(["CASE-03", "CASE-04"], await counted(), "the patients with counts");
      await api("POST", `/projects/${id}/metadata/set`, { slides: [slides.Multiplex], source: "user", pairs: [["Case", "CASE-05"]] });
      same(["CASE-03", "CASE-05"], await counted(), "the patients with counts after a new case");
    },
  })),
  {
    rule: "PAR-1",
    title: "a project made elsewhere is listed, and has its name when it is opened",
    async play(t) {
      const { page } = t;
      const later = await api("POST", "/projects", { name: "Made later" });
      await page.evaluate((id) => void (location.hash = `#/projects/${id}`), later.id);
      await page.getByRole("heading", { name: "Made later" }).waitFor();
      await page.getByRole("button", { name: "Edit project" }).waitFor();
      await api("POST", "/projects", { name: "Made last" });
      await page.evaluate(() => void (location.hash = "#/projects"));
      await page.getByRole("link", { name: /^Made last/ }).waitFor();
    },
  },
  ...[["a small phone", LITTLE], ["a phone held sideways", SIDEWAYS]].map(([on, size]) => ({
    rule: "NAV-1",
    title: `the places are along the bottom and hide nothing, on ${on}`,
    size,
    async play(t) {
      const { page } = t, { id } = t.project;
      const go = async (hash, ready) => {
        await page.evaluate((h) => void (location.hash = h), hash);
        await ready.first().waitFor();
      };
      const bar = page.getByRole("navigation", { name: "Places" });
      const clear = async (where) => {
        const wrong = await page.evaluate(async () => {
          const wrong = [];
          const bar = document.querySelector('nav[aria-label="Places"]').getBoundingClientRect();
          if (bar.left > 0 || bar.right < innerWidth || Math.abs(bar.bottom - innerHeight) > 1 || bar.height > 80) wrong.push(`the bar is at ${JSON.stringify(bar)}`);
          if (document.documentElement.scrollWidth > innerWidth + 1) wrong.push("it scrolls sideways");
          // A badge or a picture that comes late makes the page longer: go to its end again.
          for (let tall = 0, tries = 0; tall !== document.documentElement.scrollHeight && tries < 20; tries++) {
            tall = document.documentElement.scrollHeight;
            scrollTo(0, 1e6);
            await new Promise((r) => setTimeout(r, 300));
          }
          const page = document.querySelector("main.page");
          // What a table that scrolls by itself has further down is in reach there.
          for (const e of page.querySelectorAll("*")) if (!e.children.length && !e.closest(".sheet") && e.checkVisibility() && e.getBoundingClientRect().bottom > bar.top + 1) wrong.push(`${e.tagName} ${e.textContent.slice(0, 30)} ends under the bar`);
          // What the keyboard goes to can be seen.
          scrollTo(0, 0);
          for (const e of page.querySelectorAll("a[href], button:not(:disabled), input")) {
            if (!e.checkVisibility()) continue;
            e.focus();
            const r = e.getBoundingClientRect();
            if (r.top > bar.top - 24) wrong.push(`${e.getAttribute("aria-label") || e.textContent.trim().slice(0, 30)} has the focus out of sight`);
          }
          return wrong;
        });
        same("", wrong.join("; "), where);
      };
      await go("#/", page.getByRole("heading", { name: "Home" }));
      await page.getByRole("heading", { name: "Recent slides" }).waitFor();
      await clear("Home");
      await go("#/projects", page.getByRole("link", { name: /^My study/ }));
      await clear("Projects");
      await go(`#/projects/${id}`, page.getByLabel("Tick H&E"));
      await clear("a project");
      await page.getByLabel("Tick H&E").check();
      await clear("a project with a slide ticked");
      await go("#/work", page.getByRole("heading", { name: "Work" }));
      await clear("Work");
      await go("#/benchmarks", page.getByRole("heading", { name: "Summary" }));
      await clear("Benchmarks");
      await go("#/benchmarks/nuclei", page.getByRole("heading", { name: "Nucleus detection on H&E" }));
      await clear("a benchmark");
      // The slide keeps its room: the viewer has its tasks there instead.
      await bar.getByRole("link", { name: "Viewer" }).click();
      await t.until("the tasks are along the bottom", async () => {
        const r = await page.getByRole("navigation", { name: "Task" }).boundingBox();
        return r.y + r.height > size.height - 30 && !(await bar.isVisible());
      });
    },
  })),
  {
    rule: "NAV-4",
    title: "a click on another slide opens it, also while the view of the one before still moves",
    slide: "CRC-0007",
    also: ["CRC-0007", "CRC-0008"],
    async play(t) {
      const from = await t.page.evaluate(() => window.patina.page().place.slide);
      // The click and the view's last step, in the same moment.
      await t.page.evaluate(() => {
        const page = window.patina.page;
        const now = page();
        const [x, y, zoom] = now.place.view;
        [...document.querySelectorAll(".strip button")].find((b) => b.textContent.includes("CRC-0008")).click();
        window.patina.page = () => ({ ...now, place: { ...now.place, view: [x + 50, y, zoom] } });
        dispatchEvent(new Event("patina-change"));
        window.patina.page = page;
      });
      await t.until("the slide clicked is open", () => t.page.evaluate((from) => window.patina.page().place.slide !== from && document.querySelector('.strip [aria-current="true"]').textContent.includes("CRC-0008"), from));
    },
  },
  {
    rule: "NAV-5",
    title: "Back returns to the task before, and Forward goes on, on the same slide and place",
    async play(t) {
      await t.task("Annotate");
      await t.task("Cells");
      await t.button("Zoom in").click();
      await t.still();
      // The address takes in the new view a moment later.
      await t.page.waitForTimeout(1000);
      const before = await t.look();
      const back = async (go, task) => {
        await t.page[go]();
        await t.until(`${task} is the task again`, async () => (await t.look()).task === task);
        await t.page.waitForTimeout(500);
        await t.still();
        const after = await t.look();
        same([before.open, before.view], [after.open, after.view], `${go} moved the slide`);
      };
      await back("goBack", "Annotate");
      await back("goBack", "Look");
      await back("goForward", "Annotate");
    },
  },
  // #1111: they stayed over the page before, and were there on coming back.
  {
    rule: "NAV-5",
    title: "Back on a phone takes the search or the dialog that is open away with its page",
    size: PHONE,
    touch: true,
    async play(t) {
      const { page } = t, { id } = t.project;
      const go = (hash) => page.evaluate((h) => void (location.hash = h), hash);
      const slide = await page.evaluate(() => location.hash.split("?")[0]);
      const search = page.getByRole("dialog", { name: "Find anything" }), dialog = page.locator("dialog[open]");
      await go(`#/projects/${id}`);
      const edit = page.getByRole("button", { name: "Edit project" });
      await edit.waitFor();
      await go(slide);
      await page.getByRole("button", { name: /^Find anything/ }).tap();
      await search.waitFor();
      await page.goBack();
      await edit.waitFor();
      await page.goForward();
      await page.locator(".slidename").waitFor();
      same(0, await search.count(), "the search is still open");
      await page.goBack();
      await edit.tap();
      await dialog.waitFor();
      await page.getByLabel("Name", { exact: true }).fill("Not saved");
      const at = page.url();
      await page.goBack();
      await t.until("the page is another", async () => page.url() !== at);
      await t.until("the dialog is gone", async () => !(await dialog.count()), 5000);
      same("My study", (await api("GET", `/projects/${id}`)).name, "the project's name");
    },
  },
  {
    rule: "VIEW-2",
    title: "changing task changes neither the slide nor where you are on it",
    async play(t) {
      await t.button("Zoom in").click();
      await t.still();
      const before = await t.look();
      for (const task of ["Annotate", "Cells", "Review", "Compare", "Look"]) {
        await t.task(task);
        await t.still();
        const after = await t.look();
        same(before.open, after.open, `${task} opened another slide`);
        same(before.view, after.view, `${task} moved the slide`);
        same(before.annotations, after.annotations, `${task} changed the annotations`);
      }
    },
  },
  {
    rule: "VIEW-3",
    title: "Esc puts the tool down",
    async play(t) {
      await t.task("Annotate");
      await t.button("Rectangle").click();
      await t.until("the tool is in hand", async () => (await t.look()).tool === "rectangle");
      await t.page.keyboard.press("Escape");
      await t.until("Esc put it down", async () => (await t.look()).tool === "move");
    },
  },
  {
    rule: "VIEW-3",
    title: "leaving Annotate puts the tool down",
    async play(t) {
      await t.task("Annotate");
      await t.button("Rectangle").click();
      await t.until("the tool is in hand", async () => (await t.look()).tool === "rectangle");
      await t.task("Look");
      await t.until("leaving Annotate put it down", async () => (await t.look()).tool === "move");
    },
  },
  {
    rule: "MENU-1",
    title: "Find anything closes once Enter has run what it found",
    async play(t) {
      const before = (await t.look()).view[2];
      await t.button("Find anything").click();
      await t.page.keyboard.type("zoom in");
      await t.page.keyboard.press("Enter");
      await t.until("the slide is closer", async () => (await t.look()).view[2] > before);
      await t.page.waitForTimeout(300);
      check(!(await t.page.getByRole("dialog", { name: "Find anything" }).isVisible()), "Find anything is open again");
    },
  },
  {
    rule: "MENU-1",
    title: "Find anything lists what works here, and says what needs the Mac app",
    async play(t) {
      const box = t.page.getByRole("textbox", { name: "Find anything" });
      const listed = new Map();
      await t.button("Find anything").click();
      for (const menu of ["file", "edit", "view", "annotate", "analyze", "compare", "review", "go"]) {
        await box.fill(menu);
        for (const [name, why] of await t.page.locator(".palette [role=option]").evaluateAll((all) => all.map((e) => [e.querySelector("span").innerText, e.querySelector("small")?.innerText ?? null]))) listed.set(name, why);
      }
      await t.page.keyboard.press("Escape");
      for (const name of ["Viewer state", "List layers", "Set covered edges", "Toggle channel 9", "Close project", "Projects", "Notes panel", "Datasets", "Detect cells…", "Overview map"]) check(!listed.has(name), `${name} is listed`);
      for (const name of ["Open demo slide", "Slide library", "Trash…"]) same("Needs the Mac app", listed.get(name), name);
    },
  },
  ...[["File and Edit", ["File", "Edit"]], ["View", ["View"]], ["Annotate and Review", ["Annotate", "Review"]], ["Analyze", ["Analyze"]], ["Compare", ["Compare"]]].map(([said, menus]) => ({
    rule: "MENU-1",
    title: `whatever Find anything lists from ${said} runs on the slide the page shows`,
    async play(t) {
      const wrong = await t.page.evaluate(async (menus) => {
        const where = () => { const p = window.patina.page(); return String([p.place.slide, p.place.project, p.at, p.place.browser, location.hash.split("?")[0]]); };
        const before = where(), wrong = [];
        for (const { command, title } of window.patina.tools().filter((c) => menus.includes(c.menu) && !(c.inputSchema?.required ?? []).length)) {
          const c = window.patina.page().commands.find((c) => c.id === command);
          if (!c || c.reason || c.listed === false) continue;
          const why = await window.patina.act(command, {}).then(() => "", (e) => String(e?.message ?? e));
          // Nothing picked, say, is an answer. Not being there is not.
          if (/not available|no command/i.test(why)) wrong.push(`${title}: ${why}`);
          if (where() !== before) wrong.push(`${title}: from ${before} to ${where()}`);
        }
        return wrong;
      }, menus);
      same([], wrong, "these don't work in the page");
    },
  })),
  {
    rule: "PANE-1",
    title: "in Compare the zoom number and the overview map are the active pane's",
    async play(t) {
      await t.compare();
      const number = () => t.page.locator(".zoom span").first().innerText();
      const map = () => t.page.locator("button.overview").getAttribute("aria-label");
      const box = await t.page.locator("#patina").boundingBox();
      await t.page.mouse.click(box.x + box.width * 0.85, box.y + box.height * 0.5);
      await t.until("the map is the right slide's", async () => (await map()).includes("H&E"));
      const [before, zooms] = [await number(), (await t.look()).zooms];
      await t.button("Zoom in").click();
      await t.button("Zoom in").click();
      await t.until("the number follows the right slide", async () => (await number()) !== before);
      const after = (await t.look()).zooms;
      same(zooms[0], after[0], "the left slide's zoom");
      check(after[1] > zooms[1], "the right slide is closer");
      const centres = () => t.run("compare.state").then((c) => c.panes.map((p) => p.center_px ?? p.center));
      const from = await centres();
      const overview = await t.page.locator("button.overview").boundingBox();
      await t.page.mouse.click(overview.x + overview.width * 0.7, overview.y + overview.height * 0.7);
      await t.until("the map moves the right slide", async () => String((await centres())[1]) !== String(from[1]));
      same(from[0], (await centres())[0], "the left slide's place");
    },
  },
  {
    rule: "CTRL-1",
    title: "a channel's two handles can be parted again wherever they meet",
    async play(t) {
      const range = t.page.locator(".range").first();
      const ends = () => range.locator("input").evaluateAll((all) => all.map((e) => +e.value));
      const box = await range.boundingBox();
      const x = (v) => box.x + 7.5 + (v / 1000) * (box.width - 15);
      const y = box.y + 8.5;
      const drag = async (from, to) => {
        await t.page.mouse.move(x(from), y);
        await t.page.mouse.down();
        await t.page.mouse.move(x((from + to) / 2), y, { steps: 5 });
        await t.page.mouse.move(x(to), y, { steps: 5 });
        await t.page.mouse.up();
        await t.page.waitForTimeout(300);
      };
      for (const at of [1000, 500]) {
        let [low, high] = await ends();
        await drag(high, at);
        const top = (await ends())[1];
        await drag(low, Math.min(1000, at + 100));
        [low, high] = await ends();
        check(high - low < 5, `black stops at full colour: ${[low, high]}`);
        check(Math.abs(high - top) < 5, `full colour stays at ${top}: ${high}`);
        await drag(high, 200);
        [low, high] = await ends();
        check(Math.abs(low - 200) < 20 && Math.abs(high - top) < 5, `black comes back from ${top}: ${[low, high]}`);
        const shown = await t.page.evaluate(() => { const c = window.patina.page().slide.display.channels.find((c) => c.visible); return c.min < c.max; });
        check(shown, "black is below full colour");
      }
    },
  },
  {
    rule: "CTRL-4",
    title: "a channel's handles sit on its line on a phone",
    size: PHONE,
    async play(t) {
      await t.task("Look");
      const [line, thumb] = await t.page.locator(".range").first().evaluate((r) => {
        const line = getComputedStyle(r, "::after"), input = getComputedStyle(r.querySelector("input"));
        return [parseFloat(line.top) + parseFloat(line.height) / 2, parseFloat(input.top) + parseFloat(input.height) / 2];
      });
      check(Math.abs(line - thumb) < 1, `the line is at ${line}, the handles at ${thumb}`);
    },
  },
  ...[["a laptop", LAPTOP, ""], ["a phone", PHONE, ""], ["a laptop, from a link to a place", LAPTOP, "?view=20000,15000,0.06"]].map(([on, size, view]) => ({
    rule: "MSG-3",
    title: `while the viewer loads, a preview is where the slide will be, and nothing is said about it yet, on ${on}`,
    size,
    slide: "H&E",
    async play(t) {
      const { page } = t;
      let go;
      const held = new Promise((r) => (go = r));
      await page.route(/_bg\.wasm/, async (r) => { await held; await r.continue(); });
      await page.goto(`${page.url().split("?")[0]}${view}`);
      await page.reload();
      await page.getByText("Preview. You can move and zoom once the viewer has loaded").waitFor({ timeout: 20000 });
      check(!(await page.getByText("No annotations on this slide").isVisible()), "it says there are no annotations");
      if (size !== PHONE) await page.getByText("Loading what is on this slide").waitFor();
      await t.until("the preview's tiles are there", () => page.locator(".still img").evaluateAll((all) => all.length > 1 && all.every((i) => i.complete && i.naturalWidth)));
      await page.screenshot({ path: join(out, `preview-${size.width}${view && "-link"}.png`) });
      const still = await page.locator(".still img").first().evaluate((i) => {
        const r = i.getBoundingClientRect(), c = document.querySelector("#patina").getBoundingClientRect();
        return [r.left - c.left, r.top - c.top, r.width, r.height];
      });
      go();
      await t.until("the preview has gone", async () => !(await page.locator(".still").count()), 60000);
      const drawn = await page.evaluate(() => {
        const { place, slide } = window.patina.page(), c = document.querySelector("#patina").getBoundingClientRect();
        const [x, y, z] = place.view, [w, h] = slide.size;
        return [c.width / 2 - x * z, c.height / 2 - y * z, w * z, h * z];
      });
      check(still.every((v, i) => Math.abs(v - drawn[i]) < 3), `the preview was at ${still.map(Math.round)}, the slide is at ${drawn.map(Math.round)}`);
    },
  })),
  {
    rule: "MSG-3",
    title: "the Cells card says that the cells are loading, not that there are none",
    async play(t) {
      await t.task("Cells");
      await t.run("analysis.detect", { detector: "tiny-stardist", rect: [20000, 15000, 4000, 3000] });
      await t.until("there are cells", async () => (await t.look()).cells > 0, 60000);
      await t.still();
      await t.page.waitForTimeout(1500);
      let go;
      const held = new Promise((r) => (go = r));
      await t.page.route(/\/detections/, async (r) => { await held; await r.continue(); });
      await t.page.reload();
      await t.page.getByRole("navigation", { name: "Task" }).waitFor({ timeout: 40000 });
      await t.task("Cells");
      await t.page.getByText("Loading the cells on this slide").waitFor({ timeout: 40000 });
      check(!(await t.page.getByText(/^No cells (on|have been)/).isVisible()), "it says there are none");
      go();
      await t.until("the cells are there", async () => (await t.look()).cells > 0, 40000);
    },
  },
  {
    rule: "VIEW-3",
    title: "Esc clears the cells you picked, from the canvas or a button",
    async play(t) {
      await t.task("Cells");
      await t.run("analysis.detect", { detector: "tiny-stardist", rect: [20000, 15000, 4000, 3000] });
      await t.until("there are cells", async () => (await t.look()).cells > 0, 60000);
      const picked = () => t.page.evaluate(() => window.patina.page().slide.cells_selected);
      // With none picked, Invert picks them all.
      await t.page.evaluate(() => window.patina.act("selection.invert"));
      await t.until("every cell is picked", async () => (await picked()) === (await t.look()).cells);
      await t.page.keyboard.press("Escape");
      await t.until("none is picked", async () => (await picked()) === 0);
    },
  },
  {
    rule: "MSG-4",
    title: "a link to a slide or project that isn't there says so, shows no other slide, and leads back",
    async play(t) {
      const back = await t.page.evaluate(() => location.hash);
      const project = back.match(/projects\/([^/]+)/)[1];
      const go = (hash) => t.page.evaluate((h) => (location.hash = h), hash);
      await go(`#/projects/${project}/slides/999`);
      await t.page.getByRole("heading", { name: "This slide isn't here" }).waitFor();
      const cover = await t.page.evaluate(() => { const e = document.elementFromPoint(innerWidth / 2, innerHeight * 0.8); return !!e.closest(".missing"); });
      check(cover, "the slide before is still in view");
      check(!(await t.page.getByText("no slide 999").isVisible()), "the server's own words are shown");
      await t.page.getByRole("link", { name: /^All slides in/ }).last().click();
      await t.page.getByRole("link", { name: "Multiplex" }).waitFor();
      await go("#/projects/nope/slides/1");
      await t.page.getByRole("heading", { name: "This project isn't here" }).waitFor();
      await go("#/projects/nope");
      await t.page.getByRole("heading", { name: "This project isn't here" }).waitFor();
      // And the slide that was open is still there to go back to.
      await go(back);
      await t.until("the slide is back", async () => (await t.look()).open === "Multiplex");
      check(!(await t.page.locator(".missing").isVisible()), "the message is still up");
    },
  },
  {
    rule: "UNDO-1",
    title: "Undo takes back a shape, and Redo brings it back",
    async play(t) {
      await t.draw();
      await t.button("Undo").click();
      await t.until("the shape is gone", async () => (await t.look()).annotations === 0);
      await t.button("Redo").click();
      await t.until("the shape is back", async () => (await t.look()).annotations === 1);
    },
  },
  ...[["a laptop", LAPTOP], ["a small laptop", SMALL], ["a phone", PHONE]].map(([on, size]) => ({
    rule: "UNDO-1",
    title: `Undo is at the same place in every task on ${on}, and takes back what was done in another`,
    size,
    async play(t) {
      // With its sheet closed a phone shows no task as chosen.
      const shapes = (n) => () => t.page.evaluate((n) => window.patina.page().slide.annotations === n, n);
      const history = t.page.getByRole("group", { name: "History" });
      if (size === PHONE) check(!(await history.count()), "a phone shows Undo with nothing to undo");
      else check(await history.getByRole("button", { name: "Undo" }).isDisabled(), "Undo can be pressed with nothing to undo");
      await t.page.evaluate(() => window.patina.act("objects.add", { rectangle: [20000, 15000, 4000, 3000] }));
      await t.until("the shape is there", shapes(1));
      let at = null;
      for (const task of ["Look", "Annotate", "Cells", "Compare", "Review"]) {
        await t.task(task);
        await t.still();
        const undo = history.getByRole("button", { name: "Undo" });
        const b = await undo.boundingBox();
        at ??= b;
        same([at.x, at.y], [b.x, b.y], `Undo moves in ${task}`);
        check(await undo.evaluate((e) => { const r = e.getBoundingClientRect(); return document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2)?.closest("button") === e; }), `Undo is covered in ${task}`);
        check(/^Undo ./.test(await undo.getAttribute("title")), "Undo doesn't name what it takes back");
        await undo.click();
        await t.until(`Undo takes the shape back in ${task}`, shapes(0));
        await history.getByRole("button", { name: "Redo" }).click();
        await t.until(`Redo brings it back in ${task}`, shapes(1));
      }
    },
  })),
  ...[["the rail on a laptop", LAPTOP], ["the rail on a small laptop", SMALL], ["the bar on a phone", PHONE]].map(([on, size]) => ({
    rule: "NAV-1",
    title: `${on} goes from place to place and back to the slide as it was left`,
    size,
    async play(t) {
      const phone = size === PHONE;
      const places = t.page.getByRole("navigation", { name: "Places" });
      const go = (name) => places.getByRole("link", { name }).click();
      const now = (name) => t.until(`${name} is marked as the place`, async () => (await places.locator('[aria-current="page"]').innerText()).startsWith(name));
      await t.task("Cells");
      // The phone keeps the whole slide in view above its sheet; elsewhere
      // the slide has been moved.
      if (size !== PHONE) await t.page.evaluate(() => window.patina.act("view.set", { center: [20000, 15000], zoom: 0.05 }));
      await t.still();
      // The address takes in the new view a moment later.
      await t.page.waitForTimeout(1000);
      const box = () => t.page.locator(".overview i").evaluate((i) => i.getAttribute("style"));
      const before = await t.look(), map = phone ? null : await box();
      // On a phone the viewer has its tasks along the bottom, and the
      // places in the menu under the slide's name.
      if (phone) {
        check(!(await places.isVisible()), "the bar covers the slide");
        await t.page.locator(".slidename").click();
        await t.page.locator(".slidemenu").getByRole("link", { name: "Projects" }).click();
      } else {
        await now("Viewer");
        await go("Projects");
      }
      await t.page.getByRole("heading", { name: "My study", level: 1 }).waitFor();
      await now("Projects");
      await go("Projects");
      await t.page.getByRole("heading", { name: "Projects", level: 1 }).waitFor();
      await go("Work");
      // What it lists depends on the behaviours beside this one: one hands out a case.
      await t.page.getByRole("heading", { name: "Work", level: 1 }).waitFor();
      await now("Work");
      await go("Home");
      await t.page.getByRole("heading", { name: "Home", level: 1 }).waitFor();
      await now("Home");
      const reach = await places.locator("a, button").evaluateAll((all) => all.map((e) => [e.innerText.trim(), e.getBoundingClientRect()]).filter(([name, r]) => !name || r.height < 40 || r.width < 40 || r.top < 0 || r.bottom > innerHeight || r.right > innerWidth));
      same([], reach, "these are out of reach, or too small to tap");
      // Nothing at the end of a page is under the bar.
      check(await t.page.evaluate(() => { scrollTo(0, 1e6); const bar = document.querySelector("nav.rail").getBoundingClientRect(), page = document.querySelector("main").getBoundingClientRect(); return bar.top <= 0 ? page.left >= bar.right - 1 : page.bottom <= bar.top + 1; }), "the places cover the page");
      await go("Viewer");
      await t.until("the slide is back", async () => (await t.look()).open === before.open);
      await t.page.waitForTimeout(500);
      await t.still();
      const after = await t.look();
      same([before.task, before.view], [after.task, after.view], "the slide moved, or its task changed");
      if (!phone) same(map, await box(), "the box on the overview map");
    },
  })),
  {
    rule: "NAV-1",
    title: "Projects in the rail goes back to the open project, and from it to all of them",
    async play(t) {
      const places = t.page.getByRole("navigation", { name: "Places" });
      await places.getByRole("link", { name: "Home" }).click();
      await places.getByRole("link", { name: "Projects" }).click();
      await t.page.getByRole("heading", { name: "My study", level: 1 }).waitFor();
      await t.page.reload();
      await t.page.getByRole("heading", { name: "My study", level: 1 }).waitFor();
      // Nothing was opened since.
      check(await places.getByRole("button", { name: "Viewer" }).isDisabled(), "Viewer can be chosen with no slide open");
    },
  },
  ...[["a laptop", LAPTOP], ["a phone", PHONE]].map(([on, size]) => ({
    rule: "PAR-1",
    title: `Work lists the cases handed to you and opens their slides, on ${on}`,
    size,
    async play(t) {
      const { id, slides } = t.project;
      // Everybody here is the same person, with one list of work.
      const of = `CASE-${size.width}`;
      await api("POST", `/projects/${id}/metadata/set`, { slides: [slides["H&E"]], source: "user", pairs: [["Case", of]] });
      const { user } = await api("GET", "/me");
      await api("POST", `/projects/${id}/workflows`, { name: "Second reads", reviewers: [user.login], cases: [of], distribute: true, due: "2027-01-15" });
      await t.page.goto(`${origin}/app/#/work`);
      const work = t.page.getByRole("region", { name: "Cases" }).getByRole("link", { name: new RegExp(`^${of}`) }).filter({ hasText: "Second reads" });
      await work.waitFor();
      const said = await work.innerText();
      check(/My study/.test(said) && /0 of 1 slides done/.test(said) && /due .*2027/.test(said), `the case says ${said}`);
      same([], await controls(t.page, "Work"), "these break CTRL-3 or CTRL-4");
      await t.page.screenshot({ path: join(out, `work-${size.width}.png`) });
      await work.click();
      await t.until("its slide is open", () => t.page.evaluate((id) => String(window.patina.page().place?.slide) === id, String(slides["H&E"])), 20000);
    },
  })),
  ...[["a laptop", LAPTOP], ["a phone", PHONE]].map(([on, size]) => ({
    rule: "NAV-1",
    title: `Benchmarks goes from a kind of image to a result, and Back returns to where it was, on ${on}`,
    size,
    async play(t) {
      const { page } = t;
      // The page scrolls, so what is off the screen is still in reach.
      const names = async (where) => (await controls(page, where)).filter((w) => !w.endsWith("is out of reach"));
      await page.goto(`${origin}/app/#/`);
      await page.getByRole("navigation", { name: "Places" }).getByRole("link", { name: "Benchmarks" }).click();
      await page.getByRole("heading", { name: "Method performance by image type and tissue" }).waitFor();
      await page.getByRole("button", { name: "CT", exact: true }).click();
      await page.getByRole("link", { name: /^Organ segmentation/ }).waitFor();
      await page.getByRole("button", { name: "By organ and tumour" }).click();
      const table = page.getByRole("region", { name: "Scores by organ and tumour" });
      await table.getByRole("rowheader", { name: "Kidney" }).waitFor();
      same([], await names("Benchmarks"), "these break CTRL-3 or CTRL-4");
      await page.screenshot({ path: join(out, `benchmarks-${size.width}.png`), fullPage: true });
      await table.getByRole("row", { name: /^Lung/ }).getByRole("link").first().click();
      await page.getByRole("heading", { name: "Lung" }).waitFor();
      await page.getByText(/^Pan-Cancer-Nuclei-Seg, \d+ patients/).waitFor();
      // The pictures come with their outlines, and a method can be chosen.
      await page.getByLabel("Organ").selectOption("breast");
      const caption = page.getByText(/^About the median F1/);
      await caption.waitFor();
      check(/StarDist detected \d+ of \d+ annotated nuclei/.test(await caption.innerText()), "the picture doesn't say how StarDist did");
      await page.getByRole("button", { name: "KongNet", exact: true }).click();
      await page.getByText(/KongNet detected \d+ of \d+ annotated nuclei/).waitFor();
      same([], await names("Finding nuclei"), "these break CTRL-3 or CTRL-4");
      await page.goBack();
      await table.waitFor();
      // Back to the row that was left, with the columns still named.
      const row = table.getByRole("row", { name: /^Lung/ });
      await t.until("the row is on screen again", async () => { const r = await row.boundingBox(); return r.y > 0 && r.y < size.height; });
      const [name, lung] = [await table.getByRole("columnheader", { name: "StarDist" }).boundingBox(), await row.boundingBox()];
      check(name.y >= 0 && name.y + name.height <= lung.y + 1, `the names of the columns scrolled away: ${JSON.stringify([name, lung])}`);
      check(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), "the table makes the page scroll sideways");
      // What the table says of an organ comes first on the page behind it.
      await row.getByRole("link", { name: /accuracy of classification/ }).click();
      await page.getByRole("heading", { name: /^Lung: accuracy \d+%/ }).waitFor();
      await page.goBack();
      await table.waitFor();
      check(await page.getByRole("button", { name: "CT", exact: true }).getAttribute("aria-pressed") === "true", "the kind of image was forgotten");
      await page.goto(`${origin}/app/#/benchmarks/no-such-thing`);
      await page.getByRole("heading", { name: "No such benchmark" }).waitFor();
    },
  })),
  ...[["a laptop", LAPTOP], ["a phone", PHONE]].map(([on, size]) => ({
    rule: "PAR-1",
    title: `a project's slides say where they stand with patient information, on ${on}`,
    size,
    async play(t) {
      const { page } = t, { id, slides } = t.project;
      await api("PUT", `/projects/${id}/phi`, { slides: [slides["H&E"]], state: "contains_phi", reason: "a name on the label" });
      await page.goto(`${origin}/app/#/projects/${id}`);
      const tile = (name) => page.locator(".grid .tile").filter({ hasText: name });
      await tile("H&E").locator(".phi").filter({ hasText: /^PHI: Someone found patient information/ }).waitFor();
      same(0, await tile("Multiplex").locator(".phi").count(), "chips on a slide nobody checked");
      // No chip is not a clean bill. (The damaged file may have been checked by now.)
      await page.getByText(/^(1 slide has|2 slides have) not been checked for patient information \(PHI\)$/).waitFor();
      await page.getByPlaceholder("Filter slides").fill("phi");
      await t.until("the filter finds the chip", async () => (await tile("H&E").count()) === 1 && (await tile("Multiplex").count()) === 0);
      await tile("H&E").scrollIntoViewIfNeeded();
      await page.screenshot({ path: join(out, `phi-${size.width}.png`) });
    },
  })),
  ...[["a laptop", LAPTOP], ["a phone", PHONE]].map(([on, size]) => ({
    rule: "PAR-2",
    title: `a slide marked for patient information says why, and where that is decided, on ${on}`,
    size,
    async play(t) {
      const { page } = t, { id, slides } = t.project;
      // The server's own tests check a slide for real; here its answer is given.
      await page.route(/\/api\/v1\/projects\/[^/]+\/phi$/, async (r) => {
        const got = await r.fetch().catch(() => null), all = await got?.json().catch(() => null);
        if (!all) return;
        for (const s of all) if (s.slide === slides.Multiplex) Object.assign(s, { standing: "flagged", found: ["a date, in the file's metadata", "ink on the slide could not be ruled out: look over all of it"] });
          // Others here may have marked this one.
          else if (s.slide === slides["H&E"]) s.standing = "not_checked";
        await r.fulfill({ response: got, json: all }).catch(() => {});
      });
      await page.goto(`${origin}/app/#/projects/${id}/slides/${slides.Multiplex}`);
      await page.reload();
      if (size === PHONE) await t.task("Look");
      const why = page.getByRole("button", { name: /Patient information \(PHI\): why, and where to decide/ });
      await why.waitFor({ timeout: 20000 });
      await page.screenshot({ path: join(out, `phi-look-${size.width}.png`) });
      await why.click();
      const block = page.getByRole("region", { name: "Patient information (PHI)" });
      await block.getByText("A date, in the file's metadata").waitFor();
      await block.getByText("Ink on the slide could not be ruled out: look over all of it").waitFor();
      await block.getByText("Open the slide in the Mac app: its decision sheet", { exact: false }).waitFor();
      same([], await controls(page, "Review"), "these break CTRL-3 or CTRL-4");
      await page.screenshot({ path: join(out, `phi-why-${size.width}.png`) });
      if (size === PHONE) return;
      await t.task("Look");
      for (const word of ["PHI", "patient"]) {
        await page.keyboard.press("Control+k");
        await page.getByRole("textbox", { name: "Find anything" }).fill(word);
        await page.getByRole("option", { name: /^Patient information \(PHI\)/ }).click();
        await block.waitFor();
        await t.task("Look");
      }
      // A slide with nothing to decide doesn't speak of it.
      await t.strip("H&E").click();
      await t.until("the H&E slide is open", () => page.evaluate((id) => String(window.patina?.page?.().place?.slide) === id, String(slides["H&E"])), 20000);
      same(0, await why.count(), "buttons about patient information on a slide that isn't marked");
    },
  })),
  ...[["a laptop", LAPTOP], ["a phone", PHONE]].map(([on, size]) => ({
    rule: "MSG-3",
    title: `a slide that is still loading says so until all of it is there, on ${on}`,
    size,
    async play(t) {
      const { page } = t, { id, slides } = t.project;
      const said = page.getByRole("status").filter({ hasText: /^Still loading: / });
      await page.goto(`${origin}/app/#/projects/${id}/slides/${slides["H&E"]}`);
      await t.until("the H&E slide is open", () => page.evaluate((id) => String(window.patina?.page?.().place?.slide) === id, String(slides["H&E"])), 20000);
      await t.still();
      same(0, await said.count(), "words about loading on a slide that is all there");
      // Closer in, the sharper tiles are slow: what is there is a blur.
      let held = [], hold = true;
      await page.route(/\/tiles?[/?]/, async (r) => {
        if (hold) await new Promise((go) => held.push(go));
        await r.continue().catch(() => {});
      });
      await page.evaluate(() => window.patina.act("view.set", { center: [30200, 20200], zoom: 0.8 }));
      await said.waitFor({ timeout: 20000 });
      await page.screenshot({ path: join(out, `still-loading-${size.width}.png`) });
      check(await page.evaluate(() => !!window.patina.page().slide.still_loading), "programs are not told");
      hold = false;
      held.forEach((go) => go());
      await said.waitFor({ state: "detached", timeout: 20000 });
      await page.screenshot({ path: join(out, `loaded-${size.width}.png`) });
    },
  })),
  ...[["a laptop", LAPTOP], ["a phone", PHONE]].map(([on, size]) => ({
    rule: "MSG-5",
    title: `Work says when an automatic step failed, not that it runs, on ${on}`,
    size,
    async play(t) {
      const { id, slides } = t.project;
      const of = `FAILED-${size.width}`;
      await api("POST", `/projects/${id}/metadata/set`, { slides: [slides["H&E"]], source: "user", pairs: [["Case", of]] });
      const { user } = await api("GET", "/me");
      await api("POST", `/projects/${id}/workflows`, { name: "Failed reads", reviewers: [user.login], cases: [of], distribute: true });
      // The server's own tests fail a step for real; here its answer is given.
      await t.page.route(/\/api\/v1\/my-work/, async (r) => {
        const got = await r.fetch().catch(() => null), mine = await got?.json().catch(() => null);
        if (!mine) return; // asked again as the page closed
        for (const c of mine.items.filter((c) => c.case === of)) {
          c.stage = "check";
          c.next = null;
          for (const s of c.slides) Object.assign(s, { stage: "check", problem: "Outline the kidneys: the scan has no slices" });
        }
        await r.fulfill({ response: got, json: mine }).catch(() => {});
      });
      await t.page.goto(`${origin}/app/#/work`);
      const row = t.page.getByRole("region", { name: "Cases" }).getByRole("link", { name: new RegExp(`^${of}`) });
      await row.waitFor();
      const said = await row.innerText();
      check(/Automatic step failed/.test(said) && /Outline the kidneys: the scan has no slices/.test(said), `the case says ${said}`);
      await t.page.screenshot({ path: join(out, `work-failed-${size.width}.png`) });
      await row.click();
      await t.page.getByRole("heading", { name: "My study" }).waitFor();
    },
  })),
  {
    rule: "MSG-5",
    title: "a prediction layer that lies outside the slide says so",
    async play(t) {
      const place = await t.page.evaluate(() => window.patina.page().place);
      const at = `/projects/${place.project}/slides/${place.slide}/predictions/`;
      const far = [0, 1, 2].map((i) => [9000000 + i * 1024, 8000, 1024, 1024]);
      await api("PUT", `${at}far`, { name: "Far off", tiles: far, values: [0.1, 0.5, 0.9] });
      await api("PUT", `${at}near`, { name: "Near", tiles: far.map(([, ...r], i) => [8000 + i * 1024, ...r]), values: [0.1, 0.5, 0.9] });
      const layer = (name) => t.page.getByRole("list", { name: "Prediction layers" }).getByRole("listitem").filter({ hasText: name });
      await layer("Far off").getByText("All 3 tiles lie outside the slide").waitFor({ timeout: 20000 });
      await layer("Near").waitFor();
      same(0, await layer("Near").getByText("outside the slide").count(), "warnings on a layer that fits");
      await t.page.screenshot({ path: join(out, "prediction-outside.png") });
    },
  },
  {
    rule: "UNDO-1",
    title: "Cmd+Z undoes after a button, a tab or a slider too, and leaves a text field its own",
    async play(t) {
      const shapes = (n) => async () => (await t.look()).annotations === n;
      await t.draw();
      // In the shape's name, it takes back the typing.
      const name = t.page.getByLabel("Name", { exact: true });
      await name.click();
      await t.page.keyboard.type("abc");
      await t.page.keyboard.press("ControlOrMeta+z");
      await t.still();
      same(1, (await t.look()).annotations, "undo in the name field took the shape");
      await t.task("Look");
      await t.page.keyboard.press("ControlOrMeta+z");
      await t.until("the name is as it was, or the shape is gone", async () => (await t.look()).redo);
      while ((await t.look()).annotations) await t.page.keyboard.press("ControlOrMeta+z").then(t.still);
      while ((await t.look()).redo) await t.page.keyboard.press("ControlOrMeta+Shift+z").then(t.still);
      await t.until("Shift brings it back", shapes(1));
      await t.page.locator('input[type="range"]').first().focus();
      await t.page.keyboard.press("ArrowRight");
      await t.until("the slider moved", async () => /^Change/.test((await t.look()).undo));
      const { undo } = await t.look();
      await t.page.keyboard.press("ControlOrMeta+z");
      await t.until("undo took back the slider", async () => (await t.look()).redo === undo);
    },
  },
  {
    rule: "UNDO-1",
    title: "a decision on an agent's finding can be taken back, on its note and with Cmd+Z",
    async play(t) {
      await t.run("notes.start", { title: "Screen" });
      await t.run("notes.post", { kind: "finding", text: "Atypical nuclei", anchor: { region: [20000, 15000, 24000, 18000] } });
      await t.task("Review");
      const accept = t.button("Accept"), decided = t.page.getByText(/^Accepted by/);
      await accept.click();
      await decided.waitFor();
      await t.button("Undo the decision on finding 1").click();
      await accept.click();
      await decided.waitFor();
      await t.page.keyboard.press("ControlOrMeta+z");
      await accept.waitFor();
      await t.page.keyboard.press("ControlOrMeta+Shift+z");
      await decided.waitFor();
    },
  },
  {
    rule: "UNDO-1",
    title: "cleared cells come back with Undo",
    async play(t) {
      await t.run("analysis.detect", { rect: [20000, 15000, 1500, 1000] });
      await t.until("there are cells", async () => (await t.look()).cells > 0, 60000);
      const { cells } = await t.look();
      await t.page.evaluate(() => window.patina.act("detections.clear"));
      await t.until("they are gone", async () => (await t.look()).cells === 0);
      await t.page.keyboard.press("ControlOrMeta+z");
      await t.until("they are back", async () => (await t.look()).cells === cells);
    },
  },
  {
    rule: "UNDO-1",
    title: "Undo takes back the cells just found, and then the change made before them",
    async play(t) {
      const act = (command, args) => t.page.evaluate(([c, a]) => window.patina.act(c, a), [command, args]);
      const undoes = (what) => t.until(`Undo is for ${what}`, async () => new RegExp(what).test((await t.look()).undo), 60000);
      await act("analysis.detect", { rect: [20000, 15000, 1500, 1000] });
      await undoes("^Find");
      const { cells } = await t.look();
      await act("detections.classify", { measurement: "Nucleus: Area µm^2", threshold: 0, above: "Tumor" });
      await undoes("^Classify");
      await act("analysis.detect", { rect: [30000, 20000, 1500, 1000] });
      await undoes("^Find");
      check((await t.look()).cells > cells, "no more cells were found");
      await t.page.keyboard.press("ControlOrMeta+z");
      await undoes("^Classify");
      same(cells, (await t.look()).cells, "the cells found last are still there");
      await t.page.keyboard.press("ControlOrMeta+z");
      await undoes("^Find");
      await t.page.keyboard.press("ControlOrMeta+z");
      await t.until("the first cells are gone too", async () => (await t.look()).cells === 0);
    },
  },
  ...[["a laptop", LAPTOP], ["a phone", PHONE]].map(([on, size]) => ({
    rule: "UNDO-1",
    title: `sets of cells are kept, compared, switched and removed, and Undo takes each back, on ${on}`,
    size,
    async play(t) {
      const act = (command, args) => t.page.evaluate(([c, a]) => window.patina.act(c, a), [command, args]);
      const sets = () => t.page.evaluate(() => window.patina.page().slide.cell_sets);
      const undoes = (what) => t.until(`Undo is for ${what}`, async () => new RegExp(what).test((await t.look()).undo), 60000);
      const kept = t.page.getByRole("list", { name: "Kept sets of cells" });
      await t.task("Cells");
      await act("analysis.detect", { rect: [20000, 15000, 1500, 1000] });
      await undoes("^Find");
      const { cells } = await t.look();
      const model = (await sets()).current.name;

      await t.button("Keep a copy").click();
      await t.button(`Rename ${model}, copy`).click();
      await t.page.getByLabel("New name").fill("First pass");
      await t.button("Save").click();
      await kept.getByText("First pass").waitFor();
      same(cells, (await sets()).kept[0].cells, "the copy's cells");

      // More cells of the same model go into the current set, not the copy.
      await act("analysis.detect", { rect: [22000, 16500, 1500, 1000] });
      await undoes("^Find");
      const more = (await t.look()).cells;
      check(more > cells, "no more cells were found");
      same(1, (await sets()).kept.length, "kept sets");
      await t.button("Compare First pass with the current cells").click();
      await kept.getByText(`In both: ${cells} cells`).waitFor();
      await kept.getByText(/^Only in First pass \(kept\): 0 cells/).waitFor();
      // The comparison and the outlines stay through the refresh in the background.
      await t.button("Show First pass").click();
      await t.page.waitForTimeout(12000);
      same([true, "first-pass"], await sets().then((s) => [s.kept[0].visible, s.compared?.id]), "shown and compared after a while");
      await t.page.screenshot({ path: join(out, `cell-sets-${size.width}.png`) });

      await t.button("Switch to First pass").click();
      await t.until("the first cells are the current ones", async () => (await t.look()).cells === cells);
      await kept.getByText(model).waitFor();
      await t.reload();
      await t.until("they still are when the page is loaded again", async () => {
        const { current } = await sets();
        return current.name === "First pass" && current.cells === cells;
      }, 20000);
      await t.task("Cells");
      await t.button(`Remove ${model}`).click();
      await kept.waitFor({ state: "detached" });
      await act("edit.undo", {});
      await kept.getByText(model).waitFor();
      same(more, (await sets()).kept[0].cells, "the cells put back");
    },
  })),
  {
    rule: "UNDO-1",
    title: "a removed set of cells stays removed when a list asked for before arrives after",
    async play(t) {
      const { page } = t;
      await t.task("Cells");
      await page.evaluate(() => window.patina.act("analysis.detect", { rect: [20000, 15000, 1500, 1000] }));
      await t.until("there are cells", async () => /^Find/.test((await t.look()).undo), 60000);
      await t.button("Keep a copy").click();
      const kept = page.getByRole("list", { name: "Kept sets of cells" });
      await kept.waitFor();
      // The page asks for the list every 10 s. Hold one answer back until
      // the set is gone.
      let answered, let_go, held = false;
      const has = new Promise((r) => (answered = r)), gone = new Promise((r) => (let_go = r));
      await page.route(/\/predictions$/, async (r) => {
        if (held || r.request().method() !== "GET") return r.continue();
        held = true;
        const response = await r.fetch();
        answered();
        await gone;
        await r.fulfill({ response });
      });
      await has;
      await kept.getByRole("button", { name: /^Remove/ }).click();
      await kept.waitFor({ state: "detached" });
      let_go();
      for (let k = 0; k < 15; k++) {
        await page.waitForTimeout(100);
        check(!(await kept.isVisible()), "the removed set is back");
      }
    },
  },
  {
    rule: "UNDO-1",
    title: "cells the server kept before another model's run can be switched to",
    async play(t) {
      const act = (command, args) => t.page.evaluate(([c, a]) => window.patina.act(c, a), [command, args]);
      const sets = () => t.page.evaluate(() => window.patina.page().slide.cell_sets);
      await t.task("Cells");
      // Several times: whether a run's numbers survived was a matter of luck.
      for (const [k, detector] of ["nuclei-threshold", "tiny-stardist", "nuclei-threshold", "tiny-stardist"].entries()) {
        await act("analysis.detect", { rect: [20000 + 4000 * (k >> 1), 15000, 1500, 1000], detector });
        await t.until(`run ${k + 1} is done`, async () => (await t.run("analysis.status")).state === "done", 60000);
      }
      await t.until("a set was kept", async () => (await sets()).kept.length > 0, 20000);
      for (const { id, name, cells } of (await sets()).kept) {
        await act("cellsets.use", { id });
        await t.until(`${name} is the current set`, async () => (await sets()).current.cells === cells);
      }
    },
  },
  {
    rule: "UNDO-1",
    title: "Undo takes back cells found after reloading a slide that already has cells",
    async play(t) {
      const act = (command, args) => t.page.evaluate(([c, a]) => window.patina.act(c, a), [command, args]);
      const undoes = (what) => t.until(`Undo is for ${what}`, async () => new RegExp(what).test((await t.look()).undo), 60000);
      await act("analysis.detect", { rect: [20000, 15000, 1500, 1000] });
      await undoes("^Find");
      const { cells } = await t.look();
      check(cells > 0, "first detection found cells");
      await t.reload();
      await t.until("reloaded cells appear", async () => (await t.look()).cells === cells, 20000);
      await act("analysis.detect", { rect: [30000, 20000, 1500, 1000] });
      await undoes("^Find");
      check((await t.look()).cells > cells, "second detection added cells");
      await t.page.keyboard.press("ControlOrMeta+z");
      await t.until("back to the first cells", async () => (await t.look()).cells === cells);
      // Classify and immediately Undo (before autosave) must also work.
      await act("detections.classify", { measurement: "Nucleus: Area µm^2", threshold: 0, above: "Tumor" });
      await undoes("^Classify");
      await t.page.keyboard.press("ControlOrMeta+z");
      await t.until("classify undone", async () => !/^Classify/.test((await t.look()).undo ?? ""));
    },
  },
  {
    rule: "AI-1",
    title: "a finding is purple until a person has decided",
    async play(t) {
      await t.run("notes.start", { title: "Screen" });
      await t.run("notes.post", { kind: "finding", text: "Atypical nuclei", anchor: { region: [20000, 15000, 24000, 18000] } });
      await t.task("Review");
      const pin = () => t.page.locator(".notes .pin").evaluate((e) => getComputedStyle(e).backgroundColor);
      await t.button("Accept").waitFor();
      same("rgb(184, 146, 255)", await pin(), "the pin's colour");
      await t.button("Accept").click();
      await t.until("the pin is green", async () => (await pin()) === "rgb(95, 211, 141)");
    },
  },
  {
    rule: "PAR-1",
    title: "Review on a phone leads to where the class is changed",
    size: PHONE,
    async play(t) {
      await t.run("objects.add", { rectangle: [20000, 15000, 4000, 3000] });
      await t.task("Review");
      await t.button("Next annotation").click();
      check(!(await t.page.getByText("on the right").isVisible()), "it points to the right, where nothing is");
      await t.button("Change its class").click();
      await t.page.getByRole("group", { name: "Class" }).waitFor();
    },
  },
  {
    rule: "PAR-1",
    title: "a line shows its length and points their count, on the card and in the list, on a phone",
    size: PHONE,
    async play(t) {
      const line = await t.run("objects.add", { geometry: { type: "LineString", coordinates: [[20000, 15000], [24000, 15000]] } });
      const points = await t.run("objects.add", { geometry: { type: "MultiPoint", coordinates: [[20000, 18000], [21000, 18000], [22000, 18000]] } });
      const { features } = await t.run("objects.get", {});
      const um = features.find((f) => f.id === line.id).properties.patina.measurements.length_um;
      const length = um >= 1000 ? `${(um / 1000).toFixed(2)} mm` : `${um.toFixed(1)} µm`;
      const card = t.page.getByRole("region", { name: "Selected" });
      for (const [id, size] of [[line.id, length], [points.id, "3 points"]]) {
        await t.run("objects.select", { ids: [id] });
        await card.locator(".facts").getByText(size).waitFor();
        check(!/LineString|MultiPoint/.test(await card.innerText()), "the card has a word of the file format");
      }
      await t.task("Annotate");
      const list = t.page.getByRole("list", { name: "Annotations" });
      for (const size of [length, "3 points"]) await list.getByText(size).waitFor();
    },
  },
  {
    rule: "VIEW-2",
    title: "a half-written note is still there after Back, another task and turning the phone",
    size: PHONE,
    async play(t) {
      const { page } = t, words = "Is this necrosis or";
      const box = page.getByRole("textbox", { name: "Write a note", exact: true });
      const there = (after) => t.until(`the note is there after ${after}`, async () => (await box.inputValue()) === words);
      await t.task("Review");
      await box.fill(words);
      await t.task("Look");
      await box.waitFor({ state: "detached" });
      await t.task("Review");
      await there("another task");
      await page.goBack();
      await box.waitFor({ state: "detached" });
      await t.task("Review");
      await there("Back");
      await page.evaluate((id) => void (location.hash = `#/projects/${id}`), t.project.id);
      await page.getByRole("link", { name: "Multiplex" }).click();
      await t.task("Review");
      await there("a visit to the project");
      await page.setViewportSize(SIDEWAYS);
      await page.setViewportSize(PHONE);
      await t.task("Review");
      await there("turning the phone");
      // Another slide has its own, and what is sent is gone.
      await page.evaluate(([id, slide]) => void (location.hash = `#/projects/${id}/slides/${slide}`), [t.project.id, t.project.slides["H&E"]]);
      await t.until("the H&E slide is open", async () => (await t.look()).open === "H&E", 40000);
      await t.task("Review");
      await t.until("its note is empty", async () => (await box.inputValue()) === "");
      await box.fill("Sent");
      await t.button("Add note").click();
      await t.until("the box is empty again", async () => (await box.inputValue()) === "");
    },
  },
  {
    rule: "VIEW-2",
    title: "a note stays about the place where it was begun, until it is moved",
    size: PHONE,
    async play(t) {
      const { page } = t;
      const { id } = await t.run("objects.add", { rectangle: [30000, 20000, 2000, 2000] });
      await t.run("objects.select", { ids: [] });
      await t.run("view.set", { center: [10000, 10000], zoom: 0.05 });
      await t.task("Review");
      // The slide makes room for the sheet a frame later.
      await t.still();
      const box = page.getByRole("textbox", { name: "Write a note", exact: true });
      const begin = async () => {
        await box.fill("Pale here");
        await page.getByText("About the part of the slide in view", { exact: true }).waitFor();
        const from = await page.evaluate(() => window.patina.page().slide.in_view);
        await t.run("objects.select", { ids: [id] });
        await page.getByText("About the part of the slide in view when you began").waitFor();
        return from;
      };
      const kept = async (n) => {
        let notes;
        await t.until(`${n} notes are kept`, async () => (notes = (await t.run("notes.list", {})).notes).length === n);
        return notes[n - 1].anchor;
      };
      const from = await begin();
      await t.button("Add note").click();
      const anchor = await kept(1);
      check(anchor.rect.every((v, i) => Math.abs(v - from[i]) < 2), `it is about ${JSON.stringify(anchor)}, begun at ${JSON.stringify(from)}`);
      await t.run("objects.select", { ids: [] });
      await begin();
      await t.button("Make it about what is selected now").click();
      await page.getByText("About the selected annotation", { exact: true }).waitFor();
      await t.button("Add note").click();
      same([id], (await kept(2)).ids, "what the second is about");
    },
  },
  ...[["a phone", PHONE], ["a laptop", LAPTOP]].map(([on, size]) => ({
    rule: "PAR-1",
    title: `pressing a note's pin on the slide opens the note, on ${on}`,
    size,
    touch: size === PHONE,
    async play(t) {
      const { page } = t;
      await t.run("notes.start", { title: "Screen" });
      const at = [20000, 15000];
      for (let i = 0; i < 8; i++) await t.run("notes.post", { kind: "observation", text: `Note ${i + 1}`, anchor: { point: [at[0] + 3000 * (i % 4), at[1] + 3000 * (i >> 2)] } });
      // Something under the pin, which the press must not pick.
      await t.run("objects.add", { rectangle: [at[0] - 1500, at[1] - 1500, 3000, 3000] });
      await t.run("objects.select", { ids: [] });
      await t.run("view.set", { center: at });
      await t.still();
      const press = async () => {
        const box = await page.locator("#patina").boundingBox();
        const [cx, cy, zoom] = await page.evaluate(() => window.patina.page().place.view);
        // The pin stands just above its point.
        const [x, y] = [box.x + box.width / 2 + (at[0] - cx) * zoom, box.y + box.height / 2 + (at[1] - cy) * zoom - 14];
        await (size === PHONE ? page.touchscreen.tap(x, y) : page.mouse.click(x, y));
        await note.getByText("Note 1", { exact: true }).waitFor();
      };
      const note = page.locator(".notes .note.shown");
      await press();
      await t.until("the note is in view", () => note.evaluate((e) => {
        const [n, s] = [e.getBoundingClientRect(), e.closest(".scroll, .card, section").getBoundingClientRect()];
        return n.top >= s.top - 1 && n.bottom <= Math.min(s.bottom, innerHeight) + 1;
      }));
      same([], await page.evaluate(() => window.patina.page().slide.selected), "what is picked");
      if (size === PHONE) {
        // And again, once its sheet is closed.
        await page.getByRole("button", { name: "Close panel" }).click();
        await note.waitFor({ state: "detached" });
        // The slide moves into the room the sheet leaves a frame later.
        await t.still();
        await press();
      }
    },
  })),
  {
    rule: "MSG-4",
    title: "a locked annotation keeps its class when another is picked",
    async play(t) {
      const { id } = await t.run("objects.add", { rectangle: [20000, 15000, 4000, 3000], class: "Tumor", locked: true });
      await t.task("Annotate");
      const group = t.page.getByRole("group", { name: "Class", exact: true });
      await group.waitFor();
      await group.getByRole("button", { name: "Stroma" }).click();
      await t.page.getByRole("alert").filter({ hasText: /locked/i }).waitFor();
      const got = await t.run("objects.get", { ids: [id] });
      same("Tumor", got.features[0]?.properties?.classification?.name, "the locked annotation's class");
    },
  },
  ...[["a laptop", LAPTOP], ["a phone", PHONE]].map(([on, size]) => ({
    rule: "MSG-4",
    title: `the card and the list show a lock, and what it refuses says so with a button to unlock, on ${on}`,
    size,
    async play(t) {
      const { page } = t;
      const { id } = await t.run("objects.add", { rectangle: [20000, 15000, 4000, 3000], class: "Tumor" });
      const of = async () => (await t.run("objects.get", { ids: [id] })).features[0].properties;
      const card = page.getByRole("region", { name: /^Selected/ });
      const lock = card.getByRole("button", { name: "Lock Tumor" });
      same("false", await lock.getAttribute("aria-pressed"), "it starts unlocked");
      await lock.click();
      await card.getByText("Locked: it can't be moved, changed or deleted.").waitFor();
      same("true", await lock.getAttribute("aria-pressed"), "the card's lock");
      const alert = page.getByRole("alert");
      for (const [what, press] of [["its class", () => card.getByRole("button", { name: "Stroma" }).click()], ["the bin", () => card.getByRole("button", { name: "Delete Tumor" }).click()]]) {
        await press();
        await alert.filter({ hasText: "is locked" }).waitFor();
        check(!/objects\.|[0-9a-f]{8}-/.test(await alert.innerText()), `${what}: it says ${await alert.innerText()}`);
        same("Tumor", (await of()).classification.name, "its class");
        await alert.getByRole("button", { name: "Close message" }).click();
        await alert.waitFor({ state: "detached" });
      }
      await card.getByRole("button", { name: "Stroma" }).click();
      await page.screenshot({ path: join(out, `locked-${size.width}.png`) });
      await alert.getByRole("button", { name: "Unlock" }).click();
      await t.until("it is unlocked", async () => !(await of()).isLocked);
      await alert.waitFor({ state: "detached" });
      await card.getByRole("button", { name: "Stroma" }).click();
      await t.until("its class changes", async () => (await of()).classification.name === "Stroma");
      // And from the list.
      await t.run("objects.lock", { ids: [id] });
      await t.task("Annotate");
      await page.screenshot({ path: join(out, `locked-list-${size.width}.png`) });
      await page.getByRole("list", { name: "Annotations" }).getByRole("button", { name: "Unlock Stroma" }).click();
      await t.until("the list unlocks it", async () => !(await of()).isLocked);
    },
  })),
  {
    rule: "UNDO-1",
    title: "Delete and Backspace delete the annotation chosen in the list, and only letters while typing",
    async play(t) {
      const { page } = t;
      const shapes = (n) => t.until(`${n} shapes`, async () => (await t.look()).annotations === n);
      const list = page.getByRole("list", { name: "Annotations" }).getByRole("button");
      for (const x of [20000, 26000]) await t.run("objects.add", { rectangle: [x, 15000, 4000, 3000] });
      await t.run("objects.select", { ids: [] });
      await t.task("Annotate");
      const name = page.getByRole("textbox", { name: "Name", exact: true });
      for (const [k, key] of [[1, "Delete"], [0, "Backspace"]]) {
        await list.first().click();
        await name.waitFor();
        await name.press("End");
        await page.keyboard.press("Backspace");
        await page.waitForTimeout(300);
        await shapes(k + 1);
        await list.first().focus();
        await page.keyboard.press(key);
        await shapes(k);
      }
      await page.keyboard.press("Control+z");
      await shapes(1);
    },
  },
  ...[["a laptop", LAPTOP], ["a phone", PHONE]].map(([on, size]) => ({
    rule: "PAR-1",
    title: `Review starts with the first annotation and goes near enough to each to judge it, on ${on}`,
    size,
    async play(t) {
      const { page } = t;
      const at = [[4000, 3000], [30000, 20000], [50000, 35000]];
      for (const [x, y] of at) await t.run("objects.add", { rectangle: [x, y, 300, 200] });
      await t.run("objects.select", { ids: [] });
      await t.task("Review");
      await page.evaluate(() => window.patina.act("view.fit"));
      await t.still();
      const near = async (k) => {
        await page.getByText(`Annotation ${k + 1} of 3`).waitFor();
        const [x, y] = at[k];
        await t.until(`annotation ${k + 1} is in view and large enough`, async () => {
          const [[cx, cy, zoom], [x0, y0, x1, y1], canvas] = await page.evaluate(() => [window.patina.page().place.view, window.patina.page().parts.slide, document.querySelector("#patina").getBoundingClientRect().toJSON()]);
          const px = [canvas.x + (x0 + x1) / 2 + (x - cx) * zoom, canvas.y + (y0 + y1) / 2 + (y - cy) * zoom], w = 300 * zoom, h = 200 * zoom;
          // Its corners and its middle, with no card over them.
          const open = await page.evaluate((p) => p.every(([x, y]) => document.elementFromPoint(x, y)?.id === "patina"), [[0.02, 0.02], [0.98, 0.02], [0.5, 0.5], [0.02, 0.98], [0.98, 0.98]].map(([a, b]) => [px[0] + a * w, px[1] + b * h]));
          return w >= 100 && open;
        });
      };
      await t.button("Start with the first").click();
      await near(0);
      await t.still();
      await page.screenshot({ path: join(out, `review-step-${size.width}.png`) });
      await t.button("Next annotation").click();
      await near(1);
      await t.button("Previous annotation").click();
      await near(0);
      // With none selected, back goes to the last.
      await t.run("objects.select", { ids: [] });
      await t.button("Previous annotation").click();
      await near(2);
    },
  })),
  ...[["a laptop", LAPTOP], ["a phone", PHONE]].map(([on, size]) => ({
    rule: "WORD-3",
    title: `Review counts what was looked at, not what has a class, and says when a mark is locked, on ${on}`,
    size,
    async play(t) {
      const { page } = t;
      // As a dataset's own marks come: with a class, and locked.
      for (const [x, locked] of [[4000, true], [20000, true], [36000, false]]) {
        const { id } = await t.run("objects.add", { rectangle: [x, 9000, 4000, 3000], class: "Tumor" });
        if (locked) await t.run("objects.lock", { ids: [id] });
      }
      await t.run("objects.select", { ids: [] });
      await t.run("notes.start", { title: "Screen" });
      await t.run("notes.post", { kind: "observation", text: "Three marks" });
      await t.task("Review");
      const filled = () => page.locator(".review .steps i.yes").count();
      await page.getByText("0 of 3 looked at on this visit").waitFor();
      same(0, await filled(), "bars filled before anything was looked at");
      await page.getByText("No agent's findings to check").waitFor();
      await t.button("Start with the first").click();
      await page.getByText("1 of 3 looked at on this visit").waitFor();
      same(1, await filled(), "bars filled");
      await page.getByText("It is locked, so it can't be changed").waitFor();
      check(!(await page.getByText(/change it, then|Change its class on the right/).count()), "it asks to change what is locked");
      await page.screenshot({ path: join(out, `review-locked-${size.width}.png`) });
      await t.button("Next annotation").click();
      await t.button("Next annotation").click();
      await page.getByText("3 of 3 looked at on this visit").waitFor();
      await page.getByText(/change it, then|Change its class on the right/).waitFor();
    },
  })),
  ...[["a laptop", LAPTOP], ["a phone", PHONE]].map(([on, size]) => ({
    rule: "PAR-1",
    title: `picking an annotation in the list goes near enough to see it, and leaves the view alone when it is seen well, on ${on}`,
    size,
    async play(t) {
      const { page } = t;
      await t.run("objects.add", { rectangle: [30000, 20000, 300, 200], class: "Tumor" });
      await t.run("objects.add", { rectangle: [10000, 10000, 40000, 25000], class: "Stroma" });
      await t.run("objects.select", { ids: [] });
      await t.task("Annotate");
      // Not fitted: a fitted slide makes room for the card that opens.
      await page.evaluate((zoom) => window.patina.act("view.set", { center: [30000, 22500], zoom }), size === PHONE ? 0.007 : 0.012);
      await t.still();
      const view = () => page.evaluate(() => window.patina.page().place.view);
      const pick = (name) => page.getByRole("list", { name: "Annotations" }).getByRole("button", { name: new RegExp(`^${name}`) }).first().click();
      const before = await view();
      await pick("Stroma");
      await page.getByRole("region", { name: /^Selected/ }).waitFor();
      await page.waitForTimeout(600);
      const after = await view();
      check(Math.abs(after[2] / before[2] - 1) < 0.01, `the view zoomed from ${before} to ${after} for a mark that fills it`);
      if (size === PHONE && !(await page.getByRole("list", { name: "Annotations" }).isVisible())) await t.task("Annotate");
      await pick("Tumor");
      // All of it, with no card over it: its corners and its middle.
      const shows = (what, x, y, w, h, least) => t.until(what, async () => {
        const [[cx, cy, zoom], [x0, y0, x1, y1], canvas] = await page.evaluate(() => [window.patina.page().place.view, window.patina.page().parts.slide, document.querySelector("#patina").getBoundingClientRect().toJSON()]);
        const px = [canvas.x + (x0 + x1) / 2 + (x - cx) * zoom, canvas.y + (y0 + y1) / 2 + (y - cy) * zoom];
        const open = await page.evaluate((p) => p.every(([x, y]) => document.elementFromPoint(x, y)?.id === "patina"), [[0.02, 0.02], [0.98, 0.02], [0.5, 0.5], [0.02, 0.98], [0.98, 0.98]].map(([a, b]) => [px[0] + a * w * zoom, px[1] + b * h * zoom]));
        return w * zoom >= least && open;
      });
      await shows("the small one is large enough to judge, and in full view", 30000, 20000, 300, 200, 60);
      await page.screenshot({ path: join(out, `picked-${size.width}.png`) });
      // From so near, the big one's outline is out of sight.
      if (size === PHONE) await t.task("Annotate");
      await pick("Stroma");
      await shows("all of the big one is in view", 10000, 10000, 40000, 25000, 100);
    },
  })),
  ...[["a laptop", LAPTOP], ["a phone", PHONE]].map(([on, size]) => ({
    rule: "WORD-1",
    title: `a model's tiles are called tiles, not cells, on ${on}`,
    size,
    async play(t) {
      const { page } = t;
      await t.detections([0, 1, 2, 3].map((i) => square(20000 + i * 1024, 15000, 1024, "tile", i % 2 ? "Tumor" : "Stroma")));
      await t.task("Cells");
      await page.getByRole("list", { name: "Tiles by class" }).waitFor();
      await page.getByText("Imported tiles").first().waitFor();
      check(!(await page.getByText(/Imported cells|Distances between cells|cells picked/).count()), "it still speaks of cells");
      await page.screenshot({ path: join(out, `tiles-${size.width}.png`) });
      await t.task("Look");
      await page.getByText(/^Tiles\s*4$/).first().waitFor();
      // Nor in the card of an outline round them, where a share of tiles would
      // pass for a share of cells.
      await t.run("objects.add", { rectangle: [19000, 14000, 6200, 3200] });
      if (size === PHONE) await t.button("Close panel").click();
      await page.getByRole("region", { name: /^Selected/ }).getByText("4 tiles inside").waitFor();
    },
  })),
  {
    rule: "WORD-3",
    title: "cells without a class have the same colour in the list and on the slide",
    async play(t) {
      const { page } = t;
      await t.detections([square(30000, 20000, 400, "cell")]);
      await t.task("Cells");
      const dot = await page.getByRole("list", { name: "Cells by class" }).locator(".dot").first().evaluate((e) => getComputedStyle(e).borderTopColor.match(/\d+/g).map(Number));
      await t.button("Outline").click();
      await page.evaluate(() => window.patina.act("view.set", { center: [30200, 20200], zoom: 0.6 }));
      await t.still();
      // The outline is thin, so the nearest colour along a short line across it.
      const near = () => page.screenshot().then((png) => page.evaluate(async ([png, dot]) => {
        const bitmap = await createImageBitmap(await (await fetch(`data:image/png;base64,${png}`)).blob());
        const c = new OffscreenCanvas(bitmap.width, bitmap.height).getContext("2d");
        c.drawImage(bitmap, 0, 0);
        const p = window.patina.page(), [cx, cy, zoom] = p.place.view, [x0, y0, x1, y1] = p.parts.slide, canvas = document.querySelector("#patina").getBoundingClientRect();
        const x = canvas.x + (x0 + x1) / 2 + (30000 - cx) * zoom, y = canvas.y + (y0 + y1) / 2 + (20200 - cy) * zoom;
        const { data } = c.getImageData(Math.round(x) - 5, Math.round(y), 11, 1);
        return Math.min(...Array.from({ length: 11 }, (_, i) => Math.max(...dot.map((v, k) => Math.abs(v - data[4 * i + k])))));
      }, [png.toString("base64"), dot]));
      await t.until("the outline has the list's colour", async () => (await near()) < 30);
      await page.screenshot({ path: join(out, "unclassified.png") });
      await page.evaluate(() => window.patina.act("view.detections"));
      await t.still();
      check((await near()) >= 30, "that colour is there without the cells too, so this shows nothing");
    },
  },
  {
    rule: "WORD-3",
    title: "a slide queued for the patient information review says what the review is of",
    async play(t) {
      const { page } = t, { id, slides } = t.project;
      await api("POST", `/projects/${id}/tags/apply`, { slides: [slides.Multiplex], add: ["needs-review"] });
      await page.goto(`${page.url().split("#")[0]}#/projects/${id}`);
      await page.getByRole("link", { name: /Multiplex.*needs-review \(patient information\)/ }).waitFor();
      await page.getByRole("navigation", { name: "Datasets and tags" }).getByRole("button", { name: /^needs-review \(patient information\)/ }).waitFor();
      await page.getByLabel("Tick Multiplex").check();
      await page.getByRole("button", { name: "Tags", exact: true }).click();
      await page.getByRole("checkbox", { name: "needs-review (patient information)" }).waitFor();
      await page.screenshot({ path: join(out, "needs-review.png") });
    },
  },
  ...[["a laptop", LAPTOP], ["a phone", PHONE]].map(([on, size]) => ({
    rule: "WORD-3",
    title: `a model's scores over the slide say they are unreviewed in every task, on ${on}`,
    size,
    async play(t) {
      const { page } = t;
      const { place } = await page.evaluate(() => window.patina.page());
      const at = `/projects/${place.project}/slides/${place.slide}/predictions`;
      const tiles = [0, 1, 2, 3].map((i) => [20000 + i * 1024, 15000, 1024, 1024]);
      await api("PUT", `${at}/score`, { name: "Score", tiles, values: [0.1, 0.4, 0.6, 0.9] });
      await t.until("the scores are there", async () => page.evaluate(() => window.patina.page().slide.predictions.length === 1), 20000);
      // How much of the words' amber is on the canvas.
      const amber = async () => {
        await t.still();
        const png = (await page.screenshot()).toString("base64");
        return page.evaluate(async (png) => {
          const bitmap = await createImageBitmap(await (await fetch(`data:image/png;base64,${png}`)).blob());
          const c = new OffscreenCanvas(bitmap.width, bitmap.height).getContext("2d");
          c.drawImage(bitmap, 0, 0);
          const [x0, y0] = window.patina.page().parts.slide, pad = window.patinaShell.phone ? [0, 60] : [312, 64];
          const { data } = c.getImageData(x0 + pad[0], y0 + pad[1], 260, 90);
          let n = 0;
          for (let i = 0; i < data.length; i += 4) if (data[i] > 150 && data[i] - data[i + 2] > 80 && Math.abs(data[i + 1] / data[i] - 0.74) < 0.08) n++;
          return n;
        }, png);
      };
      for (const task of ["Look", "Annotate", "Cells", "Review"]) {
        await t.task(task);
        await page.getByText("Unreviewed model output is drawn on the slide: Score").waitFor({ state: "attached" });
        const n = await amber();
        await page.screenshot({ path: join(out, `unreviewed-${task}-${size.width}.png`) });
        check(n > 40, `${task}: ${n} points of amber words on the slide`);
      }
      await t.run("predictions.set", { id: "score", visible: false });
      const n = await amber();
      check(n < 10, `hidden, ${n} points of amber are left`);
    },
  })),
  {
    rule: "CTRL-5",
    title: "a line drawn to measure has no class, whatever the last outline was",
    async play(t) {
      const { page } = t;
      await t.run("tools.class", { class: "Tumor" });
      await t.run("tools.line");
      const box = await page.locator("#patina").boundingBox();
      await page.mouse.move(box.x + box.width * 0.45, box.y + box.height * 0.5);
      await page.mouse.down();
      await page.mouse.move(box.x + box.width * 0.6, box.y + box.height * 0.55, { steps: 6 });
      check(!(await page.locator(".stage-tip").innerText()).includes("Tumor"), "the tip says the line is labelled");
      await page.mouse.up();
      await t.until("the line is there", async () => (await t.look()).annotations === 1);
      const { features } = await t.run("objects.get", {});
      same([null, "LineString"], [features[0].properties.classification ?? null, features[0].geometry.type], "its class and shape");
      // The next outline still gets the class that is picked.
      await t.draw({ count: 2 });
      same("Tumor", (await t.run("objects.get", {})).features[1].properties.classification?.name, "the outline's class");
    },
  },
  ...[["a laptop", LAPTOP], ["a phone", PHONE]].map(([on, size]) => ({
    rule: "PAR-1",
    title: `points are counted one by one for each class while they are placed, on ${on}`,
    size,
    touch: size === PHONE,
    async play(t) {
      const { page } = t;
      await t.task("Annotate");
      await t.button("Points").click();
      const box = await page.locator("#patina").boundingBox();
      const place = async (k) => {
        const [x, y] = [box.x + box.width * (0.45 + 0.04 * (k % 5)), box.y + box.height * (0.42 + 0.06 * Math.floor(k / 5))];
        await (size === PHONE ? page.touchscreen.tap(x, y) : page.mouse.click(x, y));
        // Two quick presses are a double click.
        await page.waitForTimeout(350);
      };
      const now = size === PHONE ? page.getByRole("button", { name: /^Stop drawing/ }) : page.locator(".stage-tip");
      const says = (words) => t.until(`it says ${words}`, async () => (await now.innerText()).includes(words));
      await t.run("tools.class", { class: "Tumor" });
      for (let k = 0; k < 7; k++) await place(k);
      await says("Tumor 7");
      await t.run("tools.class", { class: "Immune cells" });
      await says("Tumor 7 · Immune cells 0");
      for (let k = 7; k < 11; k++) await place(k);
      await says("Tumor 7 · Immune cells 4");
      await page.screenshot({ path: join(out, `counting-${size.width}.png`) });
      await t.run("tools.move");
      await t.run("objects.select", { ids: [] });
      await t.task("Annotate");
      await page.getByRole("heading", { name: "Drawn so far 11 points" }).waitFor();
      await page.getByText("Points: Tumor 7 · Immune cells 4").waitFor();
    },
  })),
  ...[["a laptop", LAPTOP], ["a phone", PHONE]].map(([on, size]) => ({
    rule: "WORD-3",
    title: `a point set gives its number of points once drawing stops, and a tap on a dot counts nothing twice, on ${on}`,
    size,
    touch: size === PHONE,
    async play(t) {
      const { page } = t;
      // As the person left it: a view still fitted moves over as cards open.
      await page.evaluate(() => window.patina.act("view.set", { center: [20000, 15000], zoom: 0.03 }));
      await t.task("Annotate");
      await t.button("Points").click();
      const box = await page.locator("#patina").boundingBox();
      const place = async (k, wait = 350, off = 0) => {
        const [x, y] = [box.x + box.width * (0.42 + 0.06 * (k % 3)) + off, box.y + box.height * (0.36 + 0.06 * Math.floor(k / 3))];
        await (size === PHONE ? page.touchscreen.tap(x, y) : page.mouse.click(x, y));
        await page.waitForTimeout(wait);
      };
      const now = size === PHONE ? page.getByRole("button", { name: /^Stop drawing/ }) : page.locator(".stage-tip");
      const placed = () => page.evaluate(async () => (await window.patina.run("objects.get")).features.reduce((n, f) => n + (f.geometry.coordinates.length ?? 0), 0));
      for (let k = 0; k < 6; k++) await place(k, 120);
      await t.until("six are placed", async () => (await placed()) === 6);
      // The same cell once more, a little beside its middle.
      await place(1, 350, 2);
      await page.getByRole("status").filter({ hasText: "already" }).waitFor();
      same(6, await placed(), "points after a tap on a dot");
      await t.until("it says 6", async () => (await now.innerText()).includes("No class 6"));
      if (size === PHONE) await now.click();
      else await page.keyboard.press("Escape");
      const details = page.locator(".details .facts").first();
      await t.until("the panel says 6 points", async () => (await details.innerText()).startsWith("6 points"), 3000);
      await t.button("Undo").click();
      await t.until("the panel says 5 points", async () => (await details.innerText()).startsWith("5 points"), 3000);
      await t.button("Redo").click();
      await t.until("the panel says 6 points again", async () => (await details.innerText()).startsWith("6 points"), 3000);
    },
  })),
  ...[["a laptop", LAPTOP], ["a phone", PHONE]].map(([on, size]) => ({
    rule: "UNDO-1",
    title: `giving a counted set of points another class says so, with Undo, on ${on}`,
    size,
    async play(t) {
      const { page } = t;
      const points = [0, 1, 2, 3, 4, 5, 6, 7].map((k) => [20000 + 900 * k, 15000]);
      const { id } = await t.run("objects.add", { geometry: { type: "MultiPoint", coordinates: points }, class: "Tumor" });
      await t.run("objects.select", { ids: [id] });
      const classOf = async () => (await t.run("objects.get", { ids: [id] })).features[0].properties.classification?.name;
      // What the buttons change is said above them.
      await page.locator(".details").getByRole("heading", { name: "Class of these 8 points" }).waitFor();
      await page.locator(".details").getByRole("button", { name: "Immune cells" }).click();
      const said = page.getByRole("status").filter({ hasText: "8 points changed from Tumor to Immune cells" });
      await said.waitFor();
      same("Immune cells", await classOf(), "the class");
      await said.getByRole("button", { name: "Undo" }).click();
      await t.until("they are Tumor again", async () => (await classOf()) === "Tumor");
      await said.waitFor({ state: "detached" });
    },
  })),
  ...[["a laptop", LAPTOP], ["a phone", PHONE]].map(([on, size]) => ({
    rule: "VIEW-4",
    title: `one point of a set is moved and removed by itself, on ${on}`,
    size,
    touch: size === PHONE,
    async play(t) {
      const { page } = t;
      const points = [0, 1, 2, 3].map((k) => [20000 + 1500 * k, 14000]);
      const { id } = await t.run("objects.add", { geometry: { type: "MultiPoint", coordinates: points }, class: "Tumor" });
      await t.run("objects.select", { ids: [] });
      await page.evaluate(() => window.patina.act("view.set", { center: [22000, 16000], zoom: 0.04 }));
      await t.still();
      const now = async () => (await t.run("objects.get", { ids: [id] })).features[0]?.geometry.coordinates ?? [];
      const at = async ([x, y]) => {
        const box = await page.locator("#patina").boundingBox();
        const [cx, cy, z] = await page.evaluate(() => window.patina.page().place.view);
        return [box.x + box.width / 2 + (x - cx) * z, box.y + box.height / 2 + (y - cy) * z];
      };
      const press = async (p) => (size === PHONE ? page.touchscreen.tap(...(await at(p))) : page.mouse.click(...(await at(p))));
      await press(points[1]);
      await page.locator(".details").getByText("One of these points is picked.").waitFor();
      // Its card is there now: where the point is must be asked again.
      await t.still();
      const from = await at(points[1]), to = [from[0], from[1] - 60];
      if (size === PHONE) await t.finger(from, to, { ms: 500, hold: 100 });
      else {
        await page.mouse.move(...from);
        await page.mouse.down();
        await page.mouse.move(...to, { steps: 8 });
        await page.mouse.up();
      }
      await page.getByRole("status").filter({ hasText: "Moved 1 of 4 points" }).waitFor();
      const moved = await now();
      same([points[0], points[2], points[3]], [moved[0], moved[2], moved[3]], "the points that were not dragged");
      check(moved[1][1] < points[1][1] - 1000, `the point that was dragged is at ${moved[1]}`);
      // It is still the one picked, so it can be removed.
      if (size === PHONE) await t.button("Remove this point").click();
      else await page.keyboard.press("Delete");
      const said = page.getByRole("status").filter({ hasText: "Removed 1 of 4 points" });
      await said.waitFor();
      same([points[0], points[2], points[3]], await now(), "what is left");
      if (size !== PHONE) {
        // Pressed twice, it doesn't take the rest.
        await page.keyboard.press("Delete");
        await page.getByRole("status").filter({ hasText: "One point was removed" }).waitFor();
        same(3, (await now()).length, "points after a second Delete");
      }
      await page.screenshot({ path: join(out, `one-point-${size.width}.png`) });
      await said.getByRole("button", { name: "Undo" }).click();
      await t.until("the point is back", async () => (await now()).length === 4);
      // With no point picked it is the whole set, and that is said.
      await page.locator(".details").getByRole("button", { name: "Delete Tumor" }).click();
      await page.getByRole("status").filter({ hasText: "Deleted 4 points" }).getByRole("button", { name: "Undo" }).click();
      await t.until("the set is back", async () => (await now()).length === 4);
    },
  })),
  ...[["a phone", PHONE], ["a small phone", LITTLE]].map(([on, size]) => ({
    rule: "CTRL-4",
    title: `a message with Undo is clear of the tray and its class buttons, however tall the tray is, on ${on}`,
    size,
    touch: true,
    async play(t) {
      const { page } = t;
      const points = [0, 1, 2].map((k) => [20000 + 900 * k, 15000]);
      const { id } = await t.run("objects.add", { geometry: { type: "MultiPoint", coordinates: points }, class: "Tumor" });
      await t.run("objects.select", { ids: [id] });
      const tray = page.locator(".sheet"), said = page.getByRole("status").filter({ hasText: "3 points changed" });
      const clear = async (when) => {
        await said.waitFor();
        await t.until(`the message is clear of the tray ${when}`, async () => {
          const [m, s] = [await said.boundingBox(), await tray.boundingBox()];
          return m.y >= 0 && m.y + m.height <= s.y;
        }, 3000);
      };
      await tray.getByRole("button", { name: "Immune cells" }).tap();
      await clear("as it comes");
      await page.screenshot({ path: join(out, `message-over-tray-${size.width}.png`) });
      const bar = await t.button("Close panel").boundingBox(), x = bar.x + bar.width / 2, y = bar.y + 14;
      await t.finger([x, y], [x, y - 80], { ms: 400, hold: 200 });
      await clear("made taller");
    },
  })),
  ...[["one point of a set", "point"], ["an outline", "outline"]].map(([what, kind]) => ({
    rule: "VIEW-4",
    title: `${what} tapped low on a phone stays in sight, and stays selected with its tray put away, to be dragged`,
    size: PHONE,
    touch: true,
    async play(t) {
      const { page } = t;
      const points = [0, 1, 2, 3].map((k) => [20000 + 1500 * k, 14000]);
      const box = [20000, 14000, 4000, 3000];
      const { id } = await t.run("objects.add", kind === "point" ? { geometry: { type: "MultiPoint", coordinates: points }, class: "Tumor" } : { rectangle: box, class: "Tumor" });
      await t.run("objects.select", { ids: [] });
      const now = async () => (await t.run("objects.get", { ids: [id] })).features[0].geometry.coordinates;
      const at = async ([x, y]) => {
        const c = await page.locator("#patina").boundingBox();
        const [cx, cy, z] = await page.evaluate(() => window.patina.page().place.view);
        return [c.x + c.width / 2 + (x - cx) * z, c.y + c.height / 2 + (y - cy) * z];
      };
      // The spot of it that is tapped, and dragged by: an outline's line.
      const spot = kind === "point" ? points[1] : [22000, 14000];
      const low = async () => {
        await page.evaluate(() => window.patina.act("view.set", { center: [22000, 8500], zoom: 0.04 }));
        await t.still();
        check((await at(spot))[1] > PHONE.height * 0.6, "it isn't low on the screen");
        await page.touchscreen.tap(...(await at(spot)));
      };
      const drag = async (by) => {
        const [before, from] = [await now(), await at(spot)];
        await t.finger(from, [from[0], from[1] - by], { ms: 500, hold: 100 });
        await t.until("it was moved", async () => JSON.stringify(await now()) !== JSON.stringify(before), 4000);
        await page.evaluate(() => window.patina.act("edit.undo"));
        await t.until("it is back", async () => JSON.stringify(await now()) === JSON.stringify(before));
      };
      const tray = page.locator(".sheet");
      await low();
      await tray.waitFor();
      await t.until("what was tapped is above the tray", async () => (await at(spot))[1] < (await tray.boundingBox()).y - 20, 4000);
      await t.still();
      await page.screenshot({ path: join(out, `tapped-low-${kind}.png`) });
      await drag(60);
      // With the tray put away it is still in hand.
      await t.button("Close panel").tap();
      await tray.waitFor({ state: "detached" });
      same([id], await page.evaluate(() => window.patina.page().slide.selected), "what is selected");
      await t.still();
      await page.screenshot({ path: join(out, `tray-away-${kind}.png`) });
      await drag(60);
      await tray.waitFor({ state: "detached" });
      await page.getByRole("button", { name: "Details of Tumor" }).tap();
      await tray.waitFor();
      await t.button("Close panel").tap();
      await page.getByRole("button", { name: "Deselect Tumor" }).tap();
      await t.until("nothing is selected", async () => !(await page.evaluate(() => window.patina.page().slide.selected)).length);
    },
  })),
  ...[["a laptop", LAPTOP], ["a phone", PHONE]].map(([on, size]) => ({
    rule: "VIEW-3",
    title: `the first corner of an outline shows at once, on ${on}`,
    size,
    touch: size === PHONE,
    async play(t) {
      const { page } = t;
      await t.task("Annotate");
      await t.button("Polygon").click();
      const box = await page.locator("#patina").boundingBox();
      const [x, y] = [Math.round(box.x + box.width * 0.5), Math.round(box.y + box.height * 0.4)];
      await t.still();
      const clip = { x: x - 8, y: y - 8, width: 16, height: 16 };
      // How many pixels around the corner are another colour than before.
      const changed = (a, b) => page.evaluate(async (pngs) => {
        const [a, b] = await Promise.all(pngs.map(async (png) => {
          const bitmap = await createImageBitmap(await (await fetch(`data:image/png;base64,${png}`)).blob());
          const c = new OffscreenCanvas(bitmap.width, bitmap.height).getContext("2d");
          c.drawImage(bitmap, 0, 0);
          return c.getImageData(0, 0, bitmap.width, bitmap.height).data;
        }));
        let n = 0;
        for (let i = 0; i < a.length; i += 4) n += Math.max(...[0, 1, 2].map((k) => Math.abs(a[i + k] - b[i + k]))) > 40;
        return n;
      }, [a.toString("base64"), b.toString("base64")]);
      const before = await page.screenshot({ clip });
      await (size === PHONE ? page.touchscreen.tap(x, y) : page.mouse.click(x, y));
      await t.until("the corner counts", async () => (await page.evaluate(() => window.patina.page().slide.corners)) === 1);
      // A mouse draws a line from it: only what is at the corner matters.
      if (size !== PHONE) await page.mouse.move(x + 200, y);
      await t.until("something shows at the first corner", async () => (await changed(before, await page.screenshot({ clip }))) >= 40, 4000);
      await page.screenshot({ path: join(out, `first-corner-${size.width}.png`) });
    },
  })),
  {
    rule: "MENU-4",
    title: "the buttons that find cells say on the screen that a stain comes first, on a phone",
    size: PHONE,
    touch: true,
    slide: "H&E of a kind nobody said",
    also: ["H&E of a kind nobody said"],
    async play(t) {
      const { page } = t;
      await t.task("Cells");
      const stain = page.getByRole("combobox", { name: "Stain" }), whole = t.button("Whole slide"), why = page.getByText("Choose the stain first");
      await stain.waitFor();
      check(await whole.isDisabled(), "Whole slide can be pressed without a stain");
      await why.waitFor({ timeout: 3000 });
      await why.scrollIntoViewIfNeeded();
      await page.screenshot({ path: join(out, "stain-first-phone.png") });
      await stain.selectOption("H&E");
      await why.waitFor({ state: "detached" });
      check(await whole.isEnabled(), "Whole slide is still off");
    },
  },
  // #1110: without its Undo, a tap meant for that landed on the slide.
  {
    rule: "MSG-1",
    title: "a message about a change goes with the next change, on a phone",
    size: PHONE,
    touch: true,
    async play(t) {
      const { page } = t;
      const box = await page.locator("#patina").boundingBox();
      await t.task("Annotate");
      await t.button("Polygon").click();
      for (const [x, y] of [[0.42, 0.3], [0.56, 0.3], [0.56, 0.42]]) {
        await page.touchscreen.tap(box.x + box.width * x, box.y + box.height * y);
        await page.waitForTimeout(350);
      }
      await page.locator(".dock").getByRole("button").click();
      const kept = page.getByRole("status").filter({ hasText: "Kept the polygon" });
      await kept.getByRole("button", { name: "Undo" }).waitFor();
      await page.evaluate(() => window.patina.act("objects.set-class", { class: "Tumor" }));
      // It would stay for ten seconds.
      await kept.waitFor({ state: "detached", timeout: 2500 });
    },
  },
  ...[["a laptop", LAPTOP], ["a phone", PHONE]].map(([on, size]) => ({
    rule: "VIEW-3",
    title: `an outline that is stopped before it is closed is kept, and the hint says how to finish it, on ${on}`,
    size,
    touch: size === PHONE,
    async play(t) {
      const { page } = t;
      const box = await page.locator("#patina").boundingBox();
      const corner = async (x, y) => {
        await (size === PHONE ? page.touchscreen.tap(box.x + box.width * x, box.y + box.height * y) : page.mouse.click(box.x + box.width * x, box.y + box.height * y));
        await page.waitForTimeout(350);
      };
      // A phone hides the tasks while something is drawn, which `t.look` reads.
      const shapes = () => page.evaluate(() => window.patina.page().slide.annotations);
      const hint = size === PHONE ? page.locator(".dock") : page.locator(".stage-tip");
      const outline = async () => {
        await t.task("Annotate");
        await t.button("Polygon").click();
        for (const [x, y] of [[0.42, 0.3], [0.56, 0.3], [0.56, 0.42]]) await corner(x, y);
        await t.until("the hint says how to finish", async () => (size === PHONE ? /^Finish: Polygon/ : /click the first corner, double-click or press Enter/).test(await hint.innerText()));
      };
      const stops = size === PHONE ? [["Finish", () => hint.getByRole("button").click()]] : [["Esc", () => page.keyboard.press("Escape")], ["Move", () => t.button("Move").click()]];
      let n = 0;
      for (const [by, stop] of stops) {
        await outline();
        if (!n) await page.screenshot({ path: join(out, `outline-hint-${size.width}.png`) });
        await stop();
        n++;
        await t.until(`the outline is kept after ${by}`, async () => (await shapes()) === n);
        await page.getByRole("status").filter({ hasText: "Kept the polygon" }).getByRole("button", { name: "Undo" }).waitFor();
        await page.evaluate(() => window.patina.act("tools.move"));
        await t.run("objects.select", { ids: [] });
      }
      await page.getByRole("status").filter({ hasText: "Kept the polygon" }).getByRole("button", { name: "Undo" }).click();
      await t.until("and Undo drops it", async () => (await shapes()) === n - 1);
    },
  })),
  ...[["a laptop", LAPTOP], ["a phone", PHONE]].map(([on, size]) => ({
    rule: "UNDO-1",
    title: `Undo while a polygon is drawn takes back its last corner and no finished shape, on ${on}`,
    size,
    touch: size === PHONE,
    async play(t) {
      const { page } = t;
      const shapes = () => page.evaluate(() => window.patina.page().slide.annotations);
      await page.evaluate(() => window.patina.act("objects.add", { rectangle: [26000, 20000, 3000, 3000], class: "Tumor" }));
      await t.until("there is a finished shape", async () => (await shapes()) === 1);
      await page.evaluate(() => window.patina.act("objects.select", { ids: [] }));
      const box = await page.locator("#patina").boundingBox();
      await t.task("Annotate");
      await t.button("Polygon").click();
      for (const [x, y] of [[0.42, 0.24], [0.56, 0.24], [0.56, 0.36], [0.44, 0.36]]) {
        await (size === PHONE ? page.touchscreen.tap(box.x + box.width * x, box.y + box.height * y) : page.mouse.click(box.x + box.width * x, box.y + box.height * y));
        await page.waitForTimeout(350);
      }
      const undo = t.button("Undo"), corners = () => page.evaluate(() => window.patina.page().slide.corners);
      await t.until("Undo names the corner", async () => (await undo.getAttribute("title")) === "Undo last corner");
      await undo.click();
      await t.until("three corners are left", async () => (await corners()) === 3);
      same(1, (await shapes()), "finished shapes after Undo");
      await t.button("Redo").click();
      await t.until("the corner is back", async () => (await corners()) === 4);
      await page.locator("#patina").focus();
      await page.keyboard.press("Control+z");
      await t.until("the keys do the same", async () => (await corners()) === 3);
      for (let k = 0; k < 3; k++) await undo.click();
      await t.until("the outline is gone", async () => (await corners()) === null);
      same(1, (await shapes()), "finished shapes after the last corner");
      await t.until("then Undo is about the shape again", async () => /^Undo Add/.test(await undo.getAttribute("title")));
    },
  })),
  ...[["a laptop", LAPTOP], ["a phone", PHONE]].map(([on, size]) => ({
    rule: "MSG-1",
    title: `finding cells again says how many cells with a class it replaced, with Undo, on ${on}`,
    size,
    wholeSlide: true,
    async play(t) {
      const { page } = t;
      const find = async () => {
        const { cells_rev } = await page.evaluate(() => window.patina.page().slide);
        await t.run("analysis.detect", { detector: "nuclei-threshold", rect: [20000, 15000, 1500, 1000] });
        await t.until("the cells are there", () => page.evaluate((rev) => { const s = window.patina.page().slide; return s.detections > 0 && s.cells_rev !== rev; }, cells_rev), 60000);
      };
      const said = page.getByRole("status").filter({ hasText: /^Finding cells replaced/ });
      const classed = async () => Object.entries((await t.run("detections.summary")).classes).filter(([name]) => name && name !== "Unclassified").reduce((n, [, c]) => n + (c.count ?? c), 0);
      await find();
      // Nothing was lost: nothing to say.
      await find();
      check(!(await said.count()), "it says that classes went where there were none");
      await t.run("detections.classify", { measurement: "Nucleus: Area µm^2", threshold: 40, above: "Large", below: "Small" });
      await t.until("the cells have classes", async () => (await classed()) > 0);
      const had = await classed();
      await find();
      await t.until(`it says ${had} cells`, async () => (await said.innerText()).includes(`replaced ${had} cells that had classes`), 5000);
      await page.screenshot({ path: join(out, `classes-replaced-${size.width}.png`) });
      await said.getByRole("button", { name: "Undo" }).click();
      await t.until("the classes are back", async () => (await classed()) === had);
    },
  })),
  ...[["a laptop", LAPTOP], ["a phone", PHONE]].map(([on, size]) => ({
    rule: "MSG-1",
    title: `classifying by a measurement says how many cells had a class of their own, with Undo, on ${on}`,
    size,
    async play(t) {
      const { page } = t;
      // As a pathologist's own classes come, from a file.
      const cell = (k, name) => ({
        type: "Feature",
        geometry: { type: "Polygon", coordinates: [[[20000 + 40 * k, 15000], [20010 + k + 40 * k, 15000], [20010 + k + 40 * k, 15010], [20000 + 40 * k, 15010], [20000 + 40 * k, 15000]]] },
        properties: { objectType: "detection", classification: { name }, measurements: { Size: 10 + k } },
      });
      await t.detections([0, 1, 2, 3, 4].map((k) => cell(k, k < 3 ? "Tumor" : "Lymphocyte")));
      const classes = async () => Object.keys((await t.run("detections.summary")).classes).sort();
      await t.task("Cells");
      await page.getByText("Classify by one measurement").click({ timeout: 15000 });
      const classify = async (threshold) => {
        await page.getByLabel("Measurement").selectOption("Size");
        await page.getByLabel("Threshold value").fill(String(threshold));
        await t.button("Classify cells").click();
        await t.until("they have the new classes", async () => (await classes()).join() === "High,Low");
      };
      const said = page.getByRole("status").filter({ hasText: /^Classifying replaced/ });
      await classify(12);
      await t.until("it says 5 cells", async () => (await said.innerText()).includes("replaced the classes that 5 cells had"), 5000);
      await page.screenshot({ path: join(out, `classify-replaced-${size.width}.png`) });
      await said.getByRole("button", { name: "Undo" }).click();
      await t.until("the classes are back", async () => (await classes()).join() === "Lymphocyte,Tumor");
      // Another cut-off for the same measurement loses nobody's work.
      await classify(12);
      await said.waitFor();
      await said.waitFor({ state: "detached", timeout: 20000 });
      await classify(13);
      await page.waitForTimeout(500);
      check(!(await said.count()), "moving the threshold is said as if classes were lost");
    },
  })),
  ...[["a laptop", LAPTOP], ["a phone", PHONE]].map(([on, size]) => ({
    rule: "WORD-3",
    title: `the area of an outline that runs past the slide's edge is that of the part on the slide, on ${on}`,
    size,
    async play(t) {
      const { page } = t;
      const facts = page.locator(".details .facts").first();
      const past = page.getByText("It runs past the slide's edge. The area is that of the part on the slide.");
      const add = (x) => t.run("objects.add", { geometry: { type: "Polygon", coordinates: [[[x, 1000], [x + 1000, 1000], [x + 1000, 2000], [x, 2000], [x, 1000]]] } });
      const open = async (id) => {
        await t.run("objects.select", { ids: [id] });
        await facts.waitFor();
        return (await facts.innerText()).split(" · ")[0];
      };
      const whole = await open((await add(1000)).id);
      check(!(await past.count()), "it is said of an outline on the slide");
      const { id } = await add(-800);
      const part = await open(id);
      await past.waitFor();
      await page.screenshot({ path: join(out, `past-the-edge-${size.width}.png`) });
      const n = (s) => Number(s.replace(/[^0-9.]/g, "")) * (/mm²/.test(s) ? 1e6 : 1);
      check(Math.abs(n(part) / n(whole) - 0.2) < 0.01, `a fifth of ${whole} is ${part}`);
    },
  })),
  ...[["a laptop", LAPTOP], ["a phone", PHONE]].map(([on, size]) => ({
    rule: "PANE-4",
    title: `a linked slide that ends before the other's position says so, on ${on}`,
    size,
    slide: "Large",
    also: ["Large"],
    async play(t) {
      const { page } = t;
      await t.run("project.update-slide", { slide: String(t.project.slides.Large), pixel_size: 20 });
      await t.reload();
      await t.compare();
      await t.button("Linked").click();
      const ran = async () => (await t.run("compare.state")).panes.map((p) => p.ran_out);
      // As the person: an agent's own view leaves theirs where it is.
      const go = (at) => page.evaluate((center_px) => window.patina.act("compare.view", { pane: 0, center_px, zoom: 1 }), at);
      await go([400, 400]);
      await t.until("both show the place", async () => (await ran()).join() === "false,false");
      await go([3000, 3000]);
      await t.until("the smaller one has nothing there", async () => (await ran()).join() === "false,true");
      await t.still();
      await page.screenshot({ path: join(out, `ran-out-${size.width}.png`) });
      await t.button("Unlinked").click();
      await t.until("on its own it claims nothing", async () => (await ran()).join() === "false,false");
    },
  })),
  ...[["a laptop", LAPTOP], ["a phone", PHONE]].map(([on, size]) => ({
    rule: "WORD-3",
    title: `a chart's values can be read to their end, on ${on}`,
    size,
    async play(t) {
      const { page } = t, { id, slides } = t.project;
      const said = ["Spindle cell melanoma, NOS", "Spindle cell melanoma, type B", "Epithelioid cell melanoma"];
      for (const [i, name] of ["H&E", "Multiplex", "Damaged"].entries())
        await api("POST", `/projects/${id}/metadata/set`, { slides: [slides[name]], source: "user", pairs: [["Case", `P${i}`]] });
      await api("POST", `/projects/${id}/patient-data/import`, { name: "Diagnoses", text: `Case\tDiagnosis\n${said.map((d, i) => `P${i}\t${d}`).join("\n")}\n`, patient: "Case", columns: [{ source: "Diagnosis", field: "diagnosis" }] });
      await page.goto(`${origin}/app/#/projects/${id}/summary`);
      const chart = page.getByRole("region", { name: "Diagnosis" });
      const names = chart.locator(".bar .l");
      await names.first().waitFor();
      await page.screenshot({ path: join(out, `chart-values-${size.width}.png`) });
      for (const d of said) check((await names.allInnerTexts()).includes(d), `${d} is there`);
      const cut = await names.evaluateAll((all) => all.filter((e) => e.scrollWidth > e.clientWidth || e.scrollHeight > e.clientHeight).map((e) => e.textContent));
      same([], cut, "values cut short");
      check(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), "the page is no wider than the window");
    },
  })),
  {
    rule: "WORD-3",
    title: "published patient data names each field once, and counts fields",
    async play(t) {
      const { page } = t, { id, slides } = t.project;
      await api("POST", `/projects/${id}/metadata/set`, { slides: [slides["H&E"]], source: "user", pairs: [["Case", "P1"]] });
      await api("POST", `/projects/${id}/patient-data/import`, { name: "Site", text: "Case\tSite\nP1\tSkin\n", patient: "Case", columns: [{ source: "Site", field: "site" }] });
      const column = (source, field, label) => ({ source, field, label, detail: "", fits: 3, missing: 0, unfit: 0, unfit_values: [] });
      const columns = [column("a", "stage", "Stage group"), column("b", "stage", "Stage group"), column("c", "age", "Age"), column("d", "survival-days", "Survival or follow-up time"), column("e", "survival-days", "Survival or follow-up time")];
      await page.route("**/patient-data/published", (r) => r.fulfill({ json: { tables: [{ table: "x", name: "A study's patients", licence: "CC-BY-4.0", plan: { matched: 3, without_row: [], columns } }] } }));
      await page.goto(`${origin}/app/#/projects/${id}/summary`);
      await page.getByRole("button", { name: "Patient data…" }).click();
      await page.getByRole("button", { name: "Add published data…" }).click();
      await page.getByText("3 fields can be compared with other studies: Stage group, Age, Survival or follow-up time.").waitFor();
    },
  },
  {
    rule: "VIEW-1",
    title: "two clicks at one place on a slide just opened land on one place of the slide",
    async play(t) {
      const { page } = t;
      await t.task("Annotate");
      await t.button("Points").click();
      const box = await page.locator("#patina").boundingBox();
      const view = () => page.evaluate(() => window.patina.page().place.view);
      const before = await view();
      await page.mouse.click(box.x + box.width * 0.55, box.y + box.height * 0.45);
      await page.locator(".card.right").waitFor();
      await page.waitForTimeout(500);
      await t.still();
      same(before, await view(), "the view");
      // And it is fitted again when that is asked for.
      await page.locator("#patina").focus();
      await page.keyboard.press("0");
      await t.until("Fit still fits it beside the cards", async () => (await view())[0] !== before[0]);
    },
  },
  {
    rule: "WORD-3",
    title: "In view says whether it looks under the overview map",
    slide: "Multiplex",
    async play(t) {
      const { page } = t;
      let region = null;
      await page.route(/\/analysis$/, (r) => {
        if (r.request().method() !== "POST") return r.continue();
        region = r.request().postDataJSON().region.bounds;
        return r.fulfill({ contentType: "application/json", body: JSON.stringify({ id: "j1", kind: "detect", state: "cancelled", user: "me", label: "Cell detection", created: "2026-01-01T00:00:00Z" }) });
      });
      await t.task("Cells");
      await page.evaluate(() => window.patina.act("view.set", { center: [20000, 15000], zoom: 0.4 }));
      await t.still();
      const says = async () => /overview map/.test(await page.getByText(/^In view leaves out what the panels cover/).innerText());
      const under = async () => {
        region = null;
        await t.button("In view").click();
        await t.until("a run is asked for", async () => region);
        return page.evaluate(([, , right, bottom]) => {
          const [cx, cy, z] = window.patina.page().place.view, c = document.querySelector("#patina").getBoundingClientRect(), m = document.querySelector(".overview")?.getBoundingClientRect();
          return !!m && c.left + c.width / 2 + (right - cx) * z > m.left && c.top + c.height / 2 + (bottom - cy) * z > m.top;
        }, region);
      };
      await page.locator(".overview").waitFor();
      same(await under(), await says(), "it looks under the map, and says so");
      await t.button("Overview map").click();
      await page.locator(".overview").waitFor({ state: "detached" });
      same(await under(), await says(), "without the map, it looks under it, and says so");
    },
  },
  ...[["a laptop", LAPTOP], ["a phone", PHONE]].map(([on, size]) => ({
    rule: "WORD-1",
    title: `an outline without a class has one colour in the list and on the slide, and no class has it, on ${on}`,
    size,
    async play(t) {
      const { page } = t;
      // Cells without a class have a colour of their own.
      await t.detections([square(20000, 20000, 400, "cell")]);
      const { id } = await t.run("objects.add", { ellipse: [28000, 18000, 4000, 4000] });
      await t.run("objects.select", { ids: [] });
      await page.evaluate(() => window.patina.act("view.set", { center: [30000, 22000], zoom: 0.05 }));
      await t.task("Annotate");
      const dot = await page.getByRole("list", { name: "Annotations" }).locator(".dot").first().evaluate((e) => getComputedStyle(e).backgroundColor.match(/\d+/g).map(Number));
      const classes = await t.run("objects.classes");
      check(!(classes.classes ?? classes).some((c) => String(c.color) === String(dot)), `a class has the colour ${dot} too`);
      if (size === PHONE) await page.getByRole("button", { name: "Close panel" }).click();
      await t.still();
      const near = () => page.screenshot().then((png) => page.evaluate(async ([png, dot]) => {
        const bitmap = await createImageBitmap(await (await fetch(`data:image/png;base64,${png}`)).blob());
        const c = new OffscreenCanvas(bitmap.width, bitmap.height).getContext("2d");
        c.drawImage(bitmap, 0, 0);
        const p = window.patina.page(), [cx, cy, zoom] = p.place.view, [x0, y0, x1, y1] = p.parts.slide, canvas = document.querySelector("#patina").getBoundingClientRect();
        const x = canvas.x + (x0 + x1) / 2 + (30000 - cx) * zoom, y = canvas.y + (y0 + y1) / 2 + (18000 - cy) * zoom;
        const { data } = c.getImageData(Math.round(x), Math.round(y) - 5, 1, 11);
        return Math.min(...Array.from({ length: 11 }, (_, i) => Math.max(...dot.map((v, k) => Math.abs(v - data[4 * i + k])))));
      }, [png.toString("base64"), dot]));
      await t.until("the outline has the list's colour", async () => (await near()) < 40);
      await page.screenshot({ path: join(out, `no-class-${size.width}.png`) });
      await t.run("edit.delete", { ids: [id] });
      await t.still();
      check((await near()) >= 40, "that colour is there without the outline too, so this shows nothing");
    },
  })),
  {
    rule: "VIEW-2",
    title: "a note written straight after bringing something to the middle has it inside its box, on a phone",
    size: PHONE,
    async play(t) {
      const { page } = t;
      const duct = [22000, 16000];
      await page.evaluate((center) => window.patina.act("view.set", { center, zoom: 0.1 }), duct);
      await t.still();
      const write = async (text) => {
        await page.getByRole("textbox", { name: "Write a note", exact: true }).fill(text);
        await t.button("Add note").click();
        let note;
        await t.until("the note is kept", async () => (note = (await t.run("notes.list", {})).notes.find((n) => n.text === text)));
        return note.anchor.rect;
      };
      await t.task("Review");
      await t.still();
      const [x0, y0, x1, y1] = await write("Look at this duct");
      const room = 800;
      check(x0 < duct[0] - room && x1 > duct[0] + room && y0 < duct[1] - room && y1 > duct[1] + room, `the box is ${[x0, y0, x1, y1].map(Math.round)}, and the duct was at ${duct}`);
      // Once the slide is moved under the open tray, it is about what is in view there.
      await page.evaluate(() => window.patina.act("view.set", { center: [30000, 22000], zoom: 0.1 }));
      await t.still();
      const seen = await page.evaluate(() => window.patina.page().slide.in_view);
      const box = await write("And this one");
      check(box.every((v, i) => Math.abs(v - seen[i]) < 2), `after moving it is about ${box}, with ${seen} in view`);
    },
  },
  {
    rule: "CTRL-1",
    title: "a shape whose drag ends over the overview map ends there, and the view stays",
    async play(t) {
      const { page } = t;
      await page.evaluate(() => window.patina.act("view.set", { center: [26000, 19500], zoom: 0.4 }));
      await t.still();
      const map = await page.locator(".overview").boundingBox();
      await t.task("Annotate");
      await t.button("Rectangle").click();
      await t.still();
      const [[cx, cy, z], part] = await page.evaluate(() => [window.patina.page().place.view, window.patina.page().parts.slide]);
      const box = await page.locator("#patina").boundingBox();
      const at = (x, y) => [cx + (x - box.x - (part[0] + part[2]) / 2) / z, cy + (y - box.y - (part[1] + part[3]) / 2) / z];
      const from = [700, 400], to = [map.x + map.width / 2, map.y + map.height / 2];
      await page.mouse.move(...from);
      await page.mouse.down();
      await page.mouse.move(...to, { steps: 12 });
      await page.mouse.up();
      await t.until("it is drawn", async () => (await t.look()).annotations === 1);
      same([cx, cy, z], await page.evaluate(() => window.patina.page().place.view), "the view");
      const ring = (await t.run("objects.get")).features[0].geometry.coordinates[0];
      const [x, y] = [0, 1].map((i) => Math.max(...ring.map((p) => p[i])));
      const [ex, ey] = at(...to);
      check(Math.abs(x - ex) * z < 3 && Math.abs(y - ey) * z < 3, `it ends at ${[x, y]}, and the pointer was at ${[ex, ey]}`);
      // Its own drag still moves the view, also past its edge.
      await page.mouse.move(...to);
      await page.mouse.down();
      await page.mouse.move(map.x + 5, map.y + 5, { steps: 4 });
      await page.mouse.up();
      await t.until("the map moves the view", async () => (await page.evaluate(() => window.patina.page().place.view[0])) < cx / 2);
      same(1, (await t.look()).annotations, "shapes after a drag on the map");
    },
  },
  ...[["a laptop", LAPTOP], ["a phone", PHONE]].map(([on, size]) => ({
    rule: "WORD-3",
    title: `an outline's shares say what the classes were made from, on ${on}`,
    size,
    wholeSlide: true,
    async play(t) {
      const { page } = t;
      await t.run("analysis.detect", { detector: "nuclei-threshold", rect: [20000, 15000, 1500, 1000] });
      await t.until("there are cells", () => page.evaluate(() => window.patina.page().slide.detections > 0), 60000);
      await t.task("Cells");
      await page.getByText("Classify by one measurement").click({ timeout: 15000 });
      const high = page.getByLabel("At or above"), low = page.getByLabel("Below", { exact: true });
      const names = async () => [await high.inputValue(), await low.inputValue()];
      // A shape is not positive for anything. A stain can be.
      await page.getByLabel("Measurement").selectOption("Nucleus: Area µm^2");
      same(["High", "Low"], await names(), "the names for an area");
      await t.run("multiplex.measure", { compartments: ["nucleus"], stats: ["mean"] });
      await t.until("the stains are measured", () => page.getByLabel("Measurement").locator("option").evaluateAll((all) => all.some((o) => / mean$/.test(o.value))), 30000);
      const stain = await page.getByLabel("Measurement").locator("option").evaluateAll((all) => all.map((o) => o.value).find((v) => / mean$/.test(v)));
      await page.getByLabel("Measurement").selectOption(stain);
      same(["Positive", "Negative"], await names(), `the names for ${stain}`);
      // What someone wrote stays.
      await high.click();
      await page.keyboard.type("Large");
      await page.getByLabel("Measurement").selectOption("Nucleus: Area µm^2");
      same(["Large", "Low"], await names(), "the names after writing one");
      await page.getByLabel("Threshold value").fill("40");
      await t.button("Classify cells").click();
      const { id } = await t.run("objects.add", { rectangle: [20000, 15000, 1500, 1000] });
      if (size === PHONE) await page.getByRole("button", { name: "Close panel" }).click();
      await t.run("objects.select", { ids: [id] });
      await page.locator(".details").getByText("Large: Nucleus: Area µm² at or above 40. Low: below it.").waitFor();
      await page.screenshot({ path: join(out, `share-of-${size.width}.png`) });
    },
  })),
  ...[["a laptop", LAPTOP], ["a phone", PHONE]].map(([on, size]) => ({
    rule: "WORD-3",
    title: `the edge of where cells were looked for is on the slide, and the panel says what it is, on ${on}`,
    size,
    wholeSlide: true,
    async play(t) {
      const { page } = t;
      const edged = () => page.evaluate(() => window.patina.page().slide.searched_edge);
      check(!(await edged()), "an edge before any cells were looked for");
      await t.run("analysis.detect", { detector: "nuclei-threshold", rect: [20000, 15000, 1500, 1000] });
      await t.until("there are cells", () => page.evaluate(() => window.patina.page().slide.detections > 0), 60000);
      await t.until("the edge is drawn", edged);
      await t.task("Cells");
      await page.getByText("Cells were looked for only inside the dashed line.").waitFor();
      if (size === PHONE) await page.getByRole("button", { name: "Close panel" }).click();
      await page.evaluate(() => window.patina.act("view.set", { center: [20750, 15500], zoom: 0.15 }));
      await t.still();
      await page.screenshot({ path: join(out, `searched-edge-${size.width}.png`) });
      // Everything searched: there is no edge to show.
      const [w, h] = await page.evaluate(() => window.patina.page().slide.size);
      check(w > 21500 && h > 16000, "the slide is larger than what was searched");
      await page.evaluate(() => window.patina.act("view.detections"));
      await t.until("it goes with the cells", async () => !(await edged()));
    },
  })),
  ...[["a laptop", LAPTOP], ["a phone", PHONE]].map(([on, size]) => ({
    rule: "CTRL-1",
    title: `ticking a slide moves no slide, on ${on}`,
    size,
    also: ["CRC-0006", "CRC-0007", "CRC-0008", "CRC-0009"],
    async play(t) {
      const { page } = t;
      await page.goto(`${page.url().split("#")[0]}#/projects/${t.project.id}`);
      await page.getByLabel("Tick H&E").waitFor();
      await page.waitForTimeout(500);
      const places = () => page.locator(".grid li").evaluateAll((all) => all.map((e) => { const r = e.getBoundingClientRect(); return [r.x, r.y, r.width, r.height].map(Math.round); }));
      const under = (name) => page.getByLabel(`Tick ${name}`).evaluate((e) => { const r = e.getBoundingClientRect(), at = document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2); return !!at?.closest(".tick")?.contains(e); });
      for (const scrolled of size === PHONE ? [640, 900] : [0, 200]) {
        await page.evaluate((y) => scrollTo(0, y), scrolled);
        const before = await places();
        const names = [];
        for (const name of ["CRC-0006", "CRC-0007", "CRC-0008", "CRC-0009", "Damaged", "H&E", "Multiplex"]) if (await under(name)) names.push(name);
        check(names.length > 1, `only ${names} can be pressed`);
        // Where each was before the first press is where it still is.
        const spots = [];
        for (const name of names) { const r = await page.getByLabel(`Tick ${name}`).boundingBox(); spots.push([r.x + r.width / 2, r.y + r.height / 2]); }
        for (const [k, name] of names.entries()) {
          await page.mouse.click(...spots[k]);
          check(await page.getByLabel(`Tick ${name}`).isChecked(), `the press meant for ${name} missed it`);
          same(before, await places(), `the slides after ticking ${name}`);
        }
        await page.screenshot({ path: join(out, `ticked-${size.width}-${scrolled}.png`) });
        for (const [k, name] of names.entries()) {
          await page.mouse.click(...spots[k]);
          check(!(await page.getByLabel(`Tick ${name}`).isChecked()), `the second press meant for ${name} missed it`);
          same(before, await places(), `the slides after unticking ${name}`);
        }
      }
      // With nothing ticked they can't be pressed, and say why.
      const remove = t.button("Remove from project");
      check(await remove.isDisabled(), "Remove from project can be pressed with nothing ticked");
      same("Tick a slide first", await remove.getAttribute("title"), "why it is grey");
    },
  })),
  ...[["a laptop", LAPTOP], ["a phone", PHONE]].map(([on, size]) => ({
    rule: "CTRL-5",
    title: `while selection mode is on, the drawing tools say so and can end it, on ${on}`,
    size,
    async play(t) {
      const { page } = t;
      await page.evaluate(() => window.patina.act("tools.selection-mode"));
      await t.task("Annotate");
      await t.button("Rectangle").click();
      const says = page.getByText(/Selection mode/);
      await says.waitFor();
      await page.screenshot({ path: join(out, `selection-mode-${size.width}.png`) });
      await t.button("Draw instead").click();
      await says.waitFor({ state: "detached" });
      same("rectangle", await page.evaluate(() => window.patina.page().slide.tool), "the tool in hand");
      const box = await page.locator("#patina").boundingBox();
      await page.mouse.move(box.x + box.width * 0.5, box.y + box.height * 0.4);
      await page.mouse.down();
      await page.mouse.move(box.x + box.width * 0.6, box.y + box.height * 0.5, { steps: 6 });
      await page.mouse.up();
      await t.until("it draws", () => page.evaluate(() => window.patina.page().slide.annotations === 1));
    },
  })),
  ...[["a laptop", LAPTOP], ["a phone", PHONE]].map(([on, size]) => ({
    rule: "UNDO-1",
    title: `Undo that takes the lock off an annotation says which, on ${on}`,
    size,
    async play(t) {
      const { page } = t;
      const { id } = await t.run("objects.add", { rectangle: [20000, 15000, 4000, 3000], class: "Tumor" });
      await t.run("objects.add", { rectangle: [26000, 15000, 4000, 3000] });
      await t.run("objects.select", { ids: [] });
      const act = (command, a) => page.evaluate(([c, a]) => window.patina.act(c, a), [command, a]);
      await act("objects.lock", { ids: [id] });
      const other = (await t.run("objects.get")).features.find((f) => f.id !== id).id;
      await act("edit.delete", { ids: [other] });
      const said = page.getByRole("status").filter({ hasText: "is no longer locked" });
      await t.button("Undo").click();
      await t.until("the other is back", () => page.evaluate(() => window.patina.page().slide.annotations === 2));
      check(!(await said.count()), "it speaks of a lock that is still on");
      await t.button("Undo").click();
      await said.filter({ hasText: "Rectangle (Tumor)" }).waitFor();
      await t.button("Redo").click();
      await said.waitFor({ state: "detached" });
      same(true, (await t.run("objects.get", { ids: [id] })).features[0].properties.isLocked, "locked after Redo");
    },
  })),
  ...[["a phone", PHONE], ["a laptop with a touch screen", LAPTOP]].map(([on, size]) => ({
    rule: "VIEW-4",
    title: `a pinch on a selected outline only zooms, and one finger inside it moves the slide, on ${on}`,
    size,
    touch: true,
    async play(t) {
      const { page } = t;
      const { id } = await t.run("objects.add", { rectangle: [20000, 15000, 12000, 9000], class: "Tumor" });
      // As the person: an agent's own run leaves their view alone.
      const look = (zoom) => page.evaluate((zoom) => window.patina.act("view.set", { center: [26000, 19500], zoom }), zoom);
      await look(0.02);
      await t.still();
      const shape = async () => JSON.stringify((await t.run("objects.get", { ids: [id] })).features[0].geometry.coordinates);
      const view = () => page.evaluate(() => window.patina.page().place.view);
      const before = await shape();
      const cdp = await page.context().newCDPSession(page);
      // Each touch is drawn before the next, or a slow computer takes in only
      // the end of a pinch.
      const drawn = () => page.evaluate(() => new Promise((go) => requestAnimationFrame(() => requestAnimationFrame(go))));
      const touch = (type, ...at) => cdp.send("Input.dispatchTouchEvent", { type, touchPoints: at.map(([x, y], id) => ({ x, y, id })) }).then(drawn);
      // Where the middle of the outline is on screen.
      const middle = async () => {
        const [[cx, cy, zoom], [x0, y0, x1, y1]] = await page.evaluate(() => [window.patina.page().place.view, window.patina.page().parts.slide]);
        const box = await page.locator("#patina").boundingBox();
        return [box.x + (x0 + x1) / 2 + (26000 - cx) * zoom, box.y + (y0 + y1) / 2 + (19500 - cy) * zoom];
      };
      const [x, y] = await middle();
      // The first finger lands and slides a little before the second comes.
      await touch("touchStart", [x - 20, y]);
      for (let k = 1; k <= 4; k++) await touch("touchMove", [x - 20 - 4 * k, y]);
      const zoom = (await view())[2];
      await touch("touchStart", [x - 36, y], [x + 20, y]);
      for (let k = 1; k <= 10; k++) {
        await touch("touchMove", [x - 36 - 3 * k, y], [x + 20 + 4 * k, y]);
      }
      await touch("touchEnd", [x - 66, y]);
      for (let k = 1; k <= 4; k++) await touch("touchMove", [x - 66 + 3 * k, y]);
      await touch("touchEnd");
      await t.still();
      const pinched = await view();
      check(pinched[2] > zoom * 1.1, `it zooms: ${zoom}, then ${pinched[2]}`);
      same(before, await shape(), "the outline after a pinch");
      // One finger, from inside.
      const [a, b] = await middle();
      await touch("touchStart", [a, b]);
      for (let k = 1; k <= 10; k++) {
        await touch("touchMove", [a + 6 * k, b]);
      }
      await touch("touchEnd");
      await t.still();
      same(before, await shape(), "the outline after one finger from inside it");
      check((await view())[0] < pinched[0], "one finger moves the slide");
    },
  })),
  ...[["a phone", PHONE], ["a small phone", LITTLE], ["a phone held sideways", SIDEWAYS]].map(([on, size]) => ({
    rule: "VIEW-2",
    title: `the tray is made taller and shorter by its bar in every task, on ${on}`,
    size,
    touch: true,
    async play(t) {
      const { page } = t;
      const tray = page.locator(".sheet"), bar = t.button("Close panel");
      const tall = async () => Math.round((await tray.boundingBox()).height);
      const by = async (dy) => {
        const b = await bar.boundingBox(), [x, y] = [b.x + b.width / 2, b.y + b.height / 2];
        await t.finger([x, y], [x, y + dy], { hold: 200 });
      };
      for (const task of ["Look", "Annotate", "Cells", "Compare", "Review"]) {
        await t.task(task);
        await tray.waitFor();
        await t.still();
        same(0, await tray.locator(".scroll").first().evaluate((e) => e.scrollTop), `${task}: how far down it opens`);
        if (task === "Compare") {
          await t.compare();
          await t.button("Lens").click();
          await page.getByText("Hold a finger on either slide").waitFor();
          await t.button("No lens").click();
        }
        // As short as it goes, then taller again.
        const before = await tall();
        await by(-(size.height - before));
        const most = await tall();
        const top = (await tray.boundingBox()).y;
        // What a note would be about ends where the tray begins.
        await t.still();
        const foot = await page.evaluate(() => {
          const { place, parts, slide } = window.patina.page(), [, cy, zoom] = place.view, [, y0, , y1] = parts.slide;
          return (y0 + y1) / 2 + (slide.in_view[3] - cy) * zoom;
        });
        if (task !== "Compare") check(foot <= top + 2, `${task}: the part in view ends at ${foot}, the tray begins at ${top}`);
        check(top >= 120, `${task}: it leaves the slide's name and some slide in view (${top})`);
        await by(Math.max(0, most - 200));
        const least = await tall();
        check(least < most - 20 || most <= 230, `${task}: it gets shorter (${most}, then ${least})`);
        await by(-60);
        check((await tall()) > least + 20 || (await tall()) >= most - 2, `${task}: and taller (${least}, then ${await tall()})`);
        // All of it can be read at this height.
        const end = await tray.locator(".scroll").first().evaluate((e) => ((e.scrollTop = 1e6), [e.scrollTop + e.clientHeight, e.scrollHeight, e.getBoundingClientRect().bottom, document.querySelector(".dock").getBoundingClientRect().top]));
        check(end[0] >= end[1] - 2 && end[2] <= end[3] + 1, `${task}: it scrolls to its end, clear of the tasks (${end})`);
      }
      // The next task has the height it was left at, and so has the next time.
      const left = await page.evaluate(() => window.patinaShell.tray.kept);
      await bar.tap();
      await tray.waitFor({ state: "detached" });
      await t.task("Look");
      same(left, await page.evaluate(() => window.patinaShell.tray.tall), "the height it was left at");
    },
  })),
  {
    rule: "VIEW-2",
    title: "a swipe down on the tray's bar, a drag to the bottom and a tap close it",
    size: PHONE,
    touch: true,
    async play(t) {
      const { page } = t;
      const tray = page.locator(".sheet"), bar = t.button("Close panel");
      const middle = async () => { const b = await bar.boundingBox(); return [b.x + b.width / 2, b.y + b.height / 2]; };
      await t.task("Look");
      let [x, y] = await middle();
      await t.finger([x, y], [x, y + 110], { ms: 40 });
      await tray.waitFor({ state: "detached" });
      await t.task("Look");
      [x, y] = await middle();
      await t.finger([x, y], [x, PHONE.height - 20], { hold: 250 });
      await tray.waitFor({ state: "detached" });
      await t.task("Look");
      await bar.tap();
      await tray.waitFor({ state: "detached" });
      // The details of what is selected go the same way, and it stays selected.
      const { id } = await t.run("objects.add", { rectangle: [20000, 15000, 12000, 9000] });
      await page.evaluate((id) => window.patina.act("objects.select", { ids: [id] }), id);
      await tray.waitFor();
      [x, y] = await middle();
      await t.finger([x, y], [x, y + 110], { ms: 40 });
      await tray.waitFor({ state: "detached" });
      same([id], await page.evaluate(() => window.patina.page().slide.selected), "what is selected");
      // A task's tray doesn't bring back details that were put away.
      await t.task("Look");
      await tray.waitFor();
      // (Chromium makes no click of a tap that follows a made-up swipe.)
      await bar.click();
      await tray.waitFor({ state: "detached" });
      await t.still();
      check(!(await tray.count()), "another tray came up");
      await page.getByRole("button", { name: /^Deselect / }).click();
      await t.until("nothing is selected", async () => !(await page.evaluate(() => window.patina.page().slide.selected)).length);
    },
  },
  ...["H&E", "Multiplex"].map((slide) => ({
    rule: "CTRL-1",
    title: `a swipe up or down over a slider scrolls and changes nothing, on a phone (${slide})`,
    slide,
    size: PHONE,
    touch: true,
    async play(t) {
      const { page } = t;
      await t.task("Look");
      const slider = page.locator('.sheet input[type="range"]').first();
      const look = async () => JSON.stringify(await page.evaluate(() => window.patina.page().slide.display));
      const scroll = page.locator(".sheet > .scroll");
      await slider.evaluate((e) => e.scrollIntoView({ block: "center" }));
      await t.still();
      const before = await look(), undo = (await t.look()).undo;
      // Where the handle is, and away from it; straight, and a little askew.
      for (const [at, askew] of [[0.5, 0], [0.8, 0], [0.8, 14], [0.3, -14], [0.02, 6]]) {
        for (const dy of [-120, 120]) {
          await slider.evaluate((e) => e.scrollIntoView({ block: "center" }));
          const b = await slider.boundingBox(), from = await scroll.evaluate((e) => e.scrollTop);
          const [x, y] = [b.x + b.width * at, b.y + b.height / 2];
          await t.finger([x, y], [x + askew, y + dy]);
          await t.still();
          same(before, await look(), `how the slide looks after a swipe of ${[askew, dy]}`);
          const to = await scroll.evaluate((e) => [e.scrollTop, e.scrollHeight - e.clientHeight]);
          if (dy < 0 ? from < to[1] - 5 : from > 5) check(to[0] !== from, `it scrolls (${from}, then ${to})`);
        }
      }
      same(undo, (await t.look()).undo, "what Undo takes back");
      // Sideways it still moves, and a tap sets it.
      await slider.evaluate((e) => e.scrollIntoView({ block: "center" }));
      const b = await slider.boundingBox();
      const value = async () => Number(await slider.inputValue());
      const [lo, hi] = await slider.evaluate((e) => [+e.min, +e.max]);
      const handle = b.x + 12 + ((await value()) - lo) / (hi - lo) * (b.width - 24);
      await t.finger([handle, b.y + b.height / 2], [handle + 70, b.y + b.height / 2 + 4]);
      await t.until("a drag sideways moves it", async () => (await look()) !== before);
      if (slide === "H&E") {
        const was = await value();
        await page.touchscreen.tap(b.x + b.width * 0.25, b.y + b.height / 2);
        await t.until("a tap sets it", async () => (await value()) < was);
      }
    },
  })),
  ...[["a phone", PHONE], ["a small phone", LITTLE]].map(([on, size]) => ({
    rule: "CTRL-4",
    title: `a long project name ends before the search button, with its arrow in view, on ${on}`,
    size,
    touch: true,
    async play(t) {
      const { page } = t;
      await api("PATCH", `/projects/${t.project.id}`, { name: "Prostate adenocarcinoma, a study with a very long name (TCGA-PRAD)" });
      await t.reload();
      await page.locator(".slidename", { hasText: "Prostate" }).waitFor();
      const at = await page.evaluate(() => {
        const name = document.querySelector(".where").getBoundingClientRect(), search = document.querySelector(".actions").getBoundingClientRect();
        const arrow = document.querySelector(".slidename svg").getBoundingClientRect();
        const hit = document.elementFromPoint(arrow.x + arrow.width / 2, arrow.y + arrow.height / 2);
        return { name: name.right, search: search.left, wide: name.width, arrow: !!hit?.closest(".slidename") };
      });
      check(at.name <= at.search - 4 && at.arrow && at.wide > 120, JSON.stringify(at));
    },
  })),
  {
    rule: "PAR-1",
    title: "on a phone each step through the top tiles after the first is one tap, over the slide",
    size: PHONE,
    touch: true,
    async play(t) {
      const { page } = t;
      const place = await page.evaluate(() => window.patina.page().place);
      await api("PUT", `/projects/${place.project}/slides/${place.slide}/predictions/score`, { name: "Score", tiles: [0, 1, 2, 3, 4].map((i) => [8000 + i * 3072, 8000, 1024, 1024]), values: [0.5, 0.1, 0.9, 0.3, 0.7] });
      const rank = () => page.evaluate(() => window.patina.page().slide.predictions[0]?.top_index ?? null);
      await t.until("the scores are there", async () => page.evaluate(() => window.patina.page().slide.predictions.length === 1), 20000);
      await t.task("Look");
      await t.button("Next top tile for Score").tap();
      await t.until("the best tile is shown", async () => (await rank()) === 0);
      const steps = page.getByRole("group", { name: "Top tiles of Score" });
      await steps.waitFor();
      same(0, await page.locator(".sheet").count(), "trays open");
      const best = [2, 4, 0, 3, 1];
      for (let i = 0; i < 5; i++) {
        if (i) await steps.getByRole("button", { name: "Next top tile" }).tap();
        await t.until(`tile ${i + 1} is shown`, async () => (await rank()) === i);
        await steps.getByText(`Top tile ${i + 1} of 5`).waitFor();
        await t.still();
        // The tile is in the part of the slide that nothing covers.
        const [[cx, cy, zoom], [x0, y0, x1, y1]] = await page.evaluate(() => [window.patina.page().place.view, window.patina.page().parts.slide]);
        const y = (y0 + y1) / 2 + (8512 - cy) * zoom, x = (x0 + x1) / 2 + (8000 + best[i] * 3072 + 512 - cx) * zoom;
        const box = await steps.boundingBox();
        check(x > x0 && x < x1 && y > 60 && y < box.y, `tile ${i + 1} is at ${[x, y]}, the steps at ${box.y}`);
      }
      check(await steps.getByRole("button", { name: "Next top tile" }).isDisabled(), "the last one is the end");
      await page.screenshot({ path: join(out, "top-tiles-phone.png") });
      await steps.getByRole("button", { name: "Previous top tile" }).tap();
      await t.until("the one before is shown", async () => (await rank()) === 3);
      await steps.getByRole("button", { name: /^Stop/ }).tap();
      await steps.waitFor({ state: "detached" });
    },
  },
  {
    rule: "CTRL-4",
    title: "the whole reply box comes into view when it opens, on a phone",
    size: PHONE,
    touch: true,
    async play(t) {
      const { page } = t;
      for (let i = 0; i < 6; i++) await t.run("notes.post", { kind: "observation", text: `Note ${i + 1}`, anchor: { region: [20000, 15000, 24000, 18000] } });
      await t.task("Review");
      const scroll = page.locator(".sheet > .scroll");
      const replies = page.locator(".note").getByRole("button", { name: "Reply", exact: true });
      await t.until("the notes are there", async () => (await replies.count()) === 6);
      for (const n of [1, 3, 5]) {
        // The button at the very foot of the tray.
        await replies.nth(n).evaluate((e) => e.scrollIntoView({ block: "end" }));
        await replies.nth(n).tap();
        const box = page.getByRole("textbox", { name: "Write a reply" });
        await box.waitFor();
        const [send, foot, top] = [await page.locator(".note .write .solid").boundingBox(), await scroll.boundingBox(), await box.boundingBox()];
        check(send.y + send.height <= foot.y + foot.height + 1 && top.y >= foot.y - 1, `the reply is from ${top.y} to ${send.y + send.height}, the tray from ${foot.y} to ${foot.y + foot.height}`);
        await page.locator(".note .write").getByRole("button", { name: "Cancel" }).tap();
      }
    },
  },
  {
    rule: "VIEW-4",
    title: "dragging a selected outline with the mouse says that it moved, with Undo",
    async play(t) {
      const { page } = t;
      const { id } = await t.run("objects.add", { rectangle: [20000, 15000, 12000, 9000], class: "Tumor" });
      // As the person: an agent's own run leaves their view alone.
      const look = (zoom) => page.evaluate((zoom) => window.patina.act("view.set", { center: [26000, 19500], zoom }), zoom);
      await look(0.02);
      await t.still();
      const shape = async () => JSON.stringify((await t.run("objects.get", { ids: [id] })).features[0].geometry.coordinates);
      const before = await shape();
      const { width, height } = page.viewportSize();
      await page.mouse.move(width / 2, height / 2);
      await page.mouse.down();
      await page.mouse.move(width / 2 + 60, height / 2, { steps: 8 });
      await page.mouse.up();
      const said = page.getByRole("status").filter({ hasText: /^Moved “.*Tumor/ });
      await said.waitFor();
      check((await shape()) !== before, "it moved");
      await said.getByRole("button", { name: "Undo" }).click();
      await t.until("it is back", async () => (await shape()) === before);
      await said.waitFor({ state: "detached" });
      // So near that its edge is out of view, the same drag moves the slide.
      await look(0.15);
      await t.still();
      await page.mouse.move(width / 2, height / 2);
      await page.mouse.down();
      await page.mouse.move(width / 2 + 60, height / 2, { steps: 8 });
      await page.mouse.up();
      await t.still();
      await t.until("the slide moves", () => page.evaluate(() => window.patina.page().place.view[0] < 25900));
      same(before, await shape(), "the outline, with its edge out of view");
    },
  },
  {
    rule: "MSG-4",
    title: "that an annotation is locked is no longer said once another is chosen",
    async play(t) {
      const { page } = t;
      for (const [x, locked] of [[20000, true], [26000, false]]) await t.run("objects.add", { rectangle: [x, 15000, 4000, 3000], locked });
      await t.run("objects.select", { ids: [] });
      await t.task("Annotate");
      const list = page.getByRole("list", { name: "Annotations" });
      const row = (locked) => list.getByRole("listitem").filter({ [locked ? "has" : "hasNot"]: page.getByRole("button", { name: /^Unlock/ }) }).getByRole("button").first();
      await row(true).click();
      await t.until("it is chosen", async () => (await row(true).getAttribute("aria-pressed")) === "true");
      await row(true).focus();
      await page.keyboard.press("Delete");
      const alert = page.getByRole("alert").filter({ hasText: "is locked" });
      await alert.waitFor();
      await row(false).click();
      await alert.waitFor({ state: "detached" });
    },
  },
  {
    rule: "PANE-5",
    title: "in Compare, whose slide it is doesn't cover that a model's scores are unreviewed",
    size: PHONE,
    async play(t) {
      const { page } = t;
      for (const [name, Case] of [["Multiplex", "TCGA-AA-0001"], ["H&E", "TCGA-BB-0002"]]) await t.run("project.set-metadata", { slides: [String(t.project.slides[name])], pairs: { Case } });
      const { place } = await page.evaluate(() => window.patina.page());
      await api("PUT", `/projects/${place.project}/slides/${place.slide}/predictions/score`, { name: "Score", tiles: [0, 1].map((i) => [20000 + i * 1024, 15000, 1024, 1024]), values: [0.1, 0.9] });
      await t.until("the scores are there", async () => page.evaluate(() => window.patina.page().slide.predictions.length === 1), 20000);
      await t.compare();
      await t.button("Stacked").click();
      await t.still();
      const png = (await page.screenshot({ path: join(out, "compare-unreviewed.png") })).toString("base64");
      // The words' amber below the label's, in the upper slide.
      const n = await page.evaluate(async (png) => {
        const bitmap = await createImageBitmap(await (await fetch(`data:image/png;base64,${png}`)).blob());
        const c = new OffscreenCanvas(bitmap.width, bitmap.height).getContext("2d");
        c.drawImage(bitmap, 0, 0);
        const y0 = document.querySelector("#patina").getBoundingClientRect().top + window.patina.page().parts.slide[1];
        const { data } = c.getImageData(8, y0 + 48, 260, 50);
        let n = 0;
        for (let i = 0; i < data.length; i += 4) if (data[i] > 150 && data[i] - data[i + 2] > 80 && Math.abs(data[i + 1] / data[i] - 0.74) < 0.08) n++;
        return n;
      }, png);
      check(n > 40, `${n} points of amber words`);
    },
  },
  {
    rule: "CTRL-4",
    title: "Undo and Redo are clear of the slides, and of whose they are, in Compare on a phone",
    size: PHONE,
    async play(t) {
      const { page } = t;
      for (const [name, Case] of [["Multiplex", "TCGA-AA-0001"], ["H&E", "TCGA-BB-0002"]]) await t.run("project.set-metadata", { slides: [String(t.project.slides[name])], pairs: { Case } });
      await t.run("objects.add", { rectangle: [20000, 15000, 4000, 3000] });
      await t.compare();
      for (const how of ["Stacked", "Side by side"]) {
        await t.button(how).click();
        await t.still();
        const undo = await page.getByRole("group", { name: "History" }).boundingBox();
        await page.screenshot({ path: join(out, `compare-undo-${how.slice(0, 4)}.png`) });
        // The slides, with their names in the corner, start below the buttons.
        const top = await page.evaluate(() => document.querySelector("#patina").getBoundingClientRect().top + window.patina.page().parts.slide[1]);
        check(top >= undo.y + undo.height, `${how}: the slides start at ${top}, and Undo ends at ${undo.y + undo.height}`);
      }
    },
  },
  {
    rule: "WORD-2",
    title: "Find anything shows the keys of this computer",
    async play(t) {
      const mac = /Mac/.test(await t.page.evaluate(() => navigator.platform));
      same(mac ? "⌘K" : "Ctrl+K", await t.page.locator(".find kbd").innerText(), "its keys");
    },
  },
  ...[["a laptop", LAPTOP], ["a small laptop", SMALL], ["a phone", PHONE]].map(([on, size]) => ({
    rule: "MSG-2",
    title: `what the viewer says is in full view, clear of the overview map, on ${on}`,
    size,
    async play(t) {
      const inView = async (toast, what) => {
        await toast.waitFor();
        const covered = await toast.evaluate((e) => {
          // On a phone fingers go through it to the slide.
          e.style.pointerEvents = "auto";
          const r = e.getBoundingClientRect();
          const at = [[0.03, 0.5], [0.5, 0.5], [0.97, 0.5], [0.5, 0.1], [0.5, 0.9]].map(([x, y]) => [r.left + r.width * x, r.top + r.height * y]);
          return at.filter(([x, y]) => !e.contains(document.elementFromPoint(x, y))).length;
        });
        same(0, covered, `parts of ${what} that something covers`);
      };
      await t.run("objects.add", { rectangle: [20000, 15000, 4000, 3000] });
      const did = t.page.getByRole("status").filter({ hasText: "Add" });
      await inView(did, "what the agent did");
      await did.getByRole("button", { name: "Undo" }).click();
      await t.until("the agent's shape is gone", () => t.page.evaluate(() => window.patina.page().slide.annotations === 0));
      await did.waitFor({ state: "detached" });
      await t.page.evaluate(() => window.patina.act("analysis.detect", { rect: [20000, 15000, 1500, 1000] }));
      const found = t.page.getByRole("status").filter({ hasText: /objects? in [0-9.]+ s/ });
      await found.waitFor({ timeout: 60000 });
      await inView(found, "what the detection found");
      await t.page.screenshot({ path: join(out, `message-${on.replace(/\W+/g, "-")}.png`) });
      await found.waitFor({ state: "detached", timeout: 15000 });
    },
  })),
  {
    rule: "UNDO-1",
    title: "shapes drawn before and after a reload are all kept",
    async play(t) {
      for (const n of [1, 2]) {
        await t.draw({ down: 0.15 * (n - 1), count: n });
        await t.until(`the server has ${n}`, async () => (await t.stored()).length === n);
        await t.reload();
        await t.until(`${n} are there after the reload`, async () => (await t.look()).annotations === n);
      }
      const ids = (await t.stored()).map((f) => f.id);
      same(2, new Set(ids).size, "the ids are not all different");
    },
  },
  {
    rule: "MSG-4",
    title: "a shape the server refuses says so until it is closed, and is saved with the next one",
    async play(t) {
      const refuse = (r) => (r.request().method() === "PUT" ? r.fulfill({ status: 400, json: { error: "bad request", message: "two annotations share the id x" } }) : r.continue());
      await t.page.route("**/annotations", refuse);
      await t.draw();
      const error = t.page.getByRole("alert").filter({ hasText: "not saved" });
      await error.waitFor({ timeout: 10000 });
      await t.page.waitForTimeout(8000);
      check(await error.isVisible(), "the error went by itself");
      same(1, (await t.look()).annotations, "the shape was taken off the slide");
      await t.button("Close message").click();
      await error.waitFor({ state: "detached", timeout: 5000 });
      // Closed, it is still not saved, and still on the slide.
      await t.page.unroute("**/annotations", refuse);
      await t.draw({ down: 0.15, count: 2 });
      await t.until("both are saved", async () => (await t.stored()).length === 2);
    },
  },
  {
    rule: "VIEW-2",
    title: "Compare has the slides, view and link it had when you left it",
    async play(t) {
      await t.compare();
      await t.button("Unlinked").click();
      await t.button("Zoom in").click();
      await t.still();
      const before = await t.look();
      await t.task("Look");
      await t.still();
      await t.task("Compare");
      await t.until("the right side is filled again", async () => (await t.look()).panes.join() === before.panes.join());
      await t.still();
      same(before.zooms, (await t.look()).zooms, "a side was zoomed");
      same("true", await t.button("Unlinked").getAttribute("aria-pressed"), "Unlinked is not in use any more");
    },
  },
  // #1137: the other slide came back whole, and the link between them off.
  ...[["a laptop", LAPTOP, "a reload"], ["a laptop", LAPTOP, "a copied link"], ["a phone", PHONE, "a reload"], ["a phone", PHONE, "a copied link"]].map(([on, size, from]) => ({
    rule: "NAV-5",
    title: `both slides of a comparison come back at their place and linked from ${from}, on ${on}`,
    size,
    async play(t) {
      const { page } = t;
      await t.compare();
      await t.button("Unlinked").click();
      const views = (p) => p.evaluate(() => { const s = window.patina?.page?.(); return s && JSON.stringify([s.link, [s.slide?.viewport ?? s.slide?.zoom, ...(s.panes ?? []).map((x) => x.view)]]); });
      const other = async (p) => p.evaluate(() => window.patina?.page?.()?.panes?.[0]?.view);
      await page.evaluate(() => window.patina.act("compare.view", { pane: 1, zoom: 0.4, center_px: [30000, 20000] }));
      await t.still();
      await page.evaluate(() => window.patina.act("compare.link", { mode: "physical" }));
      await t.still();
      const [was, link] = [await other(page), await page.evaluate(() => window.patina.page().link)];
      check(was && link !== "off", `the slides are not linked: ${await views(page)}`);
      const near = (a, b) => !!a && Math.abs(a[0] - b[0]) < 30 && Math.abs(a[1] - b[1]) < 30 && Math.abs(a[2] / b[2] - 1) < 0.02;
      await t.until("the address has the other slide's place", () => page.evaluate(() => /beside=.*link=/.test(location.hash)));
      await page.waitForTimeout(500);
      const copied = page.url();
      const same_ = async (p, what) => {
        await t.until(`${what} has both as they were`, async () => near(await other(p), was) && (await p.evaluate(() => window.patina.page().link)) === link, 60000);
      };
      if (from === "a copied link") {
        const copy = await page.context().newPage();
        await copy.goto(copied);
        await same_(copy, "a copied link");
        return copy.close();
      }
      await t.reload();
      await same_(page, "the page loaded again");
      // And the panel agrees with the slides.
      const linked = page.getByRole("group", { name: "How they move" }).getByRole("button", { name: "Linked", exact: true });
      if (!(await linked.isVisible())) await t.task("Compare");
      await t.until("the panel says that they are linked", async () => (await linked.getAttribute("aria-pressed")) === "true");
    },
  })),
  // #1122: the address held the first slide alone.
  ...[["a laptop", LAPTOP], ["a phone", PHONE]].map(([on, size]) => ({
    rule: "NAV-5",
    title: `a comparison comes back when the page is loaded again and from a copied link, and ends for good, on ${on}`,
    size,
    async play(t) {
      const { page } = t;
      await t.compare();
      const panes = async () => (await t.run("compare.state")).panes.map((p) => p.slide).join();
      const both = await panes();
      const sides = async () => (await t.run("compare.state")).panes.map((p) => (p.rect[0] > 0 ? "right" : "left or full width")).join(", ");
      await t.still();
      const placed = await sides();
      await t.until("the address has the other slide", () => page.evaluate(() => location.hash.includes("with=slide")));
      await t.reload();
      await t.until("both are back", async () => (await panes()) === both);
      await t.still();
      same(placed, await sides(), "where they are");
      const link = page.url();
      const other = await page.context().newPage();
      await other.goto(link);
      await t.until("a copied link opens both", () => other.evaluate(() => { const p = window.patina?.page?.(); return p?.mode === "compare" && p.panes?.length === 1; }), 60000);
      await other.close();
      await t.task("Compare");
      await t.button("Stop comparing").click();
      await t.until("the address has one slide again", () => page.evaluate(() => !location.hash.includes("with=")));
      await t.reload();
      await page.waitForTimeout(1500);
      check(!(await page.evaluate(() => window.patina.page().mode === "compare")), "the comparison came back after it was ended");
    },
  })),
  {
    rule: "PANE-2",
    title: "a click on a slide that is already showing replaces nothing",
    async play(t) {
      await t.compare();
      const before = await t.look();
      await t.strip("H&E").click();
      await t.page.waitForTimeout(1500);
      await t.still();
      same(before.panes, (await t.look()).panes, "the click replaced a slide");
    },
  },
  {
    rule: "PANE-2",
    title: "with both sides full, a click replaces nothing and says what to do, and a drag replaces that side",
    async play(t) {
      await t.compare();
      const before = await t.look();
      await t.strip("Damaged").click();
      await t.page.getByText("Both sides are full").waitFor();
      same(before.panes, (await t.look()).panes, "the click replaced a slide");
      const rect = (await t.run("compare.state")).panes[1].rect;
      await t.strip("Damaged").dragTo(t.page.locator("#patina"), { targetPosition: { x: rect[0] + rect[2] / 2, y: rect[1] + rect[3] / 2 } });
      await t.until("the right side is replaced", async () => (await t.look()).panes.join() === "Multiplex,Damaged");
      const box = t.page.getByLabel("Compare with").locator("option:checked");
      await t.until("the card names the slide that is there", async () => (await box.textContent()) === "Damaged");
    },
  },
  {
    rule: "PANE-2",
    title: "a slide dropped on either side of Compare replaces that side only, also one of another patient",
    async play(t) {
      const { page } = t, { slides } = t.project;
      await t.run("project.set-metadata", { slides: [slides.Multiplex, slides["H&E"]].map(String), pairs: { Case: "A" } });
      await t.run("project.set-metadata", { slides: [String(slides.Damaged)], pairs: { Case: "B" } });
      await t.reload();
      await t.compare();
      const drop = async (name, pane) => {
        const [l, top, w, h] = (await t.run("compare.state")).panes[pane].rect;
        await t.strip(name).dragTo(page.locator("#patina"), { targetPosition: { x: l + w * 0.7, y: top + h / 2 } });
      };
      const shows = (...want) => t.until(`the sides are ${want}`, async () => (await t.look()).panes.join() === want.join());
      await drop("Damaged", 0);
      await shows("Damaged", "H&E");
      // It stays so, also once the address has followed.
      await t.until("the address is the left slide's", () => page.evaluate((id) => location.hash.includes(`/slides/${id}`), String(slides.Damaged)));
      await page.waitForTimeout(1000);
      await shows("Damaged", "H&E");
      await page.screenshot({ path: join(out, "dropped-left.png") });
      await drop("Multiplex", 0);
      await shows("Multiplex", "H&E");
      await drop("Damaged", 1);
      await shows("Multiplex", "Damaged");
    },
  },
  {
    rule: "WORD-3",
    title: "the cells say how they were found and classified, and with what settings",
    slide: "Multiplex",
    async play(t) {
      await t.run("analysis.detect", { detector: "nuclei-threshold", rect: [20000, 15000, 1500, 1000], params: { cell_expansion_um: 3 } });
      await t.task("Cells");
      await t.page.getByText("How the cells were found").click({ timeout: 60000 });
      await t.page.getByText(/nuclei-threshold.*cell expansion: 3 µm/).waitFor({ timeout: 10000 });
      await t.page.evaluate(() => window.patina.act("detections.classify", { measurement: "Nucleus: Area µm^2", threshold: 40 }));
      await t.page.getByText(/^Classified by Nucleus: Area µm² at or above 40: \d+ Positive; below: \d+ Negative \(by /).waitFor({ timeout: 10000 });
    },
  },
  ...[["a laptop", LAPTOP], ["a phone", PHONE]].map(([on, size]) => ({
    rule: "UNDO-1",
    title: `distances between cells are measured, named with their units, marked out of date and undone, on ${on}`,
    slide: "Multiplex",
    size,
    touch: size === PHONE,
    async play(t) {
      const act = (command, args) => t.page.evaluate(([c, a]) => window.patina.act(c, a), [command, args]);
      await t.run("analysis.detect", { detector: "nuclei-threshold", rect: [10000, 5000, 2000, 1500] });
      await t.until("there are cells", async () => (await t.page.evaluate(() => window.patina.page())).slide?.detections > 0, 60000);
      await act("detections.classify", { measurement: "Nucleus: Area µm^2", threshold: 40, above: "Large", below: "Small" });
      await t.run("objects.add", { rectangle: [10400, 5400, 11400, 6100], class: "Tumor" });
      await t.task("Cells");
      await t.page.getByText("Distances between cells").click({ timeout: 15000 });
      const measure = t.button("Measure distances");
      check(await measure.isDisabled(), "it waits until two classes are chosen");
      await t.page.getByLabel("From each").selectOption("Small");
      await t.page.getByLabel("To the nearest").selectOption("Large");
      await t.page.getByLabel("Bands along the border of").selectOption("Tumor");
      await measure.click();
      await t.page.getByRole("heading", { name: "Small to the nearest Large" }).waitFor({ timeout: 10000 });
      await t.page.getByText(/^Median [\d.]+ µm; half of them between [\d.]+ and [\d.]+ µm$/).waitFor();
      await t.page.getByText("No one has checked these cells or their classes.").waitFor();
      await t.until("the page is no wider than the window", () => t.page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
      await t.page.getByText(/^Inside the outlines of Tumor, at any depth: \d+% of the Small, \d+% of the Large\.$/).waitFor();
      // Ripley's K needs the tissue outlined; the other curves don't.
      await t.page.getByRole("img", { name: /^G-cross up to 100 µm: Small to Large, \d+% at the end; Chance, \d+% at the end$/ }).waitFor();
      await t.page.getByText(/^No Ripley's K: the tissue is not outlined/).waitFor();
      check(!(await t.button("Ripley's L").count()), "Ripley's L is offered without a tissue outline");
      await t.button("Pairs against chance").click();
      await t.page.getByText(/(first reach it at about \d+ µm|than that at every distance up to 100 µm)\./).waitFor();
      // A finger's number stays when it is lifted.
      const plot = t.page.getByRole("img", { name: /^Pairs against chance up to 100 µm/ });
      await plot.scrollIntoViewIfNeeded();
      if (size === PHONE) {
        const box = await plot.boundingBox();
        await t.page.touchscreen.tap(box.x + 48 + (box.width - 62) / 2, box.y + 60);
        await t.page.getByText("At 50 µm:", { exact: true }).waitFor();
      }
      await t.button("Co-occurrence").click();
      await t.page.getByRole("img", { name: /^Co-occurrence up to 100 µm/ }).waitFor();
      await t.button("Colour cells by distance").click();
      await t.button("Colour cells by class").click();
      await t.button("Colour cells by distance").waitFor();
      const saved = t.page.waitForEvent("download");
      await t.button("Save as CSV").click();
      const csv = readFileSync(await (await saved).path(), "utf8");
      check((await saved).suggestedFilename() === "Multiplex distances.csv", "the file is named after its slide");
      check(csv.includes("Small") && csv.includes("at most 30 µm apart") && csv.includes("G-cross by chance,Small,Large"), csv.slice(0, 600));
      await t.page.screenshot({ path: `${out}/distances-${size.width}.png` });
      await act("detections.classify", { measurement: "Nucleus: Area µm^2", threshold: 60, above: "Large", below: "Small" });
      await t.page.getByText(/^The cells or outlines have changed since/).waitFor();
      await act("edit.undo");
      await t.page.getByText(/^The cells or outlines have changed since/).waitFor({ state: "detached" });
      await t.button("Remove result").click();
      await t.page.getByRole("heading", { name: "Along the border of Tumor" }).waitFor({ state: "detached" });
      await t.page.getByRole("heading", { name: "Small to the nearest Large" }).waitFor({ state: "detached" });
      await act("edit.undo");
      await t.page.getByRole("heading", { name: "Along the border of Tumor" }).waitFor();
    },
  })),
  ...[["a laptop", LAPTOP], ["a phone", PHONE]].map(([on, size]) => ({
    rule: "UNDO-1",
    title: `cells are grouped by their neighbourhood, coloured, selected by group and ungrouped, on ${on}`,
    slide: "Multiplex",
    size,
    touch: size === PHONE,
    async play(t) {
      const act = (command, args) => t.page.evaluate(([c, a]) => window.patina.act(c, a), [command, args]);
      const colour = async () => (await t.page.evaluate(() => window.patina.page())).slide?.color_by;
      await t.run("analysis.detect", { detector: "nuclei-threshold", rect: [10000, 5000, 2000, 1500] });
      await t.until("there are cells", async () => (await t.page.evaluate(() => window.patina.page())).slide?.detections > 0, 60000);
      await act("detections.classify", { measurement: "Nucleus: Area µm^2", threshold: 40, above: "Large", below: "Small" });
      await t.task("Cells");
      await t.page.getByText("Neighbourhoods", { exact: true }).click({ timeout: 15000 });
      await t.page.getByLabel("Groups (2 to 12)").fill("3");
      await t.button("Group cells").click();
      await t.page.getByRole("heading", { name: "Groups learned on this slide" }).waitFor({ timeout: 10000 });
      check((await colour())?.groups?.length === 3, "the cells have the colours of three groups");
      await t.page.getByText(/^The 10 nearest cells lie within \d+ µm for half of the cells/).waitFor();
      await t.until("the page is no wider than the window", () => t.page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
      await t.page.screenshot({ path: `${out}/groups-${size.width}.png` });
      await t.button("Select the cells of group 1").click();
      const got = await t.run("spatial.groups");
      await t.until("its cells are selected", async () => (await t.run("selection.get")).count === got.groups[0].cells);
      check(got.model.learned_on === "Multiplex", `named after its slide, not ${got.model.learned_on}`);
      const saved = t.page.waitForEvent("download");
      await t.button("Save groups as CSV").click();
      const csv = readFileSync(await (await saved).path(), "utf8");
      check(csv.includes("Group 3,Around its cells,Small,"), csv.slice(0, 600));
      await t.button("Colour cells by class").click();
      await t.until("the classes have their colours again", async () => !(await colour()));
      await t.button("Colour cells by group").click();
      await t.button("Remove groups").click();
      await t.page.getByRole("heading", { name: "Groups learned on this slide" }).waitFor({ state: "detached" });
      await act("edit.undo");
      await t.page.getByRole("heading", { name: "Groups learned on this slide" }).waitFor();
      // Every slide, with what the form says now, not with what the open
      // slide was grouped by.
      await t.run("project.set-metadata", { slides: [String(t.project.slides["Multiplex"])], pairs: { Case: "Grouped" } });
      await t.page.getByLabel("Groups (2 to 12)").fill("2");
      await t.button("Group every slide…").click();
      const box = t.page.getByRole("dialog");
      await box.getByText("The 3 groups (10 nearest cells) learned on Multiplex").waitFor();
      await box.getByRole("button", { name: "Group", exact: true }).click();
      await box.getByRole("heading", { name: "Neighbourhoods: 2 groups by the 10 nearest cells" }).waitFor({ timeout: 60000 });
      check((await box.locator("tbody tr").count()) === 2 && (await box.getByRole("columnheader", { name: "Multiplex" }).count()) === 1, "the slides stand side by side");
      await t.page.screenshot({ path: `${out}/groups-every-${size.width}.png` });
      await box.getByRole("button", { name: "Show these groups on this slide" }).click();
      await t.page.getByRole("heading", { name: "Groups as learned on 1 slide" }).waitFor({ timeout: 20000 });
      check((await colour())?.groups?.length === 2, "the open slide shows them");
      await box.waitFor({ state: "detached" });
    },
  })),
  {
    rule: "DLG-2",
    title: "finding cells says first that the slide is too coarse or an immunostain, and so does the record",
    slide: "H&E",
    async play(t) {
      const set = (command, a) => t.run(command, a);
      const slide = String(t.project.slides["H&E"]);
      const coarse = t.page.getByText(/^This slide is too coarse for this method: 2 µm per pixel/);
      const brown = t.page.getByText(/^(On an immunostain this method|This model was trained on H&E)/);
      await set("project.set-metadata", { slides: [slide], pairs: { Stain: "H&E" } });
      await t.task("Cells");
      await t.button("In view").waitFor();
      await t.page.waitForTimeout(500);
      check(!(await coarse.count()) && !(await brown.count()), "an H&E slide with fine pixels is warned about");
      await t.task("Look");
      await set("project.set-metadata", { slides: [slide], pairs: { Stain: "IHC: p16" } });
      await set("project.update-slide", { slide, pixel_size: 2 });
      await t.task("Cells");
      await coarse.waitFor({ timeout: 10000 });
      await brown.waitFor({ timeout: 10000 });
      await t.run("analysis.detect", { detector: "nuclei-threshold", rect: [20000, 15000, 3000, 2000], params: { max_area_um2: 100000 } });
      await t.still();
      const summary = await t.run("detections.summary");
      check(summary.runs.at(-1).cautions.length === 2, `the record has ${JSON.stringify(summary.runs.at(-1).cautions)}`);
    },
  },
  {
    rule: "WORD-3",
    title: "Classify by one measurement waits until a measurement is chosen",
    slide: "Multiplex",
    async play(t) {
      await t.run("analysis.detect", { detector: "nuclei-threshold", rect: [20000, 15000, 1500, 1000] });
      await t.until("there are cells", async () => (await t.look()).cells > 0, 60000);
      await t.task("Cells");
      await t.page.getByText("Classify by one measurement").click({ timeout: 15000 });
      const select = t.page.getByLabel("Measurement");
      const button = t.button("Classify cells");
      same("", await select.inputValue(), "nothing is chosen at first");
      check(await button.isDisabled(), "Classify cells stays disabled until a measurement is chosen");
      await select.selectOption("Nucleus: Area µm^2");
      // No number is offered as if it were a cut-off (#831).
      const value = t.page.getByLabel("Threshold value");
      same("", await value.inputValue(), "a threshold is set that nobody chose");
      check(await button.isDisabled(), "Classify cells can be pressed with no threshold");
      same("Set a threshold first", await button.getAttribute("title"), "why it is grey");
      const { mean } = (await t.run("detections.summary")).measurements.find((m) => m.name === "Nucleus: Area µm^2");
      const mine = String(Math.round(mean * 1.3));
      await value.fill(mine);
      await button.click();
      const said = t.page.getByText(new RegExp(`^Nucleus: Area µm², split at ${mine}: [\\d,]+ (High|Low), [\\d,]+ (High|Low)\\.$`));
      await said.waitFor({ timeout: 10000 });
      // The new classes are read a moment later. The number stays the one that made them (#827).
      await t.page.getByRole("button", { name: /^High/ }).first().waitFor();
      await t.page.waitForTimeout(1500);
      same(mine, await value.inputValue(), "the threshold beside the result");
      await t.page.getByLabel("Threshold slider").focus();
      await t.page.keyboard.press("Home");
      check((await value.inputValue()) !== mine, "the slider doesn't move the threshold");
      check(await said.isVisible(), "the result no longer says what it was made with");
      await select.selectOption({ index: 2 });
      same("", await value.inputValue(), "another measurement has the threshold of the one before");
    },
  },
  ...[["a laptop", LAPTOP], ["a phone", PHONE]].map(([on, size]) => ({
    rule: "CTRL-4",
    title: `typing a threshold in Classify by one measurement keeps the class inputs and button in place, on ${on}`,
    size,
    async play(t) {
      const { page } = t;
      const cell = (k) => ({
        type: "Feature",
        geometry: { type: "Polygon", coordinates: [[[20000 + 40 * k, 15000], [20010 + k + 40 * k, 15000], [20010 + k + 40 * k, 15010], [20000 + 40 * k, 15010], [20000 + 40 * k, 15000]]] },
        properties: { objectType: "detection", classification: { name: "Tumor" }, measurements: { Size: 10 + k } },
      });
      await t.detections([0, 1, 2, 3, 4].map(cell));
      await t.task("Cells");
      await page.getByText("Classify by one measurement").click({ timeout: 15000 });
      await page.getByLabel("Measurement").selectOption("Size");
      const value = page.getByLabel("Threshold value");
      const above = page.getByLabel("At or above");
      const below = page.getByLabel("Below");
      const button = t.button("Classify cells");
      await button.scrollIntoViewIfNeeded();
      await value.click();
      const box = async (el) => {
        const b = await el.boundingBox();
        check(b, "control has a box");
        return b;
      };
      const before = { above: await box(above), below: await box(below), button: await box(button) };
      for (const typed of ["1", "12", "", "12"]) {
        await value.fill(typed);
        for (const [key, name, el] of [["above", "At or above", above], ["below", "Below", below], ["button", "Classify cells", button]]) {
          const after = await box(el);
          check(
            Math.abs(after.y - before[key].y) <= 0.5,
            `${name} moved vertically when threshold became ${JSON.stringify(typed)} (${before[key].y} -> ${after.y})`,
          );
        }
      }
      // Pressing where "At or above" sat before typing still lands on it, not on Classify cells.
      await page.mouse.click(before.above.x + before.above.width / 2, before.above.y + before.above.height / 2);
      check(await above.evaluate((el) => document.activeElement === el), "click at At or above's original spot focused it");
      const classes = Object.keys((await t.run("detections.summary")).classes);
      same("Tumor", classes.join(), "cells were not classified by clicking At or above");
    },
  })),
  ...[["a laptop", LAPTOP], ["a phone", PHONE]].map(([on, size]) => ({
    rule: "VIEW-1",
    title: `finding cells in view looks only where no panel covers the slide, on ${on}`,
    size,
    slide: "Multiplex",
    async play(t) {
      const { page } = t;
      // Where it looks is all that counts here, so nothing runs.
      let region = null;
      await page.route(/\/analysis$/, (r) => {
        if (r.request().method() !== "POST") return r.continue();
        region = r.request().postDataJSON().region.bounds;
        return r.fulfill({ contentType: "application/json", body: JSON.stringify({ id: "j1", kind: "detect", state: "cancelled", user: "me", label: "Cell detection", created: "2026-01-01T00:00:00Z" }) });
      });
      const looks = async (what) => {
        await t.still();
        const seen = await page.evaluate(() => {
          const box = (q) => document.querySelector(q)?.getBoundingClientRect();
          const all = box("#patina"), sheet = box(".sheet"), left = box(".card.left"), right = box(".card.right");
          return { all: [all.left, all.top, all.right, all.bottom], clear: [left?.right ?? all.left, all.top, right?.left ?? all.right, sheet?.top ?? all.bottom], view: window.patina.page().place.view };
        });
        region = null;
        await t.button("In view").click();
        await t.until("a run is asked for", async () => region);
        const [cx, cy, z] = seen.view, [l, top, r, b] = seen.all;
        const at = [(l + r) / 2 + (region[0] - cx) * z, (top + b) / 2 + (region[1] - cy) * z, (l + r) / 2 + (region[2] - cx) * z, (top + b) / 2 + (region[3] - cy) * z];
        const [x0, y0, x1, y1] = seen.clear;
        check(at[0] >= x0 - 1 && at[1] >= y0 - 1 && at[2] <= x1 + 1 && at[3] <= y1 + 1, `${what}: it looks in ${at.map(Math.round)}, and ${seen.clear.map(Math.round)} can be seen`);
        check(at[2] - at[0] > (x1 - x0) * 0.8 && at[3] - at[1] > (y1 - y0) * 0.6, `${what}: it leaves out much of what can be seen: ${at.map(Math.round)} of ${seen.clear.map(Math.round)}`);
      };
      await t.task("Cells");
      await page.evaluate(() => window.patina.act("view.set", { center: [20000, 15000], zoom: 0.4 }));
      await looks("beside the panel");
      if (size === PHONE) return;
      const { id } = await t.run("objects.add", { rectangle: [20000, 15000, 300, 300] });
      await t.run("objects.select", { ids: [id] });
      await page.locator(".card.right").waitFor();
      await looks("between two panels");
    },
  })),
  ...[["a laptop", { width: 1440, height: 900 }], ["a phone", PHONE]].map(([on, size]) => ({
    rule: "MSG-3",
    title: `a second cell detection shows its progress and Stop where the buttons are pressed, on ${on}`,
    size,
    wholeSlide: true,
    slide: "Multiplex",
    async play(t) {
      const { page } = t;
      await t.run("analysis.detect", { detector: "nuclei-threshold", rect: [20000, 15000, 1500, 1000] });
      await t.until("there are cells", async () => (await page.evaluate(() => window.patina.page())).slide?.detections > 0, 60000);
      await t.task("Cells");
      await page.getByRole("heading", { name: "Find more cells" }).waitFor({ timeout: 15000 });
      await page.waitForTimeout(1000);
      const go = t.button("Whole slide");
      await go.scrollIntoViewIfNeeded();
      // All that the panel says about the run, and whether another can be started.
      await page.evaluate(() => {
        window.said = [];
        const note = () => {
          const now = [document.querySelector(".finding p")?.textContent ?? "", [...document.querySelectorAll("button")].find((b) => b.textContent === "In view").disabled];
          if (JSON.stringify(now) !== JSON.stringify(window.said.at(-1))) window.said.push(now);
        };
        new MutationObserver(note).observe(document.body, { subtree: true, childList: true, characterData: true, attributes: true });
      });
      await go.click();
      const inSight = (e) => e.evaluate((e) => {
        const r = e.getBoundingClientRect(), p = e.closest(".scroll").getBoundingClientRect();
        return r.top >= p.top - 1 && r.bottom <= p.bottom + 1 && e.contains(document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2));
      });
      const line = page.getByText(/^Finding cells/), stop = t.button("Stop");
      await line.waitFor({ timeout: 10000 });
      check(await inSight(line), "the progress is out of sight");
      check(await inSight(stop), "Stop is out of sight");
      await page.screenshot({ path: join(out, `finding-${size.width}.png`) });
      // It says so at once, and no other run can be started meanwhile (#830).
      const before = await page.evaluate(() => window.said.length);
      await stop.click();
      await page.locator(".finding").waitFor({ state: "detached", timeout: 60000 });
      const after = (await page.evaluate(() => window.said)).slice(before).filter(([text]) => text);
      check(after.length && after.every(([text, waits]) => /^Stopping…/.test(text) && waits), `after Stop: ${JSON.stringify(after)}`);
      check(!(await t.button("In view").isDisabled()), "no run can be started after one was stopped");
    },
  })),
  {
    rule: "MSG-3",
    title: "a cell detection that is only starting doesn't say that it waits for another",
    async play(t) {
      const { page } = t;
      // A server where the run is queued for as long as this wants.
      let job = { id: "j1", kind: "detect", state: "queued", user: "me", label: "Cell detection", created: "2026-01-01T00:00:00Z" };
      const give = (r) => r.fulfill({ contentType: "application/json", body: JSON.stringify(job) });
      await page.route(/\/analysis$/, (r) => (r.request().method() === "POST" ? give(r) : r.continue()));
      await page.route(/\/jobs\/j1(\/cancel)?$/, (r) => {
        // Only once it is asked to: Stop is gone as soon as the run has ended.
        if (r.request().method() !== "GET") job = { ...job, state: "cancelled" };
        return give(r);
      });
      await t.task("Cells");
      await t.button("In view").click();
      const line = page.locator(".finding p");
      await line.waitFor();
      same("Starting…", await line.innerText(), "a run that was just asked for");
      job.ahead = 0;
      await page.waitForTimeout(2000);
      same("Starting…", await line.innerText(), "a run that is next");
      job.ahead = 1;
      await page.getByText("Waiting for another run on the server to end", { exact: true }).waitFor();
      await t.button("Stop").click();
      await line.waitFor({ state: "detached" });
    },
  },
  ...[["a laptop", LAPTOP], ["a phone", PHONE]].map(([on, size]) => ({
    rule: "WORD-3",
    title: `the cells in an outline say when part of it was never searched, and what the run was warned of, on ${on}`,
    size,
    slide: "H&E",
    async play(t) {
      const { page } = t;
      const slide = String(t.project.slides["H&E"]);
      await t.run("project.set-metadata", { slides: [slide], pairs: { Stain: "H&E" } });
      const detect = async (args) => {
        const { cells_rev } = await page.evaluate(() => window.patina.page().slide);
        await t.run("analysis.detect", { detector: "nuclei-threshold", params: { max_area_um2: 100000 }, ...args });
        await t.until("the cells are there", async () => { const s = await page.evaluate(() => window.patina.page().slide); return s.detections > 0 && s.cells_rev !== cells_rev; }, 60000);
      };
      await detect({ rect: [20000, 15000, 1500, 2000] });
      const { id } = await t.run("objects.add", { rectangle: [20000, 15000, 3000, 2000] });
      await t.run("objects.select", { ids: [id] });
      const count = page.locator(".details .big");
      await count.waitFor();
      // Beside it nobody looked: that is not the same as no cells.
      const other = await t.run("objects.add", { rectangle: [30000, 20000, 1000, 1000] });
      await t.run("objects.select", { ids: [other.id] });
      await page.getByText("Cells have not been looked for in this outline yet.").waitFor();
      check(!(await count.count()), "it gives a number for tissue that was never searched");
      await t.run("objects.select", { ids: [id] });
      await count.waitFor();
      await page.getByText("Cells were looked for in only about 50% of this outline.").waitFor();
      check(!(await page.locator(".details").getByText(/too coarse/).count()), "a slide with fine pixels is warned about");
      const some = await count.innerText();
      await page.screenshot({ path: join(out, `searched-in-part-${size.width}.png`) });
      // The rest is one step away, and then nothing is missing.
      await page.getByRole("button", { name: "Find cells in all of it…" }).click();
      const go = t.button("In the selected area");
      await go.waitFor();
      await t.until("the button is in sight", () => go.evaluate((e) => { const r = e.getBoundingClientRect(); return e.contains(document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2)); }));
      await t.run("project.update-slide", { slide, pixel_size: 2 });
      await detect({ annotation: id });
      if (size === PHONE) await page.getByRole("button", { name: "Close panel" }).click();
      await t.until("the count is of all of it", async () => (await count.innerText()) !== some);
      check(!(await page.getByText(/^Cells were looked for in only/).count()), "it still says that part was not searched");
      // What the run was warned of stands beside the number, also after coming back.
      await t.reload();
      await t.run("objects.select", { ids: [id] });
      await count.waitFor({ timeout: 40000 });
      await page.locator(".details").getByText(/^This slide is too coarse for this method: 2 µm per pixel/).waitFor();
      await page.screenshot({ path: join(out, `count-with-caution-${size.width}.png`) });
      await t.task("Cells");
      await page.locator(".scroll").getByText(/^This slide is too coarse for this method: 2 µm per pixel/).first().waitFor();
    },
  })),
  {
    rule: "CTRL-2",
    title: "plot menus say which compartment each measurement is for and repeat no entry",
    slide: "Multiplex",
    async play(t) {
      await t.run("analysis.detect", { detector: "nuclei-threshold", rect: [20000, 15000, 1500, 1000] });
      await t.until("there are cells", async () => (await t.look()).cells > 0, 60000);
      await t.task("Cells");
      const across = t.page.getByRole("combobox", { name: /^Across/ });
      await across.waitFor({ timeout: 15000 });
      for (const axis of ["Across", "Up"]) {
        const labels = await t.page.getByRole("combobox", { name: new RegExp(`^${axis}`) }).locator("option").allTextContents();
        check(labels.length >= 2, `${axis} has measurements`);
        same(new Set(labels).size, labels.length, `${axis} has no repeated entries: ${labels.join(", ")}`);
        check(labels.some((l) => l.startsWith("Nucleus ")) && labels.some((l) => l.startsWith("Cell ")), `${axis} names Nucleus and Cell compartments: ${labels.join(", ")}`);
      }
    },
  },
  {
    rule: "PANE-5",
    title: "opening another patient's slide takes the earlier patient's slide away",
    async play(t) {
      const of = (slides, Case) => t.run("project.set-metadata", { slides: slides.map((n) => String(t.project.slides[n])), pairs: { Case } });
      await of(["Multiplex", "H&E"], "A");
      await of(["Damaged"], "B");
      await t.compare();
      await t.task("Look");
      await t.strip("H&E").click();
      await t.until("the same patient's slide is open", async () => (await t.look()).open === "H&E");
      await t.strip("Damaged").click();
      await t.until("the other patient's slide is open", async () => (await t.look()).open === "Damaged");
      await t.task("Compare");
      await t.page.waitForTimeout(1000);
      same(["Damaged"], (await t.look()).panes, "a slide of the first patient is still up");
    },
  },
  {
    rule: "PANE-4",
    title: "panes move together only while they are linked",
    async play(t) {
      await t.compare();
      for (const [how, moves] of [["Unlinked", false], ["Linked", true]]) {
        await t.button(how).click();
        await t.still();
        const before = await t.look();
        await t.button("Zoom in").click();
        await t.still();
        const after = await t.look();
        check(before.zooms.join() !== after.zooms.join(), `${how}: nothing zoomed`);
        const both = before.zooms.every((z, i) => z !== after.zooms[i]);
        same(moves, both, `${how}: both slides moved is ${both}`);
      }
    },
  },
  {
    rule: "PANE-1",
    title: "Cells, pressed while the second slide is the active one, goes to that slide and says so",
    async play(t) {
      await t.compare();
      const { width, height } = t.page.viewportSize();
      await t.page.mouse.click(width * 0.75, height * 0.5);
      await t.until("the second pane is active", () => t.page.evaluate(() => window.patina.page().active?.pane === 1));
      await t.task("Cells");
      await t.until("the second slide is open", async () => (await t.look()).open === "H&E");
      await t.page.getByText("Comparison closed. This is H&E.").waitFor({ timeout: 5000 });
    },
  },
  {
    rule: "MSG-3",
    title: "cell detection shows that it runs, and Stop ends it with nothing changed",
    wholeSlide: true,
    slide: "Multiplex",
    async play(t) {
      await t.task("Cells");
      await t.button("Whole slide").click();
      await t.page.getByText(/^Finding cells/).waitFor({ timeout: 10000 });
      await t.button("Stop").click();
      // It says "Stopping…" until the server is free again.
      await t.page.locator(".finding").waitFor({ state: "detached", timeout: 60000 });
      same(0, (await t.look()).cells, "stopped, but cells were added");
    },
  },
  {
    rule: "MSG-3",
    title: "cell detection that waits its turn says so, then shows that it runs",
    wholeSlide: true,
    slide: "Multiplex",
    async play(t) {
      const other = await t.detectElsewhere();
      await t.task("Cells");
      await t.button("Whole slide").click();
      await t.page.getByText(/^Waiting for another run/).waitFor({ timeout: 10000 });
      check(await t.button("Stop").isVisible(), "a waiting run can't be stopped");
      await api("POST", `/jobs/${other}/cancel`);
      await t.page.getByText(/^Finding cells/).waitFor({ timeout: 10000 });
      await t.button("Stop").click();
      // It says "Stopping…" until the server is free again.
      await t.page.locator(".finding").waitFor({ state: "detached", timeout: 60000 });
    },
  },
  {
    rule: "MSG-4",
    title: "an error stays until it is closed",
    async play(t) {
      await t.task("Cells");
      // The server says no.
      await t.page.route(/\/analysis$/, (r) => (r.request().method() === "POST" ? r.fulfill({ status: 500, contentType: "application/json", body: '{"error":"the disk is full"}' }) : r.continue()));
      await t.button("In view").click();
      const error = t.page.getByRole("alert");
      await error.waitFor({ timeout: 10000 });
      await t.page.waitForTimeout(14000);
      check(await error.isVisible(), "the error went by itself");
      await t.button("Close message").click();
      await error.waitFor({ state: "detached", timeout: 5000 });
    },
  },
  {
    rule: "MSG-5",
    title: "tiles that can't be read say so, and what to do",
    slide: "Damaged",
    async play(t) {
      await t.page.getByText("Part of this slide can't be shown").waitFor({ timeout: 15000 });
      const details = t.page.getByText(/codec|decode/i);
      check(!(await details.isVisible()), "the technical words are not folded away");
      await t.page.getByText("Technical details").click();
      await details.waitFor();
    },
  },
  {
    rule: "MENU-4",
    title: "a greyed button says why in plain words",
    async play(t) {
      await t.task("Annotate");
      for (const b of await t.page.locator("button:disabled:visible").all()) {
        const [name, why] = [await nameOf(b), (await b.getAttribute("title")) ?? ""];
        check(why && !/\b[a-z]+\.[a-z-]+\b/.test(why), `${name} is grey and says ${JSON.stringify(why)}`);
      }
    },
  },
  {
    rule: "CTRL-3",
    title: "each channel's Auto button names its channel",
    async play(t) {
      same(0, await t.page.getByRole("button", { name: "Auto", exact: true }).count(), "buttons called just Auto");
    },
  },
  ...[["a laptop", LAPTOP], ["a small laptop", SMALL], ["a phone", PHONE]].map(([on, size]) => ({
    rule: "CTRL-3",
    title: `every control has its own name and is in reach on ${on}`,
    size,
    async play(t) {
      const wrong = [];
      for (const task of ["Look", "Annotate", "Cells", "Compare", "Review"]) {
        await t.task(task);
        await t.still();
        wrong.push(...(await controls(t.page, task)));
      }
      same([], [...new Set(wrong)], "these break CTRL-3 or CTRL-4");
    },
  })),
  ...[LAPTOP, PHONE].map((size) => ({
    rule: "UNDO-1",
    title: `scores saved elsewhere show at once and are never put back (${size === PHONE ? "phone" : "laptop"})`,
    size,
    async play(t) {
      const place = await t.page.evaluate(() => window.patina.page().place);
      const at = `/projects/${place.project}/slides/${place.slide}/predictions/score`;
      const tiles = [0, 1, 2, 3].map((i) => [8000 + i * 1024, 8000, 1024, 1024]);
      const save = (values) => api("PUT", at, { name: "Score", tiles, values });
      const shown = () => t.page.evaluate(() => window.patina.page().slide.predictions[0]);
      await save([0.1, 0.2, 0.3, 0.4]);
      await t.until("the scores show without a reload", async () => (await shown()).value_range[1] < 0.5, 20000);
      // Another run of the notebook, then a change of look here.
      await save([0.6, 0.7, 0.8, 0.9]);
      await t.run("predictions.set", { id: "score", opacity: 0.3 });
      await t.until("the new scores show", async () => (await shown()).value_range[1] > 0.5, 20000);
      await t.run("predictions.set", { id: "score", opacity: 0.4 });
      const stored = await api("GET", `${at}?format=json`);
      same([0.6, 0.7, 0.8, 0.9], stored.values.map((v) => +v.toFixed(3)), "the stored scores");
      // The first step goes to the best tile.
      if (size === PHONE) await t.page.getByRole("button", { name: "Look", exact: true }).first().click();
      await t.page.getByRole("button", { name: "Next top tile for Score" }).click();
      await t.until("the best tile is shown", async () => (await shown()).top_index === 0);
    },
  })),
  {
    rule: "MSG-5",
    title: "the cell plot switches to the measurements the new cells have",
    // Its cells would wait behind another behaviour's whole slide.
    wholeSlide: true,
    async play(t) {
      await t.run("analysis.detect", { detector: "tiny-stardist", rect: [20000, 15000, 1500, 1000] });
      await t.until("there are cells", async () => (await t.look()).cells > 0, 60000);
      await t.task("Cells");
      const across = t.page.getByRole("combobox", { name: /^Across/ });
      const up = t.page.getByRole("combobox", { name: /^Up/ });
      await t.until("the plot picks intensity measurements", async () => {
        const [x, y] = [await across.inputValue(), await up.inputValue()];
        return / mean$/.test(x) && / mean$/.test(y);
      }, 15000);
      // Replace with threshold nuclei in the same area (shape only, no stain/channel intensities).
      await t.run("analysis.detect", { detector: "nuclei-threshold", rect: [20000, 15000, 1500, 1000] });
      await t.until("the plot falls back to measurements the new cells have", async () => {
        const [x, y] = [await across.inputValue(), await up.inputValue()];
        return !!x && !!y && !/ mean$/.test(x) && !/ mean$/.test(y);
      }, 15000);
      await t.page.getByText(/no stain measured/i).waitFor({ timeout: 10000 });
      // Dragging a box on the plot selects cells without an error alert.
      const plot = t.page.locator(".explore .plot canvas");
      await plot.scrollIntoViewIfNeeded();
      const r = await plot.boundingBox();
      await t.page.mouse.move(r.x + 10, r.y + 10);
      await t.page.mouse.down();
      await t.page.mouse.move(r.x + r.width - 10, r.y + r.height - 10, { steps: 5 });
      await t.page.mouse.up();
      await t.until("dragging a box picks cells", async () =>
        (await t.page.evaluate(() => window.patina.page().slide.cells_selected)) > 0, 10000);
      check(!(await t.page.getByRole("alert").isVisible()), "an error alert appeared");
    },
  },
  ...[["a laptop", LAPTOP], ["a phone", PHONE]].map(([on, size]) => ({
    rule: "MSG-5",
    title: `a scan that can't be opened takes the image before it off the screen, and says so in its place, on ${on}`,
    size,
    slide: "H&E",
    async play(t) {
      const { page } = t, { id } = t.project;
      const scan = (n) => `00000000-0000-4000-8000-00000000000${n}`;
      await api("PUT", `/projects/${id}/scans/none`, { catalog: "none", title: "None", scans: [1, 2, 3].map((n) => ({ key: `idc:${scan(n)}`, case: n < 3 ? `DEMO-00${n}` : "", name: `Chest ${n}`, modality: "CT", images: 9 })) });
      await t.reload();
      await page.route(/00000000-0000-4000/, (r) => (r.request().url().startsWith(origin) ? r.continue() : r.fulfill({ status: 404, body: "" })));
      const place = page.getByRole("alert").filter({ has: page.getByRole("heading") });
      for (const n of [1, 2]) {
        await page.evaluate((h) => void (location.hash = h), `#/projects/${id}/scans/${scan(n)}`);
        await place.getByRole("heading", { name: `“DEMO-00${n} CT · Chest ${n}” can't be opened` }).waitFor({ timeout: 30000 });
        await page.screenshot({ path: join(out, `no-scan-${size.width}.png`) });
        // It covers the canvas, and nothing is left to draw with or to close.
        const top = await page.locator("#patina").evaluate((c) => {
          const r = c.getBoundingClientRect();
          return [0.1, 0.5, 0.9].flatMap((x) => [0.1, 0.5, 0.9].map((y) => document.elementFromPoint(r.x + r.width * x, r.y + r.height * y))).filter((e) => e === c).length;
        });
        same(0, top, "places where the image before still shows");
        same(0, await page.getByRole("button", { name: /^New finding/ }).count(), "ways to begin a finding on it");
        same(0, await page.locator(".toast").count(), "messages left over it");
      }
      await place.getByText("Technical details").click();
      await place.getByText(/^Could not open/).waitFor();
      await place.getByRole("button", { name: "Try again" }).click();
      await place.waitFor({ state: "hidden" });
      await place.waitFor({ timeout: 30000 });
      // Beside a slide, the slide stays and it is said.
      await page.evaluate((h) => void (location.hash = h), `#/projects/${id}/slides/${t.project.slides["H&E"]}?with=idc:${scan(3)}`);
      await page.locator(".toast").getByText("“Chest 3” can't be opened").waitFor({ timeout: 30000 });
      await t.until("only the slide is in the address", async () => !page.url().includes("with="));
      same(String(t.project.slides["H&E"]), await page.evaluate(() => String(window.patina.page().place.slide)), "the slide that is open");
      same(0, await place.count(), "something over the slide");
      // Over the next patient's image it says whose scan it is about.
      const said = page.locator(".toast", { hasText: "“Chest 3” can't be opened" });
      check(!/^About/.test(await said.innerText()), "it says it is about another image");
      await page.evaluate((h) => void (location.hash = h), `#/projects/${id}/slides/${t.project.slides.Multiplex}`);
      await t.until("it says it is about another image", async () => /^About .*Chest 3.*, not the image shown:/.test(await said.innerText()));
    },
  })),
  {
    rule: "UNDO-1",
    title: "a change made just before the page is loaded again, or left, is kept",
    async play(t) {
      const { page } = t;
      page.on("dialog", (d) => (asked.push(d.type()), d.accept()));
      const asked = [];
      await t.draw();
      await t.reload();
      same(1, (await t.look()).annotations, "shapes after loading the page again");
      await page.evaluate(() => window.patina.act("objects.add", { ellipse: [3000, 3000, 800, 500] }));
      await t.reload();
      same(2, (await t.look()).annotations, "shapes after adding one more");
      // One taken away, and the page left for another site.
      const { id } = (await t.stored())[0];
      await page.evaluate((id) => window.patina.act("objects.select", { ids: [id] }).then(() => window.patina.act("edit.delete")), id);
      await page.goto("about:blank");
      await t.until("it is gone from the server too", async () => (await t.stored()).length === 1);
      same([], asked, "questions before going");
    },
  },
  // #1123: a name was taken only once its box was left.
  {
    rule: "UNDO-1",
    title: "a name being typed when the page is loaded again is kept, a finding's and an annotation's",
    async play(t) {
      const { page } = t;
      const asked = [];
      page.on("dialog", (d) => (asked.push(d.type()), d.accept()));
      await t.draw();
      await t.until("it is saved", async () => (await t.stored()).length === 1);
      const [stored] = await t.stored();
      await page.evaluate((id) => window.patina.act("objects.select", { ids: [id] }), stored.id);
      await page.getByLabel("Name", { exact: true }).fill("Margin");
      await page.reload();
      await t.until("the annotation's name is kept", async () => (await t.stored())[0].properties?.name === "Margin");

      const { id, slides } = t.project;
      await api("POST", `/projects/${id}/metadata/set`, { slides: [slides.Multiplex], source: "user", pairs: [["Case", "DEMO-001"]] });
      await api("PUT", `/projects/${id}/scans/none`, { catalog: "none", title: "None", scans: [{ key: "idc:00000000-0000-4000-8000-000000000001", case: "DEMO-001", name: "Chest", modality: "CT", images: 9 }] });
      await api("POST", `/projects/${id}/findings`, { name: "Finding 1", color: "#ffb224", marks: [{ on: "slide", slide: String(slides.Multiplex), annotation: stored.id }] });
      await t.reload();
      const named = page.getByLabel("Finding's name");
      await page.locator(".pickf").first().click();
      await named.fill("Lesion in the left lobe");
      await page.reload();
      const names = async () => (await api("GET", `/projects/${id}/findings`)).findings.map((f) => f.name).join();
      await t.until("the finding's name is kept", async () => (await names()) === "Lesion in the left lobe");
      same([], asked, "questions before going");
    },
  },
  {
    rule: "UNDO-1",
    title: "a page that can't send off what is not saved asks before it goes",
    async play(t) {
      const { page } = t;
      const asked = [];
      page.on("dialog", (d) => (asked.push(d.type()), d.dismiss()));
      // A browser asks only where someone has pressed something.
      await t.draw();
      await t.until("it is saved", async () => (await t.stored()).length === 1);
      const ring = Array.from({ length: 6000 }, (_, i) => [5000 + 4000 * Math.cos((i / 3000) * Math.PI), 5000 + 4000 * Math.sin((i / 3000) * Math.PI)]);
      await page.evaluate((ring) => {
        window.patina.act("objects.add", { geometry: { type: "Polygon", coordinates: [[...ring, ring[0]]] } }).then(() => location.reload());
      }, ring);
      await t.until("it asks", async () => asked.length > 0);
      same(["beforeunload"], asked, "what it asked");
      await t.until("staying saves it", async () => (await t.stored()).length === 2);
    },
  },
  {
    rule: "UNDO-1",
    title: "reloading asks when a note is half written, and not when the box is empty",
    async play(t) {
      const { page } = t;
      const asked = [];
      page.on("dialog", (d) => (asked.push(d.type()), d.dismiss()));
      const box = page.getByRole("textbox", { name: "Write a note", exact: true });
      await t.task("Review");
      // An empty note box reloads without asking.
      await box.click();
      await t.reload();
      same([], asked, "reloading with an empty note box should not ask");
      // A half-written note asks before reloading, and staying keeps the words.
      await t.task("Review");
      await box.fill("Check the margin near the duct");
      await page.evaluate(() => void setTimeout(() => location.reload(), 0));
      await t.until("it asks", async () => asked.length > 0);
      same(["beforeunload"], asked, "what it asked");
      same("Check the margin near the duct", await box.inputValue(), "the draft stays when staying on the page");
      // Once cleared back to empty, reloading does not ask.
      asked.length = 0;
      await box.fill("");
      await t.reload();
      same([], asked, "reloading after clearing the note box should not ask");
    },
  },
  {
    rule: "UNDO-1",
    title: "reloading asks when a finding's words were changed, and not when Edit was only opened",
    async play(t) {
      const { page } = t;
      const asked = [];
      page.on("dialog", (d) => (asked.push(d.type()), d.dismiss()));
      await t.run("notes.post", { kind: "finding", text: "Atypical nuclei", anchor: { region: [20000, 15000, 24000, 18000] } });
      const edit = async () => {
        await t.task("Review");
        await page.getByRole("button", { name: "Edit", exact: true }).first().click();
      };
      const words = page.getByRole("textbox", { name: "Your words", exact: true });
      await edit();
      same("Atypical nuclei", await words.inputValue(), "the words to edit");
      await t.reload();
      same([], asked, "reloading with nothing changed should not ask");
      await edit();
      await words.fill("Atypical nuclei, focal");
      await page.evaluate(() => void setTimeout(() => location.reload(), 0));
      await t.until("it asks", async () => asked.length > 0);
      same(["beforeunload"], asked, "what it asked");
      same("Atypical nuclei, focal", await words.inputValue(), "the words stay when staying on the page");
    },
  },
  {
    rule: "UNDO-1",
    title: "a change is saved at once when the page goes out of sight",
    async play(t) {
      await t.page.evaluate(() => {
        Object.defineProperty(document, "visibilityState", { get: () => "hidden" });
        window.requestAnimationFrame = () => 0;
        return window.patina.act("objects.add", { ellipse: [3000, 3000, 800, 500] }).catch(() => {});
      }).catch(() => {});
      await t.page.evaluate(() => void document.dispatchEvent(new Event("visibilitychange")));
      same(1, (await t.stored()).length, "shapes on the server");
    },
  },
  ...[["a laptop", LAPTOP], ["a phone", PHONE]].map(([on, size]) => ({
    rule: "PANE-1",
    title: `Compare says on which slide annotations and cells show, on ${on}`,
    size,
    async play(t) {
      await t.compare();
      await t.page.getByText(`Annotations and cells show on the ${size === PHONE ? "upper" : "left"} slide only.`).waitFor();
    },
  })),
  {
    rule: "WORD-3",
    title: "what Classify says goes once the cells change, and comes back with them",
    wholeSlide: true,
    async play(t) {
      const { page } = t;
      const find = async (rect) => {
        const before = await page.evaluate(() => window.patina.page().slide.cells_rev);
        await t.run("analysis.detect", { detector: "nuclei-threshold", rect });
        await t.until("the cells are in", () => page.evaluate((b) => window.patina.page().slide.detections > 0 && window.patina.page().slide.cells_rev !== b, before), 60000);
      };
      await find([20000, 15000, 1500, 1000]);
      await t.task("Cells");
      await page.getByText("Classify by one measurement").click({ timeout: 15000 });
      await page.getByLabel("Measurement").selectOption("Nucleus: Area µm^2");
      await page.getByLabel("Threshold value").fill("40");
      await t.button("Classify cells").click();
      const said = page.getByText(/^Nucleus: Area µm², split at 40: /);
      await said.waitFor();
      await find([20500, 15000, 1500, 1000]);
      await said.waitFor({ state: "detached" });
      await page.evaluate(() => window.patina.act("edit.undo"));
      await said.waitFor();
      // One cell put in the other class makes the counts wrong too.
      await page.evaluate(() => window.patina.act("edit.undo"));
      await said.waitFor({ state: "detached" });
    },
  },
  {
    rule: "MSG-3",
    title: "a long wait for a slide's cells says how far it is",
    async play(t) {
      const { page } = t;
      await t.detections(Array.from({ length: 4000 }, (_, i) => square(20 * (i % 200), 20 * Math.floor(i / 200), 9 + (i % 7), "cell")));
      await t.strip("H&E").click();
      await t.until("the H&E slide is open", async () => (await t.look()).open === "H&E");
      await t.task("Cells");
      await page.getByText("No cells have been detected or outlined on this slide yet.").waitFor();
      // The cells come in ten parts, a moment apart.
      await page.evaluate(() => {
        const real = window.fetch;
        window.fetch = async (...a) => {
          const r = await real(...a);
          if (!/\/detections/.test(String(a[0]?.url ?? a[0])) || r.status !== 200) return r;
          const all = new Uint8Array(await r.arrayBuffer()), step = Math.ceil(all.length / 10);
          let at = 0;
          const body = new ReadableStream({ async pull(c) {
            await new Promise((go) => setTimeout(go, 300));
            c.enqueue(all.slice(at, (at += step)));
            if (at >= all.length) c.close();
          } });
          return new Response(body, { headers: r.headers });
        };
      });
      await t.strip("Multiplex").click();
      const bar = page.getByRole("progressbar", { name: "Cells loaded" });
      const seen = new Set();
      await t.until("the bar has moved on", async () => (await bar.count()) && seen.add(await bar.evaluate((b) => b.value)) && [...seen].filter((v) => v > 0 && v < 100).length >= 3);
      await page.getByText("Loading the cells on this slide…").waitFor();
      await t.until("they are there", async () => (await t.look()).cells === 4000);
      same(0, await bar.count(), "bars left");
    },
  },
  // #1140: Back with a phone tray open left the slide instead of closing it.
  {
    rule: "NAV-5",
    title: "Back on a phone puts an open tray away before leaving the slide",
    size: PHONE,
    touch: true,
    async play(t) {
      const { page } = t, { id } = t.project;
      const go = (hash) => page.evaluate((h) => void (location.hash = h), hash);
      const slide = await page.evaluate(() => location.hash.split("?")[0]);
      const tray = page.locator("section.sheet");
      await go(`#/projects/${id}`);
      const edit = page.getByRole("button", { name: "Edit project" });
      await edit.waitFor();
      await go(slide);
      await page.locator(".slidename").waitFor();
      same(0, await tray.count(), "tray starts closed");
      // Opening the already-selected task's tray, then pressing Back.
      await page.locator("nav.dock").getByRole("button", { name: "Look", exact: true }).tap();
      await tray.waitFor();
      await page.goBack();
      await tray.waitFor({ state: "detached" });
      await page.locator(".slidename").waitFor();
      // Opening another task's tray, then pressing Back.
      await page.locator("nav.dock").getByRole("button", { name: "Annotate", exact: true }).tap();
      await tray.waitFor();
      await page.goBack();
      await tray.waitFor({ state: "detached" });
      await page.locator(".slidename").waitFor();
      // Opening and putting away Look three times by hand leaves no extra Back presses.
      const look = page.locator("nav.dock").getByRole("button", { name: "Look", exact: true });
      for (let i = 0; i < 3; i++) {
        await look.tap();
        await tray.waitFor();
        await look.tap();
        await tray.waitFor({ state: "detached" });
      }
      // One Back leaves the slide to the project page.
      await page.goBack();
      await edit.waitFor();
    },
  },
  // #1155: switching slides in the strip with Cells open left the scatter plot blank.
  {
    rule: "VIEW-2",
    title: "the plot of two measurements follows the slide when switching in the strip",
    slide: "H&E",
    async play(t) {
      const { page } = t;
      const ink = () => page.locator(".explore .plot canvas").evaluate((c) => {
        const d = c.getContext("2d").getImageData(0, 0, c.width, c.height).data;
        let n = 0;
        for (let i = 3; i < d.length; i += 4) if (d[i] > 0) n++;
        return n;
      });
      await t.run("analysis.detect", { detector: "nuclei-threshold", rect: [20000, 15000, 1500, 1000] });
      await t.until("H&E has cells", async () => (await t.look()).cells > 0, 60000);
      await t.task("Cells");
      await t.until("H&E plot has dots", async () => (await ink()) > 0, 15000);
      // Switch to Multiplex in the strip, detect cells there too, and verify plot draws.
      const strip = page.locator(".filmstrip");
      await strip.getByRole("button", { name: /Multiplex/ }).click();
      await t.until("Multiplex is open", async () => (await t.look()).open?.includes("Multiplex"), 20000);
      await t.run("analysis.detect", { detector: "tiny-stardist", rect: [20000, 15000, 1500, 1000] });
      await t.until("Multiplex has cells", async () => (await t.look()).cells > 0, 60000);
      await t.until("Multiplex plot has dots", async () => (await ink()) > 0, 15000);
      // Now switch back to H&E in the strip while Cells stays open — plot must follow.
      await strip.getByRole("button", { name: /H&E/ }).click();
      await t.until("H&E is open again", async () => (await t.look()).open?.includes("H&E"), 20000);
      await t.until("H&E plot redraws after switching slides", async () => (await ink()) > 0, 15000);
      // And back to Multiplex in the strip while Cells stays open.
      await strip.getByRole("button", { name: /Multiplex/ }).click();
      await t.until("Multiplex is open again", async () => (await t.look()).open?.includes("Multiplex"), 20000);
      await t.until("Multiplex plot redraws after switching slides", async () => (await ink()) > 0, 15000);
    },
  },
  // #1156: a project without cases said to set them in the Mac app.
  {
    rule: "WORD-2",
    title: "a project without cases says how to set them here, with a button to Images",
    async play(t) {
      const { page } = t, { id } = t.project;
      // Clear any cases on the project's slides first.
      const slides = await api("GET", `/projects/${id}/slides`);
      for (const s of slides) {
        const meta = await api("GET", `/projects/${id}/slides/${s.id}/metadata`).catch(() => ({ entries: [] }));
        for (const e of meta.entries ?? []) {
          if (e.key.toLowerCase() === "case") {
            await api("DELETE", `/projects/${id}/slides/${s.id}/metadata/${encodeURIComponent(e.key)}?source=${encodeURIComponent(e.source)}`).catch(() => {});
          }
        }
      }
      await page.evaluate((h) => void (location.hash = h), `#/projects/${id}/summary`);
      const card = page.locator("div.empty", { has: page.getByRole("heading", { name: "No patient data yet" }) });
      await card.waitFor({ timeout: 15000 });
      const text = await card.innerText();
      check(!/Mac app/i.test(text), `still mentions Mac app: ${text}`);
      check(/Set case/i.test(text), `does not mention Set case: ${text}`);
      await page.getByRole("button", { name: "Go to Images" }).click();
      await t.until("went to Images tab", async () => page.url().endsWith(`#/projects/${id}`));
    },
  },
];

// ---- the server, with the slides the behaviours use ----
const web = mkdtempSync(join(tmpdir(), "patina-behaviour-web-"));
cpSync(dist, web, { recursive: true });
cpSync(shellDist, join(web, "shell"), { recursive: true });
const data = mkdtempSync(join(tmpdir(), "patina-behaviour-data-"));
const port = await freePort();
const origin = `http://127.0.0.1:${port}`;
const models = resolve("crates/patina-analysis/tests/fixtures");
const server = spawn(bin, ["serve", "--data", data, "--web", web, "--addr", `127.0.0.1:${port}`, "--models", models], {
  stdio: ["ignore", "pipe", "inherit"],
});
await new Promise((resolve, reject) => {
  let buf = "";
  server.stdout.on("data", (d) => {
    buf += d;
    if (buf.includes("Patina server on")) resolve();
  });
  server.on("exit", (c) => reject(new Error(`patina serve exited with ${c}`)));
  setTimeout(() => reject(new Error("patina serve did not start")), 30000);
});
const token = readFileSync(join(data, "local-token"), "utf8").trim();
async function api(method, path, body, kind = "application/json") {
  const r = await fetch(origin + "/api/v1" + path, {
    method,
    headers: { authorization: `Bearer ${token}`, "content-type": kind },
    body: body && JSON.stringify(body),
  });
  if (!r.ok) throw new Error(`${method} ${path}: ${r.status} ${await r.text()}`);
  return r.status === 204 ? null : r.json();
}
const signInCode = async () => (await api("POST", "/auth/sign-in-link")).path.split("#sign-in=")[1];

const damaged = join(data, "damaged.svs");
writeFileSync(damaged, blankTiles(readFileSync("guides/slides/demo-slide-1.svs")));

/// A project of its own for each behaviour, so none sees another's changes.
/// `also` names more slides to put in it. Each needs an image of its
/// own: a project takes one only once.
async function study(also = []) {
  const p = await api("POST", "/projects", { name: "My study" });
  const id = p.id ?? p.info?.id;
  const slides = {};
  for (const [name, uri] of [["H&E", "patina:demo"], ["Multiplex", "patina:demo-multiplex"], ["Damaged", damaged], ...also.map((name, i) => [name, `patina:synthetic?size=${4096 + 256 * i}x4096`])])
    slides[name] = (await api("POST", `/projects/${id}/slides`, { name, uri })).id;
  return { id, slides };
}

const args = ["--use-angle=swiftshader", "--enable-unsafe-swiftshader", "--ignore-gpu-blocklist"];
const browser = await chromium.launch({ args });
let failed = 0;
try {
  const queue = BEHAVIOURS.filter((b) => new RegExp(wanted).test(b.title));
  // Three at a time: drawing in software keeps a processor busy each.
  let detecting = false;
  const next = () => {
    const i = queue.findIndex((b) => !(b.wholeSlide && detecting));
    return i < 0 ? undefined : queue.splice(i, 1)[0];
  };
  await Promise.all([0, 1, 2].map(async () => {
    for (let b; (b = next()); ) {
      if (b.wholeSlide) detecting = true;
      if (!(await played(b))) failed++;
      if (b.wholeSlide) detecting = false;
    }
  }));
} finally {
  await browser.close();
  server.kill();
  for (const d of [web, data]) rmSync(d, { recursive: true, force: true });
}
if (failed) {
  console.error(`${failed} failed`);
  process.exitCode = 1;
}

async function played(b) {
  const context = await browser.newContext({ viewport: b.size ?? LAPTOP, hasTouch: !!b.touch });
  const page = await context.newPage();
  page.setDefaultTimeout(10000);
  const start = performance.now();
  let error = null;
  let ready = false;
  let late;
  try {
    await Promise.race([
      (async () => {
        const t = await tools(page, b.slide ?? "Multiplex", b.also);
        ready = true;
        await b.play(t);
      })(),
      new Promise((_, no) => (late = setTimeout(no, 90000, new Error("still not done after 90 s")))),
    ]);
  } catch (e) {
    error = e;
  }
  clearTimeout(late);
  const what = `${b.rule}: ${b.title} (${((performance.now() - start) / 1000).toFixed(0)} s)`;
  const kept = !error;
  // Not getting as far as the slide is never the gap that was meant.
  const right = b.gap && ready ? !kept : kept;
  if (error) await page.screenshot({ path: join(out, `behaviour-${b.title.replace(/\W+/g, "-")}.png`) }).catch(() => {});
  if (right) console.log(`${kept ? "ok " : "gap"} ${what}${kept ? "" : `, #${b.gap}: ${error.message.split("\n")[0]}`}`);
  else if (kept) console.error(`FAILED ${what}: holds now, so take out its gap (#${b.gap}), here and in docs/design.md`);
  else console.error(`FAILED ${what}: ${error.message}`);
  await context.close();
  return right;
}

/// The page with a slide open, and the ways to work it.
async function tools(page, slide, also) {
  const { id, slides } = await study(also);
  await page.goto(`${origin}/app/#sign-in=${await signInCode()}`);
  await page.getByRole("link", { name: /^My study/ }).first().waitFor({ timeout: 60000 });
  await page.goto(`${origin}/app/#/projects/${id}`);
  await page.getByRole("link", { name: slide }).click();
  const named = (id) => Object.keys(slides).find((n) => String(slides[n]) === String(id));
  const run = (command, a = {}) => page.evaluate(([c, a]) => window.patina.run(c, a), [command, a]);
  const until = async (what, fn, timeout = 10000) => {
    const end = Date.now() + timeout;
    while (Date.now() < end) {
      if (await fn().catch(() => false)) return;
      await page.waitForTimeout(100);
    }
    throw new Error(`not so after ${timeout / 1000} s: ${what}`);
  };
  const still = () => page.evaluate(() => window.patina.call("wait"));
  // The viewer's program takes long to start on a slow computer.
  const opened = async () => {
    await until("the slide is open", () => page.evaluate((id) => String(window.patina?.page?.()?.place?.slide) === id, String(slides[slide])), 60000);
    await still();
  };
  await opened();
  const button = (name) => page.getByRole("button", { name, exact: true }).first();
  const tabs = page.getByRole("navigation", { name: "Task" });
  const t = {
    page, run, until, still, button,
    project: { id, slides },
    /// One finger from one place on the screen to another, in `ms`; `hold`
    /// keeps it still at the end, for so long, before it is lifted.
    async finger([x0, y0], [x1, y1], { ms = 160, hold = 0 } = {}) {
      const cdp = await page.context().newCDPSession(page);
      // Each touch carries the time it was meant for: on a busy machine they
      // arrive late, and a swipe would count as a slow drag.
      const steps = 8, began = Date.now() / 1000;
      let at = 0;
      const touch = (type, ...touchPoints) => cdp.send("Input.dispatchTouchEvent", { type, touchPoints, timestamp: began + at / 1000 });
      await touch("touchStart", { x: x0, y: y0 });
      for (let k = 1; k <= steps; k++) {
        await page.waitForTimeout(ms / steps);
        at += ms / steps;
        await touch("touchMove", { x: x0 + ((x1 - x0) * k) / steps, y: y0 + ((y1 - y0) * k) / steps });
      }
      if (hold) await page.waitForTimeout(hold);
      at += hold;
      await touch("touchEnd");
      await cdp.detach();
      await page.waitForTimeout(80);
    },
    strip: (name) => page.locator(".strip").getByRole("button", { name }),
    async task(name) {
      const tab = tabs.getByRole("button", { name });
      // On a phone a second press folds the sheet.
      if ((await tab.getAttribute("aria-pressed")) !== "true") await tab.click();
    },
    /// Keep the server busy with a detection in another project.
    async detectElsewhere() {
      const other = await study();
      const job = await api("POST", `/projects/${other.id}/slides/${other.slides.Multiplex}/analysis`, { detector: "tiny-stardist", whole_slide: true });
      return job.id;
    },
    /// Put these on the slide, as another program's results come.
    async detections(features) {
      await api("PUT", `/projects/${id}/slides/${slides[slide]}/detections`, { type: "FeatureCollection", features }, "application/geo+json");
      await t.reload();
      await until("they are on the slide", () => page.evaluate((n) => window.patina.page().slide.detections === n, features.length), 20000);
    },
    /// What a person would notice.
    async look() {
      const [p, task, c] = [await page.evaluate(() => window.patina.page()), await tabs.locator('[aria-pressed="true"]').innerText(), await run("compare.state")];
      return {
        open: named(p.place?.slide),
        task: task.trim(),
        view: p.place?.view,
        tool: p.slide?.tool,
        annotations: p.slide?.annotations,
        undo: p.slide?.undo,
        redo: p.slide?.redo,
        cells: p.slide?.detections,
        panes: c.panes.map((x) => named(x.slide)),
        zooms: c.panes.map((x) => x.zoom),
      };
    },
    /// Draw a rectangle, `down` a part of the window below the first, which
    /// makes it `count` shapes.
    async draw({ down = 0, count = 1 } = {}) {
      await t.task("Annotate");
      // A click on the tool in hand puts it down.
      if ((await t.look()).tool !== "rectangle") await button("Rectangle").click();
      await until("the tool is in hand", async () => (await t.look()).tool === "rectangle");
      const box = await page.locator("#patina").boundingBox();
      const at = (x, y) => [box.x + box.width * x, box.y + box.height * y];
      await page.mouse.move(...at(0.5, 0.4 + down));
      await page.mouse.down();
      await page.mouse.move(...at(0.55, 0.45 + down), { steps: 5 });
      await page.mouse.move(...at(0.6, 0.5 + down), { steps: 5 });
      await page.mouse.up();
      await until("the shape is drawn", async () => (await t.look()).annotations === count);
    },
    /// Load the page again, as coming back another day does.
    async reload() {
      await page.reload();
      await opened();
    },
    /// The shapes as the server has them.
    async stored() {
      return (await api("GET", `/projects/${id}/slides/${slides[slide]}/annotations`)).features.features;
    },
    async compare() {
      await t.task("Compare");
      await page.getByLabel("Compare with").selectOption({ label: "H&E" });
      await until("two slides are up", async () => (await t.look()).panes.length === 2);
      await still();
    },
  };
  return t;
}

/// A square cell or tile, in GeoJSON.
function square(x, y, side, objectType, name) {
  const ring = [[x, y], [x + side, y], [x + side, y + side], [x, y + side], [x, y]];
  return { type: "Feature", geometry: { type: "Polygon", coordinates: [ring] }, properties: { objectType, ...(name && { classification: { name } }) } };
}

function nameOf(b) {
  return b.evaluate((e) => e.getAttribute("aria-label") || e.innerText.trim());
}

/// What breaks CTRL-3 (a name of its own, in words) or CTRL-4 (in reach)
/// among the controls on screen.
function controls(page, task) {
  return page.evaluate((task) => {
    const wrong = [];
    const seen = new Set();
    for (const e of document.querySelectorAll("button, a[href], input, select, textarea")) {
      if (!e.checkVisibility({ visibilityProperty: true, opacityProperty: true })) continue;
      const r = e.getBoundingClientRect();
      if (!r.width || !r.height || e.closest(".sr-only")) continue;
      const by = e.getAttribute("aria-labelledby");
      const name = (e.getAttribute("aria-label") || (by && document.getElementById(by)?.innerText) || e.labels?.[0]?.innerText || e.innerText || e.title || "").trim().replace(/\s+/g, " ");
      const what = `${task}: ${e.tagName.toLowerCase()} ${JSON.stringify(name)}`;
      if (!/[a-z0-9]/i.test(name)) wrong.push(`${task}: ${e.outerHTML.slice(0, 90)} has no name`);
      // Two of a kind in one part of the page need different names.
      const part = e.closest("section, header, nav, [aria-label]:not(button, input, select, a)");
      const key = `${[...document.querySelectorAll("*")].indexOf(part)} ${e.tagName} ${e.type} ${name}`;
      if (seen.has(key)) wrong.push(`${what} is there twice`);
      seen.add(key);
      // What scrolls can be brought into reach.
      let scrolls = false;
      for (let p = e.parentElement; p; p = p.parentElement) scrolls ||= /auto|scroll/.test(getComputedStyle(p).overflow);
      if (!scrolls && (r.left < -1 || r.top < -1 || r.right > innerWidth + 1 || r.bottom > innerHeight + 1)) wrong.push(`${what} is out of reach`);
    }
    return wrong;
  }, task);
}

/// A TIFF with the data of every tile set to zero: the file opens, and none
/// of its picture can be read.
function blankTiles(file) {
  const u16 = (at) => file.readUInt16LE(at), u32 = (at) => file.readUInt32LE(at);
  check(file.toString("latin1", 0, 2) === "II" && u16(2) === 42, "the demo slide is not the TIFF this expects");
  for (let ifd = u32(4); ifd; ) {
    const n = u16(ifd);
    const tag = {};
    for (let i = 0; i < n; i++) {
      const at = ifd + 2 + 12 * i;
      const [type, count] = [u16(at + 2), u32(at + 4)];
      const size = type === 3 ? 2 : 4;
      const from = count * size <= 4 ? at + 8 : u32(at + 8);
      if (u16(at) === 324 || u16(at) === 325) tag[u16(at)] = Array.from({ length: count }, (_, k) => (size === 2 ? u16(from + 2 * k) : u32(from + 4 * k)));
    }
    tag[324]?.forEach((at, k) => file.fill(0, at, at + tag[325][k]));
    ifd = u32(ifd + 2 + 12 * n);
  }
  return file;
}

function check(cond, what) {
  if (!cond) throw new Error(what);
}
function same(a, b, what) {
  check(JSON.stringify(a) === JSON.stringify(b), `${what}: ${JSON.stringify(a)}, then ${JSON.stringify(b)}`);
}
