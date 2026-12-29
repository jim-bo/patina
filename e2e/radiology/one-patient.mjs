// Side by side never shows two patients (#834), on public scans of two
// (TCGA-50-5066 and TCGA-50-5072, read from the Imaging Data Commons):
//
// - another scan of the same patient takes the scan's side;
// - a scan or a slide of the other patient opens on its own;
// - a link that names both leaves the slide alone and says so.
//   At a laptop and a phone size.
//
//   scripts/build-web.sh
//   cargo build -p patina-server
//   node e2e/radiology/one-patient.mjs
//
// Screenshots go to e2e-out/one-patient-*.png.
import { mkdirSync } from "node:fs";
import { createRequire } from "node:module";
import { launchArgs, radiologyServer, signedIn } from "./server.mjs";

const { chromium, devices } = createRequire(import.meta.url)("playwright");
mkdirSync("e2e-out", { recursive: true });
const failures = [];
const check = (ok, what) => {
  if (!ok) failures.push(what);
  console.log(`${ok ? "ok  " : "FAIL"} ${what}`);
};
const A = "TCGA-50-5066", B = "TCGA-50-5072";
const scan = (id, patient, name, images) => ({ key: `idc:${id}`, case: patient, name, modality: "CT", images });
const OF_A = [scan("88f40da2-979a-4239-81e4-a6395fc3e73b", A, "HELICAL MODE", 67), scan("a5a2cf13-f655-4983-a466-94dd2bce6f5e", A, "LUNG CTAC", 311)];
const OF_B = scan("8d2e79af-eebd-4de7-b2a1-713755947fde", B, "CT WHOLE BODY", 267);

let slides;
const srv = await radiologyServer({
  fill: async (api) => {
    const p = await api("POST", "/projects", { name: "Two patients", description: "Public scans of two patients." });
    const id = p.id ?? p.info.id;
    for (const [name, uri] of [[`${A} H&E`, "patina:demo"], [`${B} H&E`, "patina:demo-multiplex"]]) await api("POST", `/projects/${id}/slides`, { name, uri });
    slides = await api("GET", `/projects/${id}/slides`);
    await api("PUT", `/projects/${id}/scans/tcga-luad`, { catalog: "tcga-luad", title: "TCGA-LUAD", scans: [...OF_A, OF_B] });
    return id;
  },
});
const slideOf = (patient) => slides.find((s) => s.name.startsWith(patient)).id;
const browser = await chromium.launch({ args: launchArgs });

async function run(size, options) {
  const { context, page, errors } = await signedIn(browser, srv, options);
  const beside = `${srv.url}/app/shell/#/projects/${srv.project}/slides/${slideOf(A)}?with=${encodeURIComponent(OF_A[0].key)}`;
  const hash = () => decodeURIComponent(new URL(page.url()).hash);
  const goes = (part) => page.waitForFunction((p) => decodeURIComponent(location.hash).includes(p), part, { timeout: 20000 }).catch(() => {});
  const open = async (url) => {
    await page.goto("about:blank");
    await page.goto(url);
    await page.locator(".slidename").waitFor({ timeout: 30000 });
  };
  const pick = async (name) => {
    await page.locator(".slidename").click();
    await page.locator(".slidemenu").getByRole("button", { name }).first().click();
  };
  const both = () => hash().includes("with=");

  await open(beside);
  await pick("LUNG CTAC");
  await goes(OF_A[1].key);
  check(both() && hash().includes(`/slides/${slideOf(A)}`), `${size}: a scan of the same patient takes the scan's side`);
  await pick("CT WHOLE BODY");
  await goes(OF_B.key.slice(4));
  check(!both() && hash().includes("/scans/"), `${size}: a scan of another patient opens on its own`);
  await page.screenshot({ path: `e2e-out/one-patient-${size}-scan.png` });

  await open(beside);
  await pick(`${B} H&E`);
  await goes(`/slides/${slideOf(B)}`);
  check(!both(), `${size}: so does a slide of another patient`);

  await open(beside.replace(encodeURIComponent(OF_A[0].key), encodeURIComponent(OF_B.key)));
  const said = page.getByText(`The scan in this link is of ${B}, not of ${A}.`);
  await said.waitFor({ timeout: 30000 }).catch(() => {});
  check((await said.count()) > 0 && !both(), `${size}: a link to both leaves the slide alone and says so`);
  await page.screenshot({ path: `e2e-out/one-patient-${size}-link.png` });
  check(!errors.length, `${size}: no errors on the page${errors.length ? ` (${errors})` : ""}`);
  await context.close();
}

await run("laptop", { viewport: { width: 1280, height: 800 } });
await run("phone", devices["iPhone 13"]);
await browser.close();
srv.stop();
if (failures.length) {
  console.error(`${failures.length} failed`);
  process.exit(1);
}
