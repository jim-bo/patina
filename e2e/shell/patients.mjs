// A project's patients in the browser: adding a table from a file, the
// Summary tab's charts and survival with one filter across the tabs, the
// Patients tab, a patient's page with scans and slides, undo, and the patients
// of all projects together. At laptop and phone sizes. The patients are made
// up.
//
//   (cd crates/patina-app && trunk build --release)
//   (cd web-shell && npm ci && npm run build)
//   node e2e/shell/patients.mjs [target/debug/patina-server] [crates/patina-app/dist] [web-shell/dist]
//
// Writes screenshots to e2e-out/patients-*.png.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { cpSync, mkdirSync, mkdtempSync, readFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createRequire } from "node:module";
import { freePort } from "../port.mjs";

const { chromium } = createRequire(import.meta.url)("playwright");
const bin = process.argv[2] || "target/debug/patina-server";
const dist = process.argv[3] || "crates/patina-app/dist";
const shellDist = process.argv[4] || "web-shell/dist";
const out = "e2e-out";
mkdirSync(out, { recursive: true });
const web = mkdtempSync(join(tmpdir(), "patina-shell-web-"));
cpSync(dist, web, { recursive: true });
cpSync(shellDist, join(web, "shell"), { recursive: true });
const PASSWORD = "a-good-password";
const data = mkdtempSync(join(tmpdir(), "patina-patients-"));

// ---- 60 made-up patients ----
const N = 60;
const pad = (i) => String(i).padStart(3, "0");
const STAGES = ["Stage I", "Stage IIA", "Stage IIIA", "Stage IIIB", "Stage IV"];
const patients = Array.from({ length: N }, (_, i) => {
  const stage = i % 10 === 9 ? "" : STAGES[(i * 7) % 5];
  const dead = stage.startsWith("Stage I") && !stage.includes("II") && !stage.includes("IV") ? i % 9 === 0 : i % 2 === 0;
  return { id: `DEMO-${pad(i)}`, age: 38 + ((i * 17) % 45), sex: i % 3 ? "Female" : "Male", stage, dead, days: 90 + ((i * 397) % 3200) };
});
// One is in the table and not in the project.
const table = ["Patient,Full name,Age,Sex,AJCC stage,Vital status,Follow-up days,Ward", ...[...patients, { id: "DEMO-999", age: 50, sex: "Male", stage: "Stage I", days: 10 }].map((p) => [p.id, `Name ${p.id}`, p.age, p.sex, p.stage, p.dead ? "Dead" : "Alive", p.days, "B2"].join(","))].join("\n");
const uuid = (i) => `00000000-0000-4000-8000-${String(i).padStart(12, "0")}`;

const run = (...args) =>
  new Promise((resolve, reject) => {
    const p = spawn(bin, ["--data", data, ...args], { env: { ...process.env, PATINA_PASSWORD: PASSWORD }, stdio: ["ignore", "ignore", "inherit"] });
    p.on("exit", (c) => (c === 0 ? resolve() : reject(new Error(`${args.join(" ")}: ${c}`))));
  });
for (const login of ["ann", "ben"]) await run("user", "add", login, "--name", login);
await run("group", "add", "lab", "--level", "read-only");
for (const login of ["ann", "ben"]) await run("group", "member", "lab", login);
const port = await freePort();
const origin = `http://127.0.0.1:${port}`;
const server = spawn(bin, ["--data", data, "--web", web, "--addr", `127.0.0.1:${port}`, "--name", "E2E Lab"], { stdio: ["ignore", "pipe", "inherit"] });
await new Promise((resolve, reject) => {
  server.stdout.on("data", (d) => String(d).includes("Patina server on") && resolve());
  server.on("exit", (c) => reject(new Error(`patina-server exited with ${c}`)));
  setTimeout(() => reject(new Error("patina-server did not start")), 30000);
});
let token;
const call = async (method, path, body) => {
  const r = await fetch(`${origin}/api/v1${path}`, { method, headers: { "content-type": "application/json", ...(token && { authorization: `Bearer ${token}` }) }, body: JSON.stringify(body) });
  if (!r.ok) throw new Error(`${path}: ${r.status} ${await r.text()}`);
  return r.json();
};
token = (await call("POST", "/auth/login", { login: "ann", password: PASSWORD, client: "e2e" })).token;
const { id } = await call("POST", "/projects", { name: "Lung cancer", description: "Made-up patients", group: "lab" });
const added = await call("POST", `/projects/${id}/slides/register`, { source: "catalog:demo-ct", slides: patients.map((p, i) => ({ path: `patina:synthetic?size=${1024 + i * 4}x1024`, name: `${p.id} H&E`, case: p.id })) });
assert.equal(added.added, N, JSON.stringify(added).slice(0, 300));
// Every other patient has a CT, of a public study.
await call("PUT", `/projects/${id}/scans/demo-ct`, {
  catalog: "demo-ct", title: "Demo CT",
  scans: patients.filter((_, i) => i % 2 === 0).map((p, i) => ({ key: `idc:${uuid(i)}`, case: p.id, name: "Chest with contrast", modality: "CT", images: 120 })),
});

const browser = await chromium.launch({ args: ["--use-angle=swiftshader", "--enable-unsafe-swiftshader", "--ignore-gpu-blocklist"] });
const LAPTOP = { width: 1280, height: 800 };
const PHONE = { width: 390, height: 844 };
const errors = [];
let last;

