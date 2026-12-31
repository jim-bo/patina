// Visium HD runs on the view-only site (docs/view-only.md, "Xenium and Visium
// HD runs"): the real Worker with a prepared Space Ranger 4+ run, in a browser
// at laptop and phone size. The H&E image, the cells and each gene's counts
// come from two files, and nothing is asked of a server.
//
//   node e2e/shell/visium-hd.mjs [patina-server] [web build]
//
// By default it packs the made-up Space Ranger 4+ run of
// crates/patina-analysis/tests/fixtures/visium-hd-run, whose counts (including
// one uncounted cell outline) it knows. To measure real runs, give a folder
// that deploy/cloudflare/scripts/prepare-xenium.mjs --keep wrote:
//
//   RUNS=DIR [MBIT=10] [GENE=EPCAM] [SHOTS=1] node e2e/shell/visium-hd.mjs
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
const packs = RUNS ? resolve(RUNS) : mkdtempSync(join(tmpdir(), "patina-visium-hd-"));
if (!RUNS) {
  const uri = "https://made-up.example.org/Visium_HD_Made_Up_{tissue_image.btf=tissue_image.btf,outs/segmented_outputs/cell_segmentations.geojson=segmented_outputs.tar.gz#segmented_outputs/cell_segmentations.geojson}";
  const made = JSON.parse(execFileSync(bin, ["pack-tiles", "--files", "--out", packs], { input: `${resolve("crates/patina-analysis/tests/fixtures/visium-hd-run")}\t${uri}\n` }));
  if (made.error) throw new Error(made.error);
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
const runs = readdirSync(packs)
  .filter((f) => f.endsWith(".cells") && existsSync(join(packs, f.replace(".cells", ".pack"))))
  .map((f) => ({ image: f.slice(0, 20), ...header(join(packs, f)) }));
if (!runs.length) throw new Error(`${packs} holds no prepared run`);

// ---- the site ----
const site = mkdtempSync(join(tmpdir(), "patina-visium-hd-site-"));
cpSync("deploy/cloudflare/public", site, { recursive: true });
execFileSync("deploy/cloudflare/scripts/app.sh", [dist, join(site, "app")], { stdio: "inherit" });
execFileSync("node", ["deploy/cloudflare/scripts/stamp.mjs", site], { stdio: "inherit" });
const list = (path, value) => {
  mkdirSync(join(site, "catalog-data", path, ".."), { recursive: true });
  writeFileSync(join(site, "catalog-data", path), typeof value === "string" ? value : JSON.stringify(value));
};
const DATASET = "visium-hd-10x";
const name = (r) => (RUNS ? (r.uri.match(/([^/]+?)_\{/)?.[1] ?? r.image) : "Colon cancer (FFPE), 6.5 mm");
list("datasets.json", {
  page: 60,
  slides: runs.length,
  datasets: [
    {
      id: DATASET,
      title: "10x Genomics: example Visium HD runs of human cancers",
      description: `${runs.length} of these 13 runs open here. Prepared Visium HD runs.`,
      homepage: "https://example.org",
      citation: "",
      licence: "CC-BY-4.0",
      organs: ["colon"],
      stains: ["H&E"],
      modalities: ["spatial transcriptomics"],
      contents: ["slides", "cell-outlines", "gene-counts"],
      slides: runs.length,
      pages: 1,
    },
  ],
});
list(DATASET + "/0.json", runs.map((r) => ({ image: r.image, name: name(r), case: "", fields: { Stain: "H&E" } })));
list(DATASET + "/facets.json", { stain: [["H&E", runs.length]], organ: [], marks: [["Cells and genes", runs.length]], scans: [] });
list(DATASET + "/all.tsv", `image\tcase\tslide\tstain\torgan\tmarks\tscans\n${runs.map((r) => `${r.image}\t\t${name(r)}\tH&E\tcolon\tCells and genes\t\n`).join("")}`);
for (const r of runs) {
  list(
    `images/${r.image.slice(0, 2)}.json`,
    Object.fromEntries(runs.filter((o) => o.image.slice(0, 2) === r.image.slice(0, 2)).map((o) => [o.image, [DATASET, 0, o.uri]])),
  );
}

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
    return {
      key,
      etag: "e",
      size,
      httpMetadata: {},
      arrayBuffer: async () => new Uint8Array(bytes).buffer,
      text: async () => bytes.toString("utf8"),
      body: new Blob([bytes]).stream(),
    };
  },
  put: async () => {},
};
const TYPES = { ".html": "text/html", ".js": "text/javascript", ".mjs": "text/javascript", ".css": "text/css", ".wasm": "application/wasm", ".svg": "image/svg+xml", ".json": "application/json", ".png": "image/png", ".jpg": "image/jpeg" };
const askedServer = [];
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
    await page.screenshot({ path: `${out}/visium-hd-failed-${size}.png` });
    throw new Error(`${at}: waited in vain for ${what}`);
  };
  const shot = (what) => SHOTS && page.screenshot({ path: `${out}/visium-hd-${name(r).replace(/[^a-z0-9]+/gi, "-")}-${size}-${what}.png` });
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
    const notice = page.getByRole("region", { name: "Privacy notice" }).getByRole("button", { name: "OK" });
    if (await notice.isVisible()) await notice.click();
    await shot("cells");

    // Brightfield H&E slide has no multiplex channels and no Compare tab on the public site.
    const channels = await page.evaluate(() => window.patina.page()?.slide?.display?.channels?.length ?? 0);
    check(channels === 0, `${at}: Visium HD H&E slide should be brightfield RGB, got ${channels} channels`);
    check(!(await page.getByRole("button", { name: "Compare", exact: true }).count()), `${at}: Compare is offered on a single spatial run`);

    if (size === "phone") await page.getByRole("button", { name: /^(Look|Layers|On this slide|Cells)$/ }).first().click();
    const find = page.getByRole("searchbox", { name: "Find a gene to colour the cells by" });
    if (!(await find.isVisible())) await page.getByRole("button", { name: /^Cells/ }).first().click();
    await find.waitFor({ timeout: 20_000 });
    await find.fill(GENE);
    await page.getByRole("group", { name: "Genes" }).getByRole("button", { name: GENE, exact: true }).waitFor({ timeout: 20_000 });
    await shot("find");
    const [chosen, had] = [Date.now(), bytes];
    await page.getByRole("group", { name: "Genes" }).getByRole("button", { name: GENE, exact: true }).click();
    await until("the gene's colours", (g) => window.patina.page()?.slide?.color_by?.column === `Gene: ${g}`, GENE);
    took.gene = { s: (Date.now() - chosen) / 1000, mb: (bytes - had) / 1e6 };
    await page.waitForTimeout(700);
    await shot("gene");

    // Brightfield key wording and Visium HD help link.
    if (size === "laptop") {
      const colorSection = page.getByRole("region", { name: "Colour cells by a gene" });
      const text = await colorSection.innerText();
      if (!RUNS) {
        check(text.includes("Outline only: 0. Grey: not counted."), `${at}: missing brightfield key note in: ${text}`);
      }
      const docHref = await colorSection.getByRole("link", { name: "What the colours and counts mean" }).getAttribute("href");
      check(docHref === "/docs/visium-hd.html#what-the-colours-mean", `${at}: wrong help link ${docHref}`);
    }

    if (SHOTS) {
      const { width, height } = await page.evaluate((image) => fetch(`/api/v1/images/${image}/info`).then((i) => i.json()).then((i) => i.levels[0]), r.image);
      const [x, y, w] = [width * 0.55, height * 0.45, size === "phone" ? 1100 : 2600];
      await page.evaluate((region) => window.patina.act("view.set", { region }), [x, y, x + w, y + w * 0.6]);
      await page.waitForTimeout(3000);
      await shot("close");
    }

    const by = await page.evaluate(() => window.patina.page().slide.color_by);
    const table = await page.evaluate(() => window.patina.run("detections.table", { limit: 5 }).catch((e) => ({ error: String(e) })));
    if (!RUNS) {
      const counts = (table.rows ?? []).map((row) => row.measurements["Gene: EPCAM"]);
      check(JSON.stringify(counts) === "[12,null,3,0,0]", `${at}: EPCAM is ${JSON.stringify(counts)}`);
      const totals = (table.rows ?? []).map((row) => row.measurements["Transcripts"]);
      check(JSON.stringify(totals) === "[22,null,14,13,0]", `${at}: Transcripts is ${JSON.stringify(totals)}`);
    }

    // Cell table displays "no counts" for unmatched Visium HD outlines.
    if (size === "laptop" && !RUNS) {
      await page.getByRole("navigation", { name: "Task" }).getByRole("button", { name: "Cells" }).click();
      await page.locator("summary", { hasText: /^Table/ }).click();
      await page.locator("table.cells").waitFor({ timeout: 10_000 });
      const tableText = await page.locator("table.cells").innerText();
      check(tableText.includes("no counts"), `${at}: cell table should show 'no counts' for unmatched cell, got: ${tableText}`);
      await page.getByRole("navigation", { name: "Task" }).getByRole("button", { name: "Look" }).click();
    }

    // The address keeps the gene, for a link sent to someone.
    check(page.url().includes(`gene=${GENE}`), `${at}: the address does not say the gene: ${page.url()}`);
    await page.reload();
    await until("the gene's colours from the link", (g) => window.patina.page()?.slide?.color_by?.column === `Gene: ${g}`, GENE);

    // Selecting a counted cell shows its transcript count; selecting an uncounted cell shows "no counts".
    if (!RUNS) {
      await page.evaluate(() => window.patina.act("detections.select", { index: 0, center: true }));
      const card = page.getByRole("region", { name: "Selected cell" });
      await card.waitFor({ timeout: 10_000 });
      await card.getByText(GENE, { exact: true }).waitFor({ timeout: 10_000 });
      check(/EPCAM\s*12 transcripts/.test(await card.innerText()), `${at}: counted cell says ${await card.innerText()}`);
      await page.evaluate(() => window.patina.act("detections.select", { index: 1, center: true }));
      await card.getByRole("heading", { name: "Cell 2" }).waitFor({ timeout: 10_000 });
      await card.getByText("no counts").first().waitFor({ timeout: 10_000 });
      const uncountedText = await card.innerText();
      check(/EPCAM\s*no counts/.test(uncountedText) && /Transcripts\s*no counts/.test(uncountedText), `${at}: uncounted cell says ${uncountedText}`);
      await shot("uncounted");
      await card.getByRole("button", { name: "Close" }).click();
      await card.waitFor({ state: "detached", timeout: 10_000 });

      // Several genes at once, each in its own colour, link reload, Undo, and Find anything.
      await page.getByRole("button", { name: "Cells", exact: true }).first().click();
      await page.getByRole("button", { name: "Several in colour" }).click();
      await page.getByRole("searchbox", { name: "Find a gene to colour the cells by" }).fill("PTPRC");
      await page.getByRole("group", { name: "Genes", exact: true }).getByRole("button", { name: "PTPRC" }).click();
      await until("a second gene", () => window.patina.page()?.slide?.color_by?.with?.length === 1);
      const two = await page.evaluate(() => window.patina.page().slide.color_by);
      check(two.color !== two.with[0].color, `${at}: two genes share one colour`);
      check(page.url().includes(`gene=${GENE},PTPRC`), `${at}: address does not say both genes: ${page.url()}`);
      await shot("genes");
      await page.evaluate(() => window.patina.act("edit.undo"));
      await until("one gene again after Undo", () => window.patina.page()?.slide?.color_by && !window.patina.page().slide.color_by.with);
      await page.getByRole("button", { name: /Find anything/ }).first().click();
      await page.getByRole("textbox", { name: "Find anything" }).fill("PTPRC");
      await page.getByRole("option", { name: "Colour cells by PTPRC" }).click();
      await until("the gene found by Find anything", () => window.patina.page()?.slide?.color_by?.column === "Gene: PTPRC");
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
    await page.screenshot({ path: `${out}/visium-hd-failed-${size}.png` }).catch(() => {});
  }
  await context.close();
}

for (const r of runs) for (const size of Object.keys(SIZES)) await look(size, r);
check(askedServer.length === 0, `the tile server was asked for ${askedServer.join(", ")}`);
await browser.close();
console.log(failures.length ? `Visium HD on the site: ${failures.length} failed` : "Visium HD on the site: ok");
process.exit(failures.length ? 1 : 0);
