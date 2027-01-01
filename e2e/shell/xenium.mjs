// Xenium runs on the view-only site (docs/view-only.md, "Xenium runs"): the
// real Worker with a prepared run, in a browser at laptop and phone size. The
// image, the cells and a gene's colours come from two files, and nothing is
// asked of a server.
//
//   node e2e/shell/xenium.mjs [patina-server] [web build]
//
// By default it packs the made-up run of crates/patina-analysis/tests, whose
// counts it knows. To measure real runs, give a folder that
// deploy/cloudflare/scripts/prepare-xenium.mjs --keep wrote:
//
//   RUNS=DIR [MBIT=10] [GENE=EPCAM] [SHOTS=1] node e2e/shell/xenium.mjs
import { execFileSync } from "node:child_process";
import { cpSync, existsSync, mkdirSync, mkdtempSync, openSync, readFileSync, readSync, closeSync, readdirSync, statSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { extname, join, resolve } from "node:path";
import { gzipSync } from "node:zlib";

const { chromium, devices } = createRequire(import.meta.url)("playwright");
const bin = process.argv[2] || "target/debug/patina-server";
const dist = process.argv[3] || "crates/patina-app/dist";
const { RUNS, MBIT, GENE = "EPCAM", SHOTS } = process.env;
const out = "e2e-out";
mkdirSync(out, { recursive: true });
const failures = [];
const check = (ok, msg) => {
  if (ok) return;
  failures.push(msg);
  console.error(`FAILED: ${msg}`);
};

// ---- the prepared runs ----
const packs = RUNS ? resolve(RUNS) : mkdtempSync(join(tmpdir(), "patina-xenium-"));
if (!RUNS) {
  const fixtures = resolve("crates/patina-analysis/tests/fixtures");
  // The same cells with genes of glioma, for the gene sets.
  const glioma = join(mkdtempSync(join(tmpdir(), "patina-xenium-glioma-")), "run");
  cpSync(join(fixtures, "xenium-run"), glioma, { recursive: true, filter: (f) => !f.endsWith(".h5") });
  cpSync(join(fixtures, "xenium-genes"), glioma, { recursive: true });
  for (const [run, name] of [[join(fixtures, "xenium-run"), "run"], [glioma, "glioma"]]) {
    const uri = `https://made-up.example.org/${name}_outs.zip#{experiment.xenium,cells.parquet}`;
    const made = JSON.parse(execFileSync(bin, ["pack-tiles", "--files", "--out", packs], { input: `${run}\t${uri}\n` }));
    if (made.error) throw new Error(made.error);
  }
}
const header = (path) => {
  const f = openSync(path, "r");
  const start = Buffer.alloc(8);
  readSync(f, start, 0, 8, 0);
  const text = Buffer.alloc(start.readUInt32LE(4));
  readSync(f, text, 0, text.length, 8);
  closeSync(f);
  return JSON.parse(text);
};
const runs = readdirSync(packs).filter((f) => f.endsWith(".cells") && existsSync(join(packs, f.replace(".cells", ".pack")))).map((f) => ({ image: f.slice(0, 20), ...header(join(packs, f)) }));
if (!runs.length) throw new Error(`${packs} holds no prepared run`);

// ---- the site ----
const site = mkdtempSync(join(tmpdir(), "patina-xenium-site-"));
cpSync("deploy/cloudflare/public", site, { recursive: true });
execFileSync("deploy/cloudflare/scripts/app.sh", [dist, join(site, "app")], { stdio: "inherit" });
execFileSync("node", ["deploy/cloudflare/scripts/stamp.mjs", site], { stdio: "inherit" });
const list = (path, value) => {
  mkdirSync(join(site, "catalog-data", path, ".."), { recursive: true });
  writeFileSync(join(site, "catalog-data", path), typeof value === "string" ? value : JSON.stringify(value));
};
// The front page knows the site's runs by dataset and name.
const DATASET = "xenium-10x";
const isGlioma = (r) => !RUNS && r.uri.includes("/glioma_");
const name = (r) => (RUNS ? r.uri.match(/([^/]+?)(_outs)?\.zip/)[1] : isGlioma(r) ? "Glioblastoma" : "Lung cancer");
list("datasets.json", { page: 60, slides: runs.length, datasets: [{ id: DATASET, title: "Xenium runs", description: "Prepared runs.", homepage: "https://example.org", citation: "", licence: "CC-BY-4.0", organs: ["skin"], stains: ["DAPI"], modalities: ["spatial transcriptomics"], contents: ["slides", "cell-outlines", "gene-counts"], slides: runs.length, pages: 1 }] });
list(DATASET + "/0.json", runs.map((r) => ({ image: r.image, name: name(r), case: "", fields: { Stain: "DAPI" } })));
list(DATASET + "/facets.json", { stain: [["DAPI", runs.length]], organ: [], marks: [["Cells and genes", runs.length]], scans: [] });
list(DATASET + "/all.tsv", `image\tcase\tslide\tstain\torgan\tmarks\tscans\n${runs.map((r) => `${r.image}\t\t${name(r)}\tDAPI\tskin\tCells and genes\t\n`).join("")}`);
for (const r of runs) list(`images/${r.image.slice(0, 2)}.json`, Object.fromEntries(runs.filter((o) => o.image.slice(0, 2) === r.image.slice(0, 2)).map((o) => [o.image, [DATASET, 0, o.uri]])));

const files = new Map([
  ["current.json", Buffer.from('{"format":1,"version":"v","manifest":"m"}')],
  ["m", Buffer.from('{"version":"v","images":[],"image_uris":{},"projects":[],"routes":{"/api/v1/server":{"blob":"server"},"/api/v1/projects":{"blob":"projects"}}}')],
  ["server", Buffer.from('{"name":"Patina","version":"0","sign_in":[],"providers":[],"single_user":false,"slide_sources":"","anonymous":true,"read_only":true}')],
  ["projects", Buffer.from("[]")],
]);
const bucket = {
  async get(key, { range } = {}) {
    let bytes = files.get(key);
    let size = bytes?.length;
    if (bytes && range) bytes = bytes.subarray(range.offset, range.offset + range.length);
    if (!bytes) {
      const [, image, kind] = key.match(/^packs\/(?:overview|cells)\/1\/([0-9a-f]{20})\.(pack|cells)$/) ?? [];
      const path = image && join(packs, `${image}.${kind}`);
      if (!path || !existsSync(path)) return null;
      size = statSync(path).size;
      const { offset = 0, length = size } = range ?? {};
      bytes = Buffer.alloc(Math.max(0, Math.min(length, size - offset)));
      const f = openSync(path, "r");
      readSync(f, bytes, 0, bytes.length, offset);
      closeSync(f);
    }
    return { key, etag: "e", size, httpMetadata: {}, arrayBuffer: async () => new Uint8Array(bytes).buffer, text: async () => bytes.toString("utf8"), body: new Blob([bytes]).stream() };
  },
  put: async () => {},
};
const TYPES = { ".html": "text/html", ".js": "text/javascript", ".mjs": "text/javascript", ".css": "text/css", ".wasm": "application/wasm", ".svg": "image/svg+xml", ".json": "application/json", ".png": "image/png", ".jpg": "image/jpeg" };
const askedServer = [];
// Cloudflare compresses these on the way.
const zipped = new Map();
const zip = (p) => zipped.get(p) ?? (zipped.set(p, gzipSync(readFileSync(p))), zipped.get(p));
const env = {
  SNAPSHOT: bucket,
  TILES: bucket,
  ASSETS: {
    async fetch(request) {
      let path = decodeURIComponent(new URL(request.url).pathname);
      if (path.endsWith("/")) path += "index.html";
      const p = resolve(site, `.${path}`);
      if (!p.startsWith(resolve(site)) || !existsSync(p) || !statSync(p).isFile()) return new Response("not found", { status: 404 });
      const type = TYPES[extname(p)] ?? "application/octet-stream";
      return /wasm|text/.test(type) ? new Response(zip(p), { headers: { "content-type": type, "content-encoding": "gzip" } }) : new Response(readFileSync(p), { headers: { "content-type": type } });
    },
  },
  TILE_SERVER: { getByName: () => ({ fetch: async (r) => (askedServer.push(r.url), new Response("", { status: 500 })) }) },
};
const worker = (await import(resolve("deploy/cloudflare/src/worker.js"))).default;
const http = createServer(async (req, res) => {
  try {
    const r = await worker.fetch(new Request(`http://${req.headers.host}${req.url}`, { method: req.method, headers: req.headers }), env, { waitUntil: (p) => p?.catch?.(() => {}) });
    res.writeHead(r.status, Object.fromEntries(r.headers));
    if (r.body) for await (const chunk of r.body) res.write(chunk);
    res.end();
  } catch (e) {
    res.writeHead(500);
    res.end(String(e));
  }
});
await new Promise((ok) => http.listen(0, "127.0.0.1", ok));
const origin = `http://127.0.0.1:${http.address().port}`;

// ---- looking ----
const browser = await chromium.launch({ args: ["--use-angle=swiftshader", "--enable-unsafe-swiftshader", "--ignore-gpu-blocklist"] });
const SIZES = { laptop: { viewport: { width: 1280, height: 800 }, deviceScaleFactor: SHOTS ? 2 : 1 }, phone: devices["Pixel 7"] };

async function look(size, r) {
  const at = `${name(r)}, ${size}`;
  const context = await browser.newContext(SIZES[size]);
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  let bytes = 0;
  const cdp = await context.newCDPSession(page);
  await cdp.send("Network.enable");
  cdp.on("Network.loadingFinished", (e) => (bytes += e.encodedDataLength));
  page.on("console", (m) => (m.type() === "error" || process.env.VERBOSE) && console.error(`[page ${m.type()}] ${m.text()}`));
  page.on("response", (res) => res.status() >= 400 && console.error(`[${res.status()}] ${res.url().replace(origin, "")}`));
  const until = async (what, fn, arg) => {
    const start = Date.now();
    while (Date.now() - start < (Number(process.env.WAIT) || 60) * 1000) {
      if (await page.evaluate(fn, arg).catch(() => false)) return;
      await page.waitForTimeout(100);
    }
    await page.screenshot({ path: `${out}/xenium-failed-${size}.png` });
    throw new Error(`${at}: waited in vain for ${what}`);
  };
  const shot = (what) => SHOTS && page.screenshot({ path: `${out}/xenium-${name(r)}-${size}-${what}.png` });
  try {
    await page.goto(`${origin}/app/#/catalog/${DATASET}`);
    await page.getByRole("link", { name: name(r) }).first().waitFor({ timeout: 60_000 });
    await shot("catalog");
    if (MBIT) await cdp.send("Network.emulateNetworkConditions", { offline: false, latency: 60, downloadThroughput: (MBIT * 1e6) / 8, uploadThroughput: 1e6 });
    bytes = 0;
    const start = Date.now();
    const took = {};
    const mark = (what) => (took[what] = { s: (Date.now() - start) / 1000, mb: bytes / 1e6 });
    await page.goto(`${origin}/app/#/projects/catalog.${DATASET}.0/slides/${r.image}`);
    await until("the viewer", () => !!window.patina?.page?.());
    mark("viewer");
    await until("the slide", (image) => String(window.patina.page()?.place?.slide) === image && !!window.patina.page()?.slide, r.image);
    mark("image");
    await until("the genes", () => window.patina.page()?.slide?.genes > 0);
    mark("cells");
    const cells = await page.evaluate(() => window.patina.run("detections.summary", {}).catch((e) => ({ error: String(e) })));
    // What every first visit shows, over the scale bar.
    const notice = page.getByRole("region", { name: "Privacy notice" }).getByRole("button", { name: "OK" });
    if (await notice.isVisible()) await notice.click();
    await shot("cells");
    if (size === "phone") await page.getByRole("button", { name: /^(Look|Layers|On this slide|Cells)$/ }).first().click();
    const find = page.getByRole("searchbox", { name: "Find a gene to colour the cells by" });
    if (!(await find.isVisible())) await page.getByRole("button", { name: /^Cells/ }).first().click();
    await find.waitFor({ timeout: 20_000 });
    // The made-up run has too few genes for any set, and says so.
    if (!RUNS) await page.getByRole("group", { name: "Gene sets" }).getByText("None: no set for this run").waitFor({ timeout: 20_000 });
    await find.fill(GENE);
    await page.getByRole("group", { name: "Genes" }).getByRole("button", { name: GENE, exact: true }).waitFor({ timeout: 20_000 });
    await shot("find");
    const [chosen, had] = [Date.now(), bytes];
    await page.getByRole("group", { name: "Genes" }).getByRole("button", { name: GENE, exact: true }).click();
    await until("the gene's colours", (g) => window.patina.page()?.slide?.color_by?.column === `Gene: ${g}`, GENE);
    took.gene = { s: (Date.now() - chosen) / 1000, mb: (bytes - had) / 1e6 };
    await page.waitForTimeout(700);
    await shot("gene");
    if (SHOTS) {
      const { width, height } = await page.evaluate((image) => fetch(`/api/v1/images/${image}/info`).then((i) => i.json()).then((i) => i.levels[0]), r.image);
      const [x, y, w] = [width * 0.55, height * 0.45, size === "phone" ? 1100 : 2600];
      await page.evaluate((region) => window.patina.act("view.set", { region }), [x, y, x + w, y + w * 0.6]);
      await page.waitForTimeout(4000);
      await shot("close");
    }
    // The scale on the image is beside the cards, not behind them. The middle
    // of its colours is in no cell of the made-up run.
    if (!RUNS) {
      const png = (await page.screenshot()).toString("base64");
      const seen = await page.evaluate(async (png) => {
        const img = await createImageBitmap(await (await fetch(`data:image/png;base64,${png}`)).blob());
        const c = new OffscreenCanvas(img.width, img.height).getContext("2d");
        c.drawImage(img, 0, 0);
        const { data } = c.getImageData(0, 0, img.width, img.height);
        const k = img.width / innerWidth;
        const cards = [...document.querySelectorAll(".card, .dock, .sheet")].map((e) => e.getBoundingClientRect());
        let n = 0;
        for (let i = 0; i < data.length; i += 4) {
          if (Math.abs(data[i] - 33) + Math.abs(data[i + 1] - 145) + Math.abs(data[i + 2] - 141) > 20) continue;
          const [x, y] = [((i / 4) % img.width) / k, Math.floor(i / 4 / img.width) / k];
          if (!cards.some((r) => x >= r.left && x <= r.right && y >= r.top && y <= r.bottom)) n++;
        }
        return n / k / k;
      }, png);
      check(seen > 10, `${at}: the scale on the image cannot be seen (${seen.toFixed(0)} px of its middle)`);
    }
    const by = await page.evaluate(() => window.patina.page().slide.color_by);
    const table = await page.evaluate(() => window.patina.run("detections.table", { limit: 4 }).catch((e) => ({ error: String(e) })));
    if (!RUNS) {
      const counts = (table.rows ?? []).map((row) => row.measurements["Gene: EPCAM"]);
      check(counts.join() === "12,0,3,0", `${at}: EPCAM is ${counts.join() || JSON.stringify(table)}`);
    }
    // The values an area is known by: two of them must not read the same.
    if (size === "laptop") {
      await page.getByRole("navigation", { name: "Task" }).getByRole("button", { name: "Cells" }).click();
      await page.locator("summary", { hasText: /^Table/ }).click();
      const names = (await page.getByLabel("Column 1", { exact: true }).locator("option").allInnerTexts()).map((n) => n.trim());
      check(new Set(names).size === names.length, `${at}: two measurements share a name: ${names.join(", ")}`);
      await page.getByRole("navigation", { name: "Task" }).getByRole("button", { name: "Look" }).click();
    }
    // The address keeps the gene, for a link sent to someone.
    check(page.url().includes(`gene=${GENE}`), `${at}: the address does not say the gene: ${page.url()}`);
    await page.reload();
    await until("the gene's colours from the link", (g) => window.patina.page()?.slide?.color_by?.column === `Gene: ${g}`, GENE);
    // Another gene written into the address of the open run is shown, and
    // stays there (#1187).
    if (!RUNS) {
      await page.evaluate((g) => (location.hash = location.hash.replace(`gene=${g}`, "gene=PTPRC")), GENE);
      await until("the gene written in the address", () => window.patina.page()?.slide?.color_by?.column === "Gene: PTPRC");
      await page.waitForTimeout(500);
      check(page.url().includes("gene=PTPRC"), `${at}: the address went back to the old gene: ${page.url()}`);
      await page.evaluate((g) => (location.hash = location.hash.replace("gene=PTPRC", `gene=${g}`)), GENE);
      await until("the first gene again", (g) => window.patina.page()?.slide?.color_by?.column === `Gene: ${g}`, GENE);
    }
    // A tapped cell says its numbers.
    const [first] = (await page.evaluate(() => window.patina.run("detections.table", { limit: 1 }))).rows;
    const [cx, cy] = first.centroid;
    await page.evaluate((region) => window.patina.act("view.set", { region }), [cx - 40, cy - 40, cx + 40, cy + 40]);
    await page.waitForTimeout(1500);
    const [l, t, right, b] = await page.evaluate(() => window.patina.page().parts.slide);
    if (size === "phone") await page.touchscreen.tap((l + right) / 2, (t + b) / 2);
    else await page.mouse.click((l + right) / 2, (t + b) / 2);
    const card = page.getByRole("region", { name: "Selected cell" });
    await card.waitFor({ timeout: 10_000 });
    await card.getByText(GENE, { exact: true }).waitFor({ timeout: 10_000 });
    await shot("cell");
    if (!RUNS) check(/EPCAM\s*12 transcripts/.test(await card.innerText()), `${at}: the tapped cell says ${await card.innerText()}`);
    await card.getByRole("button", { name: "Close" }).click();
    await card.waitFor({ state: "detached", timeout: 10_000 });
    // Several genes at once, each in its own colour, and back.
    if (!RUNS) {
      const by = () => page.evaluate(() => window.patina.page().slide.color_by);
      check(!(await page.getByRole("button", { name: "Compare", exact: true }).count()), `${at}: Compare is offered, with only other patients' sections to compare`);
      await page.getByRole("button", { name: "Cells", exact: true }).first().click();
      await page.getByRole("button", { name: "Several in colour" }).click();
      await page.getByRole("searchbox", { name: "Find a gene to colour the cells by" }).fill("PTPRC");
      await page.getByRole("group", { name: "Genes", exact: true }).getByRole("button", { name: "PTPRC" }).click();
      await until("a second gene", () => window.patina.page()?.slide?.color_by?.with?.length === 1);
      const two = await by();
      check(two.color !== two.with[0].color, `${at}: two genes have one colour`);
      await page.getByRole("list", { name: "Genes in colour" }).getByText("PTPRC").waitFor({ timeout: 10_000 });
      check(page.url().includes(`gene=${GENE},PTPRC`), `${at}: the address does not say both genes: ${page.url()}`);
      await shot("genes");
      // A link shows each gene in the colour it had, with a place left free.
      await page.evaluate(() => window.patina.act("detections.color-by", { by: "EPCAM", with: ["PTPRC"], colors: [3, 1] }));
      await until("the new colours in the address", () => /gene=,PTPRC,,EPCAM/.test(location.hash));
      await page.reload();
      await until("both genes from the link", () => window.patina.page()?.slide?.color_by?.with?.length === 1);
      const again = await by();
      check([again, ...again.with].map((g) => `${g.column} ${g.color}`).join() === "Gene: PTPRC 1,Gene: EPCAM 3", `${at}: the link changed the colours: ${JSON.stringify(again)}`);
      await page.evaluate(() => window.patina.act("detections.color-by", { by: "EPCAM" }));
      await page.evaluate(() => window.patina.act("detections.color-by", { by: "EPCAM", with: ["PTPRC"] }));
      // Nothing is saved here, and Undo works all the same.
      await page.evaluate(() => window.patina.act("edit.undo"));
      await until("one gene again after Undo", () => window.patina.page()?.slide?.color_by && !window.patina.page().slide.color_by.with);
    }
    // Find anything knows the genes.
    if (!RUNS) {
      await page.evaluate(() => window.patina.act("detections.color-by", { by: "EPCAM" }));
      await page.getByRole("button", { name: /Find anything/ }).first().click();
      await page.getByRole("textbox", { name: "Find anything" }).fill("PTPRC");
      await page.getByRole("option", { name: "Colour cells by PTPRC" }).click();
      await until("the gene found by Find anything", () => window.patina.page()?.slide?.color_by?.column === "Gene: PTPRC");
    }
    // The front page leads here.
    if (!RUNS) {
      await page.goto(origin);
      const link = page.locator("#gene-cards a");
      await link.waitFor({ timeout: 20_000 });
      const loaded = await link.locator("img").evaluate((i) => (i.scrollIntoView(), i.decode().then(() => true, () => false)));
      check(loaded, `${at}: the front page's picture of the run does not load`);
      check(/view=[\d.]+,[\d.]+,[\d.]+&gene=[A-Z0-9]+,PTPRC,/.test(await link.getAttribute("href")), `${at}: the front page does not open its run at the place it shows`);
      await link.click();
      await until("the gene the front page chose", () => window.patina.page()?.slide?.color_by?.column === "Gene: PTPRC");
    }
    const heap = (await page.evaluate(() => performance.memory?.usedJSHeapSize ?? 0)) / 1e6;
    check(errors.length === 0, `${at}: page errors ${errors.join("; ")}`);
    const wide = await page.evaluate(() => document.documentElement.scrollWidth - innerWidth);
    check(wide <= 0, `${at}: the page is ${wide} px too wide`);
    const say = Object.entries(took).map(([k, v]) => `${k} ${v.s.toFixed(1)} s ${v.mb.toFixed(2)} MB`).join(", ");
    console.log(`${at}: ${r.cells} cells, ${r.counts.length} genes; ${say}; scale ${by.min} to ${by.max}; heap ${heap.toFixed(0)} MB${cells.error ? "" : `; ${JSON.stringify(cells).slice(0, 120)}`}`);
  } catch (e) {
    failures.push(`${at}: ${e.message}`);
    console.error(e.message);
    await page.screenshot({ path: `${out}/xenium-failed-${size}.png` }).catch(() => {});
  }
  await context.close();
}

// Gene sets from papers: the ones for this cancer, their colours, what they
// stand for and where that is from.
async function sets(size, r) {
  const context = await browser.newContext(SIZES[size]);
  const page = await context.newPage();
  const at = `gene sets, ${size}`;
  const SET = "Glioma cells, vessels and macrophages";
  const colours = () => page.evaluate(() => {
    const by = window.patina?.page?.()?.slide?.color_by;
    return by ? [by, ...(by.with ?? [])].map((g) => `${g.column.replace("Gene: ", "")} ${g.color}`).join() : "";
  });
  const until = async (what, want) => {
    for (let i = 0; i < 200 && (await colours()) !== want; i++) await page.waitForTimeout(100);
    check((await colours()) === want, `${at}: ${what}: ${await colours()}`);
  };
  try {
    await page.goto(`${origin}/app/#/projects/catalog.${DATASET}.0/slides/${r.image}`);
    await page.waitForFunction(() => window.patina?.page?.()?.slide?.genes > 0, null, { timeout: 60_000 });
    const notice = page.getByRole("region", { name: "Privacy notice" }).getByRole("button", { name: "OK" });
    if (await notice.isVisible()) await notice.click();
    if (size === "phone") await page.getByRole("button", { name: /^(Look|Layers|On this slide|Cells)$/ }).first().click();
    const box = page.getByRole("group", { name: "Gene sets" });
    if (!(await box.isVisible())) await page.getByRole("button", { name: /^Cells/ }).first().click();
    await box.getByText("From studies of glioblastoma").waitFor({ timeout: 20_000 });
    await box.getByRole("button", { name: SET }).click();
    await until("the set's colours", "SOX2 0,OLIG1 1,RGS5 2,CD163 3");
    const panel = page.getByRole("region", { name: "Colour cells by a gene" });
    await panel.getByText("PECAM1 is not on this panel.").waitFor({ timeout: 10_000 });
    const paper = panel.getByRole("link", { name: "From another study: Giordano et al. 2026, glioblastoma" });
    check((await paper.getAttribute("href")).startsWith("https://doi.org/"), `${at}: the paper has no link`);
    if (SHOTS) await page.screenshot({ path: `${out}/xenium-sets-${size}.png` });
    // A link shows the same genes in the same colours, and the set with them.
    await page.reload();
    await until("the set's colours from the link", "SOX2 0,OLIG1 1,RGS5 2,CD163 3");
    if (size === "phone") await page.getByRole("button", { name: /^(Look|Layers|On this slide|Cells)$/ }).first().click();
    if (!(await box.isVisible())) await page.getByRole("button", { name: /^Cells/ }).first().click();
    check((await box.getByRole("button", { name: SET }).getAttribute("aria-pressed")) === "true", `${at}: the set from a link is not marked as on`);
    // Typing finds the sets of any study.
    await page.getByRole("searchbox", { name: "Find a gene to colour the cells by" }).fill("regulatory");
    await box.getByRole("button", { name: "Regulatory T cells", exact: true }).first().click();
    await until("a set found by its name", "FOXP3 0,CTLA4 1");
    const wide = await page.evaluate(() => document.documentElement.scrollWidth - innerWidth);
    check(wide <= 0, `${at}: the page is ${wide} px too wide`);
    console.log(`${at}: looked at`);
  } catch (e) {
    failures.push(`${at}: ${e.message}`);
    console.error(e.message);
    await page.screenshot({ path: `${out}/xenium-sets-failed-${size}.png` }).catch(() => {});
  }
  await context.close();
}
for (const r of runs) for (const size of Object.keys(SIZES)) await (isGlioma(r) ? sets : look)(size, r);
check(askedServer.length === 0, `the tile server was asked for ${askedServer.join(", ")}`);
await browser.close();
console.log(failures.length ? `Xenium on the site: ${failures.length} failed` : "Xenium on the site: ok");
process.exit(failures.length ? 1 : 0);