/// `login` signed in, at `hash`.
async function as(login, hash = "#/", viewport = LAPTOP) {
  const context = await browser.newContext({ viewport, hasTouch: viewport === PHONE, permissions: ["clipboard-read", "clipboard-write"] });
  const page = await context.newPage();
  page.setDefaultTimeout(10000);
  page.on("pageerror", (e) => errors.push(`${login}: ${e}`));
  const r = await context.request.post(`${origin}/api/v1/auth/session`, { headers: { "x-patina-csrf": "1" }, data: { login, password: PASSWORD, client: "e2e" } });
  assert.ok(r.ok(), await r.text());
  await page.goto(`${origin}/app/${hash}`);
  last = page;
  return page;
}
const box = (page) => page.getByRole("dialog");
const says = (page, text) => page.getByText(text).first().waitFor({ timeout: 15000 });
/// Nothing is wider than the window.
async function fits(page, what) {
  const over = await page.evaluate(() => {
    const d = document.querySelector("dialog[open]");
    return [document.documentElement.scrollWidth - innerWidth, d ? d.scrollWidth - d.clientWidth : 0];
  });
  assert.deepEqual(over.map((n) => Math.max(0, n)), [0, 0], `${what} fits`);
}
const step = (text) => console.log(`ok  ${text}`);

const shot = (page, name) => page.screenshot({ path: `${out}/patients-${name}.png`, fullPage: true });
const count = (page) => page.locator(".who strong");
const counts = async (page, text) => {
  await page.waitForFunction((t) => document.querySelector(".who strong")?.innerText.trim() === t, text, { timeout: 15000 }).catch(() => {});
  assert.equal((await count(page).innerText()).trim(), text);
};
const chart = (page, name) => page.getByRole("region", { name, exact: true });
const ofStage = (...stages) => patients.filter((p) => stages.includes(p.stage)).length;

