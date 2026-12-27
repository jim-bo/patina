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
const port = 8300 + Math.floor(Math.random() * 1000);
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
  const liver = (p, i, series) => ({ patient: p.id, values: [`idc:${uuid(i)}`, `1.2.${series}`, "Patina's model", i % 3 ? "no" : "yes", String(1_100_000 + ((i * 370_123) % 900_000) + series * 1000.5), String(45 + (i % 20) + 0.25)] });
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
  await page.getByRole("cell", { name: "1,101,000, 1,102,001" }).waitFor();
  await shot(page, "measured-table");
  const [file] = await Promise.all([page.waitForEvent("download"), page.getByRole("button", { name: "Save as a table (CSV)" }).click()]);
  const lines = readFileSync(await file.path(), "utf8").trim().split("\n");
  assert.ok(lines[0].includes('"Volume, Liver on CT (mm³)"') && lines[0].includes("Outline checked") === false, lines[0]);
  assert.equal(lines.length, 1 + 61, "a row for each patient, and one more for the second series");
  await page.getByLabel("Only outlines a person checked").check();
  await page.waitForFunction(() => ![...document.querySelectorAll("tbody td")].some((d) => d.innerText.includes("1,471,")));
  await page.getByRole("button", { name: "Stop showing Volume, Liver on CT" }).click();
  await page.getByRole("columnheader", { name: /Volume/ }).waitFor({ state: "detached" });
  await page.goto(`${origin}/app/${project}/patients/DEMO-000?study=demo-ct`);
  await page.getByRole("heading", { name: "Measured", exact: true }).waitFor();
  step("measured numbers are charted, plotted, listed for each scan and saved");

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
  await counts(phone, "72 patients");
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