try {
  const project = `#/projects/${id}`;
  const page = await as("ann", `${project}/summary`);

  // ---- nothing known yet ----
  await says(page, "No patient data yet");
  await page.getByText("60 patients", { exact: false }).first().waitFor();
  await shot(page, "empty");
  await page.getByRole("button", { name: "Import a file…" }).click();
  await page.getByLabel("File").setInputFiles({ name: "follow-up.csv", mimeType: "text/csv", buffer: Buffer.from(table) });
  await says(page, "60 of 61 patients");
  await says(page, "Left out, as they may identify a person: Full name");
  assert.ok(await box(page).getByRole("checkbox", { name: /AJCC stage is Stage group/ }).isChecked());
  await box(page).getByLabel("Another column").selectOption("Follow-up days");
  await box(page).getByLabel("The field it is").selectOption("survival-days");
  await box(page).getByRole("button", { name: "Match" }).click();
  await box(page).getByRole("checkbox", { name: /Follow-up days is Survival/ }).waitFor();
  await fits(page, "the import");
  await shot(page, "import");
  await box(page).getByRole("button", { name: "Import" }).click();
  await counts(page, "60 patients");
  step("a file is imported after saying what it holds, without the names in it");
  // Issue 1153: the 61st has no image, so nothing here counts them.
  const none = (who = "1 patient") => says(page, `${who} in follow-up has no slide or scan here and is not counted: DEMO-999.`);
  await none();
  await page.getByRole("link", { name: "Patients", exact: true }).click();
  await none();
  await page.getByPlaceholder("Find a patient by name").fill("999");
  await counts(page, "0 of 60 patients");
  await none("1 patient with such a name");
  await shot(page, "no-image");
  await page.getByPlaceholder("Find a patient by name").fill("demo-004");
  await counts(page, "1 of 60 patients");
  await page.locator("[role=note]").waitFor({ state: "detached" });
  await page.getByRole("button", { name: "Show all patients" }).click();
  await page.getByRole("link", { name: "Summary", exact: true }).click();
  await chart(page, "Stage group").waitFor();
  step("a patient of the table without an image is named, and found by a search");

  // ---- the summary ----
  const stage = chart(page, "Stage group");
  const bars = await stage.getByRole("button").evaluateAll((b) => b.map((x) => x.getAttribute("aria-label")));
  assert.deepEqual(bars, [
    `Stage I: ${ofStage("Stage I")} patients`,
    `Stage II: ${ofStage("Stage IIA")} patients`,
    `Stage III: ${ofStage("Stage IIIA", "Stage IIIB")} patients`,
    `Stage IV: ${ofStage("Stage IV")} patients`,
    `Not stated: ${ofStage("")} patients`,
  ]);
  const survival = chart(page, "Overall survival");
  await survival.getByLabel("Compare by").selectOption({ label: "Stage group" });
  await survival.getByText("Log-rank").waitFor();
  assert.equal(await survival.locator(".legend li").count(), 4);
  await survival.locator("svg").hover({ position: { x: 300, y: 80 } });
  await survival.getByText(/^At \d/).waitFor();
  await shot(page, "summary");
  await stage.getByRole("button", { name: /^Stage III:/ }).click();
  const three = ofStage("Stage IIIA", "Stage IIIB");
  await counts(page, `${three} of 60 patients`);
  await survival.getByLabel("Compare by").selectOption("group");
  await survival.locator(".legend").getByText("Everyone else").waitFor();
  await stage.getByRole("button", { name: /^Stage IV:/ }).click();
  await counts(page, `${three + ofStage("Stage IV")} of 60 patients`);
  await shot(page, "filtered");
  await stage.getByRole("button", { name: /^Stage IV:/ }).click();
  await counts(page, `${three} of 60 patients`);
  // A histogram: a bar, then the range up to another.
  const age = chart(page, "Age").getByRole("group").getByRole("button");
  await age.nth(1).click();
  await page.getByRole("button", { name: /^Drop the filter Age/ }).click();
  await counts(page, `${three} of 60 patients`);
  step("a bar filters, and survival is compared by a field or with everyone else");

  // ---- the same filter on the other tabs ----
  await page.getByRole("link", { name: "Images", exact: true }).click();
  await counts(page, `${three} of 60 patients`);
  await page.waitForFunction((n) => document.querySelectorAll("section.patient").length === n, three);
  await page.getByRole("link", { name: "Patients", exact: true }).click();
  await page.waitForFunction((n) => document.querySelectorAll("tbody tr").length === n, three);
  await page.getByRole("button", { name: /^Age/ }).click();
  await page.getByRole("columnheader", { name: /Age ↑/ }).waitFor();
  const ages = () => page.locator("tbody tr").evaluateAll((rows, at) => rows.map((r) => Number(r.children[at].innerText)), 2);
  await page.waitForFunction(() => { const a = [...document.querySelectorAll("tbody tr")].map((r) => Number(r.children[2].innerText)); return a.every((n, i) => !i || a[i - 1] <= n); });
  assert.equal((await ages())[0], Math.min(...patients.filter((p) => p.stage.startsWith("Stage III")).map((p) => p.age)));
  await shot(page, "table");
  await page.getByRole("button", { name: "Show all patients" }).click();
  await counts(page, "60 patients");
  await page.getByRole("button", { name: "Show 10 more" }).click();
  await page.waitForFunction(() => document.querySelectorAll("tbody tr").length === 60);
  await page.getByPlaceholder("Find a patient by name").fill("demo-004");
  await counts(page, "1 of 60 patients");
  step("the filter goes along to the images and the patients, which sort");

  // ---- a patient ----
  await page.getByRole("link", { name: "DEMO-004" }).click();
  await page.getByRole("heading", { name: "1 scan and 1 slide" }).waitFor();
  await says(page, "Stage IIIB");
  assert.equal(await page.locator(".tile.scan").getAttribute("href"), `${project}/scans/${uuid(2)}`);
  await page.getByText("As published", { exact: true }).waitFor();
  await page.locator("details summary").click();
  await page.getByRole("cell", { name: "B2" }).waitFor();
  assert.equal(await page.getByText("Name DEMO").count(), 0, "a name was left out");
  await page.waitForTimeout(500);
  await shot(page, "patient");
  await page.getByRole("link", { name: "All patients" }).click();
  await counts(page, "1 of 60 patients");
  // Its address opens it too, with nothing read before.
  const direct = await as("ben", `${project}/patients/DEMO-004?study=demo-ct`);
  await direct.getByRole("heading", { name: "1 scan and 1 slide" }).waitFor();
  await direct.close();
  step("a patient has their scans, slides and the table's own words");

  // ---- undo ----
  await page.getByRole("button", { name: "Show all patients" }).click();
  await page.getByRole("button", { name: "Patient data…" }).click();
  await box(page).getByRole("button", { name: "Remove follow-up" }).click();
  await says(page, "No tables yet.");
  await box(page).getByRole("button", { name: "Close" }).click();
  await says(page, "No patient data yet");
  await page.getByRole("button", { name: "Undo", exact: true }).first().click();
  await counts(page, "60 patients");
  step("removing a table is undone");

  // ---- measured numbers ----
  // As a server keeps them: DEMO-000's scan has two series, and a person
  // checked every third outline.
  const scanned = patients.filter((_, i) => i % 2 === 0);
  const liver = (p, i, series) => ({ patient: p.id, values: [`idc:${uuid(i)}`, `1.2.${series}`, "Patina's model", i % 3 ? "no" : "yes", String(1_100_000 + ((i * 370_123) % 900_000) + series * 1000.5), String(45 + (i % 20) + 0.2512345)] });
  await call("PUT", `/projects/${id}/clinical/features-ct-liver`, {
    id: "features-ct-liver", name: "Liver on CT: features", level: "patient", origin: { from: "Measured by Patina on the project's scans" },
    headers: ["Scan", "Series", "Outlined by", "Outline checked by a person", "shape_volume", "intensity_mean"],
    rows: [...scanned.map((p, i) => liver(p, i, 1)), liver(scanned[0], 0, 2)],
    measured: { by: "Patina", version: "1.0", scan_column: "Scan", outlines_column: "Outlined by", checked_column: "Outline checked by a person", units: { shape_volume: "mm³", intensity_mean: "HU" } },
  });
  await page.goto(`${origin}/app/#/`);
  await page.goto(`${origin}/app/${project}/summary`);
  await page.reload();
  await page.getByLabel("Add a measurement").selectOption({ label: "Volume, mm³" });
  const volume = chart(page, "Volume, Liver on CT");
  await volume.getByText("Measured by Patina 1.0 on 31 scans. Outline checked by a person: 11 of 31. 1 patient has more than one, and counts under each value.").waitFor();
  await volume.getByRole("button", { name: "Not measured: 30 patients" }).waitFor();
  const plot = chart(page, "Patient by patient");
  await plot.getByText("30 patients with both. There are 31 dots, one for each scan or slide.").waitFor();
  assert.equal(await plot.locator("svg a").count(), 31);
  await shot(page, "measured");
  await volume.getByRole("group").getByRole("button").first().click();
  await page.getByRole("button", { name: /^Drop the filter Volume, Liver on CT: 1,[0-9]00,000 to under/ }).click();
  await counts(page, "60 patients");
  await page.getByRole("link", { name: "Patients", exact: true }).click();
  await page.getByRole("button", { name: /^Volume, Liver on CT/, exact: false }).last().click();
  await page.getByRole("columnheader", { name: /Volume, Liver on CT ↑/ }).waitFor();
  await page.getByRole("cell", { name: "1,101,000; 1,102,001" }).waitFor();
  // Issue 1139: the list tells those that nobody checked from the others.
  const beside = (one) => one.locator("tbody td").filter({ hasText: /^1,471,12\d\s*not checked$/ });
  await beside(page).waitFor();
  assert.equal(await page.getByRole("cell", { name: "1,101,000; 1,102,001", exact: true }).count(), 1, "those a person checked say nothing");
  await page.getByText("“Not checked”: no person has checked the outline or the cells", { exact: false }).waitFor();
  await shot(page, "measured-table");
  await page.setViewportSize(PHONE);
  await beside(page).scrollIntoViewIfNeeded();
  await shot(page, "measured-table-phone");
  await fits(page, "the patients' measured numbers on a phone");
  await page.setViewportSize(LAPTOP);
  const [file] = await Promise.all([page.waitForEvent("download"), page.getByRole("button", { name: "Save as a table (CSV)" }).click()]);
  const lines = readFileSync(await file.path(), "utf8").trim().split("\n");
  assert.ok(lines[0].includes('"Volume, Liver on CT (mm³)"') && lines[0].includes("Outline checked") === false, lines[0]);
  assert.equal(lines.length, 1 + 61, "a row for each patient, and one more for the second series");
  await page.getByLabel("Only what a person checked").check();
  await page.waitForFunction(() => ![...document.querySelectorAll("tbody td")].some((d) => d.innerText.includes("1,471,")));
  // Issue 1038: what nobody checked was measured all the same.
  const cell = page.locator("tbody td").getByText("not checked", { exact: true });
  await page.waitForFunction(() => [...document.querySelectorAll("tbody td")].some((d) => d.innerText === "not checked"));
  await page.getByRole("button", { name: "Show 10 more" }).click();
  await page.waitForFunction(() => document.querySelectorAll("tbody tr").length === 60);
  assert.equal(await cell.count(), scanned.filter((_, i) => i % 3).length);
  await page.getByText("“Not checked” was measured, but no person checked it", { exact: false }).waitFor();
  await shot(page, "not-checked");
  await page.getByRole("link", { name: "Summary", exact: true }).click();
  await volume.getByRole("button", { name: "Not measured, or not checked: 50 patients" }).waitFor();
  await page.getByRole("link", { name: "Patients", exact: true }).click();
  await page.getByRole("button", { name: "Stop showing Volume, Liver on CT" }).click();
  await page.getByRole("columnheader", { name: /Volume/ }).waitFor({ state: "detached" });
  await page.goto(`${origin}/app/${project}/patients/DEMO-000?study=demo-ct`);
  await page.getByRole("heading", { name: "Measured", exact: true }).waitFor();
  // Issue 965: the scan goes by its name, not its key, and opens.
  await page.getByText("Liver on CT: features").first().click();
  const measuredOn = page.locator("details[open] td a").first();
  assert.doesNotMatch(await measuredOn.innerText(), /idc:/);
  assert.match(await measuredOn.getAttribute("href"), /^#\/projects\/.+\/scans\//);
  // Issue 1128: a number is rounded as in the list of patients.
  assert.equal(await page.locator("details[open]").first().getByRole("row", { name: /^intensity_mean/ }).getByRole("cell").innerText(), "45.3");
  step("measured numbers are charted, plotted, listed for each scan and saved");

  // ---- several rows for one patient ----
  await call("PUT", `/projects/${id}/clinical/tests`, {
    id: "tests", name: "Molecular tests", level: "patient", origin: { from: "https://example.org/tests.csv", page: "https://example.org/tests", licence: "CC BY 4.0", citation: "Someone 2020" },
    headers: ["Method", "Gene", "Result"], rows: ["KRAS", "NRAS", "BRAF"].map((g, i) => ({ patient: "DEMO-000", values: ["Sequencing", g, i ? "negative" : "positive"] })),
  });
  await page.reload();
  const tests = page.locator("details").filter({ hasText: "Molecular tests" });
  await tests.first().waitFor();
  assert.equal(await tests.count(), 1, "one entry for the table");
  await tests.locator("summary").getByText("3 rows").click();
  const byRow = tests.getByRole("region", { name: "Molecular tests, row by row" });
  assert.deepEqual(await byRow.locator("tr").allInnerTexts(), ["Gene\tResult", "KRAS\tpositive", "NRAS\tnegative", "BRAF\tnegative"]);
  await tests.getByRole("rowheader", { name: "Method" }).waitFor();
  assert.equal(await tests.locator("p").innerText(), "CC BY 4.0 · Source · Cite: Someone 2020");
  await fits(page, "a patient with several rows");
  // Issue 1128: published numbers stay as published, but for what a
  // computer's arithmetic left behind.
  await call("PUT", `/projects/${id}/clinical/sizes`, {
    id: "sizes", name: "Sizes", level: "patient", origin: { from: "https://example.org/sizes.csv" },
    headers: ["Size", "Ratio"], rows: [["12.340000000000001", "1.23456789"]].map((values) => ({ patient: "DEMO-000", values })),
  });
  await page.reload();
  const sizes = page.locator("details").filter({ hasText: "Sizes" });
  await sizes.locator("summary").click();
  assert.deepEqual(await sizes.locator("td").allInnerTexts(), ["12.34", "1.23456789"]);
  step("the rows a table has for one patient are one entry");

  // ---- treatments (issue 1031) ----
  await call("POST", `/projects/${id}/patient-data/import`, {
    name: "Diagnoses", text: ["Patient,Prior treatment", ...patients.slice(0, 2).map((p) => `${p.id},no`)].join("\n"),
    columns: [{ source: "Prior treatment", field: "prior-treatment" }],
  });
  await call("PUT", `/projects/${id}/clinical/treatments`, {
    id: "treatments", name: "Treatments given", level: "patient", origin: { from: "https://example.org/treatments.csv" },
    headers: ["Treatment type", "Agents"],
    rows: [["Chemotherapy", "Oxaliplatin"], ["Chemotherapy", "Bevacizumab"]].map((values) => ({ patient: "DEMO-000", values })).concat([{ patient: "DEMO-001", values: ["Not Reported", ""] }]),
  });
  for (const [who, viewport] of [["laptop", LAPTOP], ["phone", PHONE]]) {
    const one = await as("ben", `${project}/patients/DEMO-000?study=demo-ct`, viewport);
    await one.locator("dl div").filter({ hasText: "Treatment before surgery or sampling" }).getByText("Says nothing about later treatment").waitFor();
    const listed = one.getByRole("button", { name: "Listed in Treatments given" });
    await listed.waitFor();
    await fits(one, `treatments on a ${who}`);
    await shot(one, `treatments-${who}`);
    await listed.click();
    const row = one.locator("details[open]").getByRole("cell", { name: "Bevacizumab" });
    await row.waitFor();
    const seen = await row.evaluate((e) => { const r = e.getBoundingClientRect(); return r.top >= 0 && r.bottom <= innerHeight; });
    assert.ok(seen, "the table of treatments is in view once asked for");
    // A table that names no treatment is no treatment.
    await one.goto(`${origin}/app/${project}/patients/DEMO-001?study=demo-ct`);
    await one.getByText("Treatments given").first().waitFor();
    await one.getByText("Says nothing about later treatment").waitFor();
    assert.equal(await one.getByRole("button", { name: /^Listed in/ }).count(), 0);
    await one.close();
  }
  step("a patient's page points to the treatments a table lists");

  // ---- a published table wider than the phone (issue 1072) ----
  await call("PUT", `/projects/${id}/clinical/courses`, {
    id: "courses", name: "Courses of treatment", level: "patient", origin: { from: "https://example.org/courses.csv" },
    headers: ["Treatment type", "Agents", "Start day", "End day"],
    rows: [["Chemotherapy", "Oxaliplatin and fluorouracil", "31", "120"], ["Radiation therapy, external beam", "", "140", "171"]].map((values) => ({ patient: "DEMO-000", values })),
  });
  for (const [who, viewport] of [["laptop", LAPTOP], ["phone", PHONE]]) {
    const one = await as("ben", `${project}/patients/DEMO-000?study=demo-ct`, viewport);
    await one.locator("summary").filter({ hasText: "Courses of treatment" }).click();
    const table = one.getByRole("region", { name: "Courses of treatment, row by row" });
    await table.waitFor();
    const more = one.getByText(/^More to the (right|left):/);
    if (who === "phone") {
      await more.filter({ hasText: /^More to the right: .*End day$/ }).waitFor({ timeout: 3000 });
      await shot(one, "wide-table-phone");
      await table.evaluate((e) => (e.scrollLeft = e.scrollWidth));
      await more.filter({ hasText: /^More to the left: Treatment type/ }).waitFor({ timeout: 3000 });
    } else assert.equal(await more.count(), 0, "a table that fits says nothing");
    await fits(one, `a wide table on a ${who}`);
    await one.close();
  }
  step("a table wider than the phone says what is out of sight");

  // ---- the cells on the slides ----
  // As Patina stores them (version 3): the first 40 slides have cells, 10
  // of those no outline of the tumour.
  const slides = await call("GET", `/projects/${id}/slides`);
  const cells = (n) => {
    const u32 = (v) => { const b = Buffer.alloc(4); b.writeUInt32LE(v); return b; };
    const text = (t) => (t == null ? u32(0xffffffff) : Buffer.concat([u32(Buffer.byteLength(t)), Buffer.from(t)]));
    const ring = (pts) => Buffer.concat([u32(pts.length), Buffer.from(new Float32Array(pts.flat()).buffer)]);
    const one = (k) => {
      const [x, y] = [20 + (k % 40) * 20, 20 + Math.floor(k / 40) * 20];
      const at = Buffer.alloc(8);
      at.writeUInt32LE(k + 1);
      return Buffer.concat([at, text(k % 5 < 1 + (n % 4) ? "Lymphocyte" : "Tumor cell"), text(null), ring([[x, y], [x + 8, y], [x, y + 8]]), ring([])]);
    };
    const run = { model: "Made-up model", region: [0, 0, 4096, 1024] };
    return Buffer.concat([Buffer.from("PDET"), u32(3), u32(0), u32(n), ...Array.from({ length: n }, (_, k) => one(k)), text(JSON.stringify([run])), text(null), text(null)]);
  };
  const at = (p) => slides.find((s) => s.name.startsWith(p.id));
  await Promise.all(patients.slice(0, 40).map(async (p, i) => {
    const path = `${origin}/api/v1/projects/${id}/slides/${at(p).id}`;
    const auth = { authorization: `Bearer ${token}` };
    const r = await fetch(`${path}/detections`, { method: "PUT", headers: { ...auth, "content-type": "application/octet-stream" }, body: cells(100 + ((i * 137) % 900)) });
    assert.ok(r.ok, await r.text());
    if (i < 10) return;
    const outline = { type: "Feature", id: `tumour-${i}`, geometry: { type: "Polygon", coordinates: [[[0, 0], [1000, 0], [1000, 500], [0, 500], [0, 0]]] }, properties: { objectType: "annotation", classification: { name: "Tumor" } } };
    await call("PUT", `/projects/${id}/slides/${at(p).id}/annotations`, { features: { type: "FeatureCollection", features: [outline] }, base_revision: 0 });
  }));
  await page.goto(`${origin}/app/${project}/summary`);
  await page.reload();
  await page.getByRole("button", { name: "Patient data…" }).click();
  await box(page).getByRole("button", { name: "Count cells on slides…" }).click();
  await box(page).getByLabel("Which cells").selectOption({ label: "Only those in outlines of Tumor" });
  await shot(page, "cells");
  await box(page).getByRole("button", { name: "Count", exact: true }).click();
  await box(page).getByText("Counted the cells of 30 slides.").waitFor({ timeout: 60000 });
  await box(page).getByText("30 slides left out").click();
  await box(page).getByText("nothing on it is outlined as Tumor").first().waitFor();
  await shot(page, "cells-counted");
  await box(page).getByRole("button", { name: "Close" }).click();
  await page.getByLabel("Measured on").selectOption({ label: "Cells in outlines of Tumor" });
  await page.getByLabel("Add a measurement").selectOption({ label: "Lymphocyte: density, per mm²" });
  await chart(page, "Lymphocyte: density, Cells in outlines of Tumor").getByText("on 30 slides. Cells checked by a person: 0 of 30.", { exact: false }).waitFor();
  await page.getByLabel("Add a measurement").selectOption({ label: "Lymphocyte: share of cells, %" });
  await page.waitForTimeout(500);
  await fits(page, "cell numbers on the summary");
  await shot(page, "cells-summary");
  await page.getByRole("button", { name: "Undo", exact: true }).first().click();
  await page.getByLabel("Measured on").waitFor({ state: "detached" });
  await page.getByRole("button", { name: "Redo", exact: true }).click();
  await page.getByLabel("Measured on").waitFor();
  step("cells on slides are counted in outlines and charted, and that can be undone");
  // Issue 1152: the cells of a slide are other ones now.
  const changed = patients[12];
  const other12 = await fetch(`${origin}/api/v1/projects/${id}/slides/${at(changed).id}/detections`, { method: "PUT", headers: { authorization: `Bearer ${token}`, "content-type": "application/octet-stream" }, body: cells(50) });
  assert.ok(other12.ok, await other12.text());
  await page.goto(`${origin}/app/${project}/patients`);
  await page.reload();
  const old = page.getByText("Cells in outlines of Tumor: the cells on 1 slide have changed since they were counted.");
  await old.waitFor();
  await page.getByLabel("Measured on").selectOption({ label: "Cells in outlines of Tumor" });
  await page.getByLabel("Add a measurement").selectOption({ label: "Lymphocyte: share of cells, %" });
  const row = page.getByRole("row", { name: new RegExp(changed.id) });
  await row.getByText("counted before cells changed").waitFor();
  assert.equal(await page.locator("tbody").getByText("counted before cells changed").count(), 1);
  await shot(page, "cells-changed");
  const [saved] = await Promise.all([page.waitForEvent("download"), page.getByRole("button", { name: "Save as a table (CSV)" }).click()]);
  const [top, ...rest] = readFileSync(await saved.path(), "utf8").trim().split("\n");
  const since = top.replaceAll(/"[^"]*"/g, (q) => q.replaceAll(",", ";")).split(",").findIndex((h) => h.includes("cells changed since"));
  assert.ok(since > 0, top);
  assert.equal(rest.filter((l) => l.includes(",yes")).length, 1, "the file says so of one slide");
  // Nobody checked any of these numbers: the column stays and says so.
  await page.getByLabel("Only what a person checked").check();
  await page.getByText("No person has checked any of these: Lymphocyte: share of cells, Cells in outlines of Tumor.").waitFor();
  await page.getByRole("columnheader", { name: /Lymphocyte: share of cells/ }).waitFor();
  await row.getByText("not checked", { exact: true }).waitFor();
  await shot(page, "none-checked");
  await page.getByLabel("Only what a person checked").uncheck();
  await page.goto(`${origin}/app/${project}/patients/${changed.id}?study=demo-ct`);
  await page.locator("summary").filter({ hasText: "counted before the cells changed" }).click();
  await says(page, "The cells on this slide have changed since they were counted.");
  await page.goto(`${origin}/app/${project}/patients`);
  await old.waitFor();
  await page.getByRole("button", { name: "Count again" }).click();
  await old.waitFor({ state: "detached", timeout: 30000 });
  await page.waitForFunction(() => !document.querySelector("tbody")?.innerText.includes("counted before"));
  while (await page.getByRole("button", { name: /^Stop showing Lymphocyte/ }).count()) await page.getByRole("button", { name: /^Stop showing Lymphocyte/ }).first().click();
  step("numbers counted from cells that have changed since say so, and can be counted again");

  // ---- all projects ----
  // Another study, and the first ten patients of the one above once more.
  const other = Array.from({ length: 12 }, (_, i) => ({ id: `OTHER-${pad(i)}`, age: 40 + i * 3, stage: i % 2 ? "Stage III" : "Stage I" }));
  const second = (await call("POST", "/projects", { name: "Second look", description: "Made-up patients", group: "lab" })).id;
  const add = (source, list, from) => call("POST", `/projects/${second}/slides/register`, { source, slides: list.map((p, i) => ({ path: `patina:synthetic?size=${from + i * 4}x1024`, name: `${p.id} H&E`, case: p.id })) });
  await add("catalog:demo-ct", patients.slice(0, 10), 2048);
  await add("catalog:demo-other", other, 4096);
  await call("POST", `/projects/${second}/patient-data/import`, {
    name: "Ages", text: ["id,Age,Stage", ...other.map((p) => `${p.id},${p.age},${p.stage}`)].join("\n"), study: ["demo-other"],
    columns: [{ source: "Age", field: "age" }, { source: "Stage", field: "stage" }],
  });
  await call("POST", "/projects", { name: "Nothing known", description: "", group: "lab" });
  await page.goto(`${origin}/app/#/projects`);
  await page.getByRole("link", { name: "Patients in all projects" }).click();
  await counts(page, "72 patients");
  await says(page, "2 projects with patient data, and 1 without");
  await chart(page, "Study").getByRole("button", { name: "demo-ct: 60 patients" }).waitFor();
  await chart(page, "Overall survival").getByLabel("Compare by").selectOption({ label: "Study" });
  await shot(page, "all-summary");
  await chart(page, "Stage group").getByRole("button", { name: /^Stage III:/ }).click();
  const both = three + 6;
  await counts(page, `${both} of 72 patients`);
  await page.getByRole("link", { name: "Patients", exact: true }).click();
  await page.waitForFunction((n) => document.querySelectorAll("tbody tr").length === n, both);
  const shared = page.getByRole("row", { name: /DEMO-004/ });
  await shared.getByRole("link", { name: "Second look" }).waitFor();
  await shot(page, "all-table");
  await page.getByRole("link", { name: "OTHER-001" }).click();
  await page.getByRole("heading", { name: "1 slide" }).waitFor();
  assert.ok(page.url().endsWith(`#/projects/${second}/patients/OTHER-001?study=demo-other`), page.url());
  await page.goBack();
  await counts(page, `${both} of 72 patients`);
  await page.getByRole("button", { name: "Show all patients" }).click();
  await chart(page, "Study").waitFor({ state: "detached" });
  await page.getByRole("link", { name: "Summary", exact: true }).click();
  await chart(page, "Study").getByRole("button", { name: /^demo-other:/ }).click();
  await counts(page, "12 of 72 patients");
  step("the patients of all projects are searched together, and a shared one is counted once");

  // ---- images of no patient (issue 1037) ----
  await call("POST", `/projects/${id}/slides/register`, { slides: [1, 2].map((i) => ({ path: `patina:synthetic?size=${8000 + i * 4}x1024`, name: `Loose ${i}` })) });
  for (const [who, login, viewport] of [["laptop", "ann", LAPTOP], ["phone", "ben", PHONE]]) {
    const one = await as(login, `${project}/summary`, viewport);
    await one.getByText("2 slides have no patient and are not counted here.").waitFor();
    await chart(one, "Stage group").getByRole("button", { name: /^Stage III:/ }).click();
    await one.getByRole("link", { name: "Patients", exact: true }).click();
    await one.getByText("2 slides have no patient and are not counted here.").waitFor();
    await fits(one, `images of no patient on a ${who}`);
    await shot(one, `no-patient-${who}`);
    await one.getByRole("button", { name: "Show them" }).click();
    // The filter that was on would hide them.
    await one.waitForFunction(() => document.querySelectorAll(".grid .tile").length === 2);
    assert.deepEqual((await one.locator(".grid .tile .name").allInnerTexts()).map((t) => t.split("\n")[0]).sort(), ["Loose 1", "Loose 2"]);
    await fits(one, `the images of no patient on a ${who}`);
    await shot(one, `no-patient-images-${who}`);
    await one.getByRole("button", { name: "Show all images" }).click();
    await one.waitForFunction(() => document.querySelectorAll(".grid .tile").length > 2);
    // Issue 1070: they are no 61st patient.
    await one.getByRole("button", { name: "Show the images without a patient", exact: true }).click();
    await one.getByRole("region", { name: "Images", exact: true }).getByText("Loose 1").waitFor();
    await one.close();
  }
  step("images that name no patient are counted and shown");

  // ---- one name in two studies (issue 1071) ----
  const twice = (await call("POST", "/projects", { name: "Two sources", description: "Made-up patients", group: "lab" })).id;
  for (const [source, width] of [["catalog:demo-ct", 9000], [undefined, 9100]]) {
    await call("POST", `/projects/${twice}/slides/register`, { source, slides: patients.slice(0, source ? 3 : 1).map((p, i) => ({ path: `patina:synthetic?size=${width + i * 4}x1024`, name: `${p.id} from ${source ?? "here"}`, case: p.id })) });
  }
  const bare = await as("ann", `#/projects/${twice}/summary`);
  await bare.getByRole("heading", { name: "No patient data yet" }).waitFor();
  await bare.getByText(/2 patients here are named DEMO-000: one from demo-ct, one from no public study\./).waitFor();
  await bare.close();
  await call("POST", `/projects/${twice}/patient-data/import`, { name: "Ages", text: ["id,Age", ...patients.slice(0, 3).map((p) => `${p.id},${p.age}`)].join("\n"), columns: [{ source: "Age", field: "age" }] });
  for (const [who, login, viewport] of [["laptop", "ann", LAPTOP], ["phone", "ben", PHONE]]) {
    const one = await as(login, `#/projects/${twice}/summary`, viewport);
    await counts(one, "4 patients");
    const said = one.getByText(/2 patients here are named DEMO-000: one from demo-ct, one from no public study\. They may be the same person\./);
    await said.waitFor();
    await fits(one, `patients who share a name on a ${who}`);
    await shot(one, `namesakes-${who}`);
    await one.getByRole("link", { name: "Patients", exact: true }).click();
    await one.getByRole("row", { name: /DEMO-000.*No public study/ }).waitFor();
    assert.equal(await one.getByRole("row", { name: /DEMO-000/ }).count(), 2);
    assert.equal(await one.getByRole("row", { name: /DEMO-001.*demo-ct/ }).count(), 1);
    await said.waitFor();
    await fits(one, `the list of patients who share a name on a ${who}`);
    await shot(one, `namesakes-list-${who}`);
    await one.getByRole("row", { name: /No public study/ }).getByRole("link").click();
    await one.getByText(/This patient is from no public study\. The project has another patient with this name/).waitFor();
    await fits(one, `a patient who shares a name on a ${who}`);
    await shot(one, `namesakes-patient-${who}`);
    // On from there to every patient of the list.
    for (const name of ["Previous", "Next"]) {
      while (await one.getByRole("link", { name, exact: true }).count()) {
        const was = one.url();
        await one.getByRole("link", { name, exact: true }).click();
        await one.waitForFunction((u) => location.href !== u, was);
        await one.waitForTimeout(300);
      }
      await one.getByText(name === "Next" ? "4 of 4" : "1 of 4").waitFor();
    }
    await one.goto(`${origin}/app/#/projects/${twice}/summary`);
    await one.reload();
    await said.waitFor();
    await chart(one, "Study").getByRole("button", { name: /demo-ct/ }).click();
    await counts(one, "3 of 4 patients");
    await said.waitFor({ state: "detached" });
    await one.close();
  }
  step("patients who share a name are said to, on the summary, the list and their pages");

  // ---- someone who may only look, on a phone ----
  const phone = await as("ben", `${project}/summary`, PHONE);
  await counts(phone, "60 patients");
  await phone.waitForTimeout(500);
  await fits(phone, "the summary on a phone");
  await shot(phone, "phone-summary");
  await chart(phone, "Sex").getByRole("button", { name: /^Male:/ }).tap();
  await counts(phone, `${patients.filter((p) => p.sex === "Male").length} of 60 patients`);
  await phone.getByRole("link", { name: "Patients", exact: true }).tap();
  await phone.getByRole("region", { name: "Patients", exact: true }).locator("tbody tr").first().waitFor();
  await fits(phone, "the patients on a phone");
  await shot(phone, "phone-table");
  await phone.getByLabel("Add a measurement").selectOption({ label: "Mean attenuation, HU" });
  await phone.getByRole("columnheader", { name: /Mean attenuation/ }).waitFor();
  await fits(phone, "a measured number on a phone");
  await phone.getByRole("button", { name: /^Stop showing Mean/ }).tap();
  await phone.locator("tbody a").first().tap();
  await phone.getByRole("heading", { name: /slide/ }).waitFor();
  await fits(phone, "a patient on a phone");
  await shot(phone, "phone-patient");
  await phone.goto(`${origin}/app/${project}/patients`);
  await phone.getByRole("button", { name: "Patient data…" }).tap();
  assert.equal(await box(phone).getByRole("button", { name: /Remove|Import|Add/ }).count(), 0, "ben may not change it");
  await fits(phone, "the tables on a phone");
  await phone.goto(`${origin}/app/#/patients`);
  await counts(phone, "73 patients");
  await fits(phone, "all projects' patients on a phone");
  await shot(phone, "phone-all");
  await phone.getByRole("link", { name: "Patients", exact: true }).tap();
  await phone.locator("tbody tr").first().waitFor();
  await fits(phone, "the list of all projects on a phone");
  step("on a phone, and for someone who may only look");

  assert.deepEqual(errors, []);
  console.log("all patient checks passed");
} catch (e) {
  await last?.screenshot({ path: `${out}/patients-failed.png` }).catch(() => {});
  throw e;
} finally {
  await browser.close();
  server.kill();
}
