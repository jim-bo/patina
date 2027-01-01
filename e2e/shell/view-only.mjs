// The view-only site (patina.bio), end to end, as it is deployed: a
// snapshot from `patina-server publish-static`, the real Worker
// (deploy/cloudflare/src/worker.js) answering it from a folder instead of
// R2, and /app/ laid out by deploy/cloudflare/scripts/app.sh, so /app/ is
// the HTML shell and the classic viewer is /app/classic.html.
//
// It checks that a visitor, with no account: lands on Home with the
// projects, opens a slide from the front page and from a link made for the
// classic viewer (#project=P&slide=S), sees only what can be used without
// changing anything (Look, Cells, Compare; no Annotate, Review, cell
// detector, renaming or deleting), reads an annotation's details, the
// cells and their classes, opens the classic viewer, and that the phone
// layout works too, and that switching channels shows at once while their
// tiles are slow to come, and that tiles that failed load by themselves
// later. The data catalog's pages list its slides, find one, open it from
// its tile pack, and say so when close-ups are paused for the month. No
// request may be refused as a change. Last, a visitor's AI agent, through
// Chromium's own WebMCP: it finds a slide, asks to open it, and every tool it
// is offered works.
//
//   scripts/build-web.sh
//   node e2e/shell/view-only.mjs [target/debug/patina-server] [crates/patina-app/dist] [synthetic_data example]
//
// Writes screenshots to e2e-out/view-only-*.png.
import { spawn, execFileSync } from "node:child_process";
import { cpSync, createReadStream, existsSync, mkdirSync, mkdtempSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { extname, join, resolve } from "node:path";
import { Readable } from "node:stream";
import { createRequire } from "node:module";
import { pathToFileURL } from "node:url";
import { dicom } from "../../deploy/cloudflare/test/fixtures/dicom.js";
import { freePort } from "../port.mjs";

const require = createRequire(import.meta.url);
const { chromium } = require("playwright");

const bin = process.argv[2] || "target/debug/patina-server";
const dist = process.argv[3] || "crates/patina-app/dist";
const synth = process.argv[4] || "target/debug/examples/synthetic_data";
const out = "e2e-out";
mkdirSync(out, { recursive: true });
const failures = [];
const check = (ok, msg) => {
  if (!ok) {
    failures.push(msg);
    console.error(`FAILED: ${msg}`);
  }
};

// ---- a server with one project: an H&E slide with annotations, and a
// multiplex slide with cells ----
const data = mkdtempSync(join(tmpdir(), "patina-view-only-"));
writeFileSync(join(data, "server.toml"), "[slides]\npublic_tiles = true\n");
const PASSWORD = "admin-password";
const run = (args, env = {}) => execFileSync(bin, ["--data", data, ...args], { env: { ...process.env, ...env }, stdio: "inherit" });
run(["user", "add", "ada", "--name", "Ada", "--admin"], { PATINA_PASSWORD: PASSWORD });
const port = await freePort();
const origin = `http://127.0.0.1:${port}`;
const server = spawn(bin, ["--data", data, "--addr", `127.0.0.1:${port}`, "--name", "Examples"], {
  stdio: ["ignore", "pipe", "inherit"],
});
process.on("exit", () => server.kill());
await new Promise((ok, fail) => {
  let buf = "";
  server.stdout.on("data", (d) => {
    buf += d;
    if (buf.includes("Patina server on")) ok();
  });
  server.on("exit", (c) => fail(new Error(`patina-server exited with ${c}`)));
  setTimeout(() => fail(new Error("patina-server did not start")), 30000);
});
const login = await (
  await fetch(`${origin}/api/v1/auth/login`, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ login: "ada", password: PASSWORD, client: "e2e" }),
  })
).json();
async function api(method, path, body, type = "application/json") {
  const r = await fetch(origin + "/api/v1" + path, {
    method,
    headers: { authorization: `Bearer ${login.token}`, "content-type": type },
    body: body === undefined ? undefined : type === "application/json" ? JSON.stringify(body) : body,
  });
  if (!r.ok) throw new Error(`${method} ${path}: ${r.status} ${await r.text()}`);
  return r.status === 204 ? null : r.json();
}
const MIF = "patina:synthetic?size=8000x6000&channels=6";
const project = await api("POST", "/projects", { name: "Examples", description: "Two generated slides." });
const pid = project.id ?? project.info?.id;
const he = await api("POST", `/projects/${pid}/slides`, { name: "Synthetic H&E", uri: "patina:demo" });
const mif = await api("POST", `/projects/${pid}/slides`, { name: "Synthetic multiplex", uri: MIF });
const sid = (s) => s.id ?? s.slide?.id;
const syn = mkdtempSync(join(tmpdir(), "patina-view-only-syn-"));
execFileSync(synth, [MIF, syn, "--annotations", "3"], { stdio: "inherit" });
await api("PUT", `/projects/${pid}/slides/${sid(mif)}/detections`, readFileSync(join(syn, "detections.bin")), "application/octet-stream");
await api("PUT", `/projects/${pid}/slides/${sid(mif)}/annotations`, {
  features: JSON.parse(readFileSync(join(syn, "annotations.json"), "utf8")),
  base_revision: 0,
});
await api("PUT", `/projects/${pid}/slides/${sid(he)}/annotations`, {
  base_revision: 0,
  features: { type: "FeatureCollection", features: [
    {
      type: "Feature",
      id: "11111111-1111-4111-8111-111111111111",
      geometry: { type: "Polygon", coordinates: [[[2000, 2000], [9000, 2000], [9000, 7000], [2000, 7000], [2000, 2000]]] },
      properties: { name: "Tumour region", classification: { name: "Tumor" } },
    },
    // What slide QC outlined, as the showcase is published with.
    ...[["qc-tissue-0", "Tissue", 1000, 14000], ["qc-ignored-0", "Ignored", 15500, 300], ["qc-ignored-1", "Ignored", 16500, 300], ["qc-fold-0", "Fold", 6000, 3000]].map(([id, name, at, side]) => ({
      type: "Feature",
      id,
      geometry: { type: "Polygon", coordinates: [[[at, 1000], [at + side, 1000], [at + side, 1000 + side], [at, 1000 + side], [at, 1000]]] },
      properties: { objectType: "annotation", classification: { name }, qc: true },
    })),
  ] },
});

// ---- the snapshot, and the site ----
const snap = mkdtempSync(join(tmpdir(), "patina-view-only-snap-"));
run(["publish-static", "--out", snap, "--project", pid]);
const site = mkdtempSync(join(tmpdir(), "patina-view-only-site-"));
cpSync("deploy/cloudflare/public", site, { recursive: true });
execFileSync("deploy/cloudflare/scripts/app.sh", [dist, join(site, "app")], { stdio: "inherit" });
execFileSync("node", ["deploy/cloudflare/scripts/stamp.mjs", site], { stdio: "inherit" });

// The data catalog, as scripts/catalog.py lists it: one dataset with one
// generated slide, its zoomed-out levels in a tile pack.
const PACKED = "patina:synthetic?size=30000x20000";
const packs = mkdtempSync(join(tmpdir(), "patina-view-only-packs-"));
const packed = JSON.parse(execFileSync(bin, ["pack-tiles", "--out", packs, "--max-mpx", "4"], { input: `${PACKED}\n` }));
const list = (path, value) => {
  mkdirSync(join(site, "catalog-data", path, ".."), { recursive: true });
  writeFileSync(join(site, "catalog-data", path), typeof value === "string" ? value : JSON.stringify(value));
};
list("datasets.json", { page: 60, slides: 1, datasets: [{ id: "made-up", title: "Made-up tissue", description: "One generated slide.", homepage: "https://example.org", citation: "doi:10.0/none", licence: "CC-BY-4.0", organs: ["skin"], stains: ["H&E", "IHC: CD20"], methods: ["H&E", "IHC"], modalities: ["brightfield", "CT"], contents: ["slides", "scans", "region-annotations"], slides: 1, pages: 1 }], elsewhere: [
  { id: "zipped", title: "Zipped tissue", description: "Slides in zip files.", homepage: "https://example.org", citation: "doi:10.0/zip", licence: "CC-BY-4.0", organs: ["breast"], stains: ["H&E", "IHC"], methods: ["H&E", "IHC"], modalities: ["brightfield"], contents: ["slides"], slides: 4212, bytes: 517445102994, needs: "download", why: ["zip"] },
  { id: "unlicensed", title: "Unlicensed tissue", description: "", homepage: "", citation: "", licence: "NOASSERTION", organs: ["eye"], stains: ["H&E"], methods: ["H&E"], modalities: ["brightfield"], contents: ["slides"], slides: 10, bytes: 1e10, needs: "app", why: ["no-licence"] },
] });
list("made-up/0.json", [{ image: packed.image, name: "MADE-UP-1", case: "CASE-1", fields: { Stain: "H&E", Organ: "skin" }, outlines: "https://made-up.s3.amazonaws.com/outlines.xml" }]);
// The same slide on the second page, for a longer list (below).
list("made-up/1.json", [{ image: packed.image, name: "MADE-UP-1", case: "CASE-1", fields: {} }]);
list("made-up/outlines.json", { prefix: "catalog-made-up-l", classes: { Tumor: { name: "Tumor", color: [200, 0, 0], cell: false, stamp: { published: "Tumor" } } }, properties: { objectType: "annotation", isLocked: true, catalogLayer: "made-up/l", catalogInfo: { title: "Outlines of the publisher", maker: "Someone" }, patina: { author: "Someone", description: "Outlines" } } });
// Its patient's scans; the lists say so only where they are tried.
list("made-up/scans.json", { "CASE-1": [["1".repeat(8) + "-1111-4111-8111-111111111111", "CT", "CHEST", "chest", 90], ["2".repeat(8) + "-1111-4111-8111-111111111111", "MR", "AX T2", "pelvis", 24, "idc-2"]] });
// The dataset's bucket, which can be away.
let bucketAway = false;
const realFetch = globalThis.fetch;
globalThis.fetch = async (url, init) => {
  if (String(url) !== "https://made-up.s3.amazonaws.com/outlines.xml") {
    // Node unpacks an answer but still calls it packed; Cloudflare does not.
    const r = await realFetch(url, init);
    if (!r.headers.has("content-encoding")) return r;
    const headers = new Headers(r.headers);
    ["content-encoding", "content-length"].forEach((h) => headers.delete(h));
    return new Response(r.body, { status: r.status, headers });
  }
  if (bucketAway) return new Response("away", { status: 503 });
  const corners = [[5000, 5000], [15000, 5000], [15000, 12000]].map(([x, y], i) => `<Coordinate Order="${i}" X="${x}" Y="${y}" />`).join("");
  return new Response(`<ASAP_Annotations><Annotations><Annotation Name="Annotation 0" Type="Polygon" PartOfGroup="Tumor"><Coordinates>${corners}</Coordinates></Annotation></Annotations></ASAP_Annotations>`);
};
list("made-up/all.tsv", `image\tcase\tslide\tstain\torgan\tmarks\tscans\tstains\torgans\n${packed.image}\tCASE-1\tMADE-UP-1\tH&E\tskin of trunk\tTumour outlines\t\tH&E\tskin\n`);
list("made-up/facets.json", { stain: [["H&E", 1]], organ: [["skin", 1]], marks: [["Tumour outlines", 1]] });
list(`images/${packed.image.slice(0, 2)}.json`, { [packed.image]: ["made-up", 0, PACKED] });

// R2, from a folder: what the Worker reads. Tiles not in it come from the
// tile server (below), and are kept in memory as R2 would keep them.
function folderBucket(dir) {
  const kept = new Map();
  return {
    async get(key, { range } = {}) {
      if (kept.has(key)) {
        const { bytes: all, type } = kept.get(key);
        const bytes = range ? all.slice(range.offset, range.offset + range.length) : all;
        return { size: all.byteLength, httpMetadata: { contentType: type }, arrayBuffer: async () => new Uint8Array(bytes).buffer, text: async () => new TextDecoder().decode(bytes), body: new Blob([bytes]).stream() };
      }
      const p = join(dir, key);
      if (!key || key.includes("..") || !existsSync(p) || !statSync(p).isFile()) return null;
      const b = readFileSync(p);
      return {
        httpMetadata: {},
        arrayBuffer: async () => b.buffer.slice(b.byteOffset, b.byteOffset + b.length),
        text: async () => b.toString("utf8"),
        body: Readable.toWeb(createReadStream(p)),
      };
    },
    async put(key, bytes, opts) {
      kept.set(key, { bytes, type: opts?.httpMetadata?.contentType });
    },
  };
}
const TYPES = { ".html": "text/html", ".js": "text/javascript", ".mjs": "text/javascript", ".css": "text/css", ".wasm": "application/wasm", ".svg": "image/svg+xml", ".jpg": "image/jpeg", ".png": "image/png", ".json": "application/json" };
const assets = {
  async fetch(request) {
    let path = decodeURIComponent(new URL(request.url).pathname);
    if (path.endsWith("/")) path += "index.html";
    const p = resolve(site, "." + path);
    if (!p.startsWith(resolve(site)) || !existsSync(p) || !statSync(p).isFile()) return new Response("not found", { status: 404 });
    return new Response(readFileSync(p), { headers: { "content-type": TYPES[extname(p)] ?? "application/octet-stream" } });
  },
};
const worker = (await import(pathToFileURL(resolve("deploy/cloudflare/src/worker.js")).href)).default;
const bucket = folderBucket(snap);
await bucket.put(`packs/overview/1/${packed.image}.pack`, new Uint8Array(readFileSync(packed.file)));
// The tile server container, played by the server itself: generated
// slides are not public, so it is asked as the administrator.
const tileServer = {
  getByName: () => ({
    fetch: (r) => {
      const u = new URL(r.url);
      return fetch(origin + u.pathname + u.search, { headers: { authorization: `Bearer ${login.token}` } });
    },
  }),
};
// Usage counts (deploy/cloudflare/src/usage.js), kept to look at. Headless
// Chromium's own user agent is skipped as a robot's, so the browser says it
// is a person's (for all of it: a page's own setting misses the beacon sent
// as it closes).
const rows = [];
// The month's budget for the tile server is spent: catalog slides show what
// their pack holds.
const LEDGER = { getByName: () => ({ lease: async () => ({ ok: false, why: "paused" }), state: async () => ({ paused: true, until: "2027-01-01T00:00:00.000Z" }), viewed: async () => {}, stored: async () => {} }) };
const env = { SNAPSHOT: bucket, TILES: bucket, ASSETS: assets, TILE_SERVER: tileServer, EVENTS: { writeDataPoint: (p) => rows.push(p) } };
const PERSON = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36";
const ctx = { waitUntil: (p) => p?.catch?.(() => {}) };
const refused = [];
// Asked for by a visitor's page, though only someone signed in has them.
const notThere = [];
// Tiles of these channels are held back, as when the tile server still has
// to render them.
const held = { channels: new Set(), waiting: [], failing: false, failed: 0 };
const release = () => {
  held.channels.clear();
  held.waiting.splice(0).forEach((go) => go());
};
const sitePort = await freePort();
const siteOrigin = `http://127.0.0.1:${sitePort}`;
const http = createServer(async (req, res) => {
  try {
    if (held.failing && req.url.includes("/tiles/")) {
      held.failed += 1;
      res.writeHead(500);
      return res.end("the tile server is away");
    }
    const c = req.url.match(/\/tiles\/.*[?&]c=(\d+)/)?.[1];
    if (c && held.channels.has(+c)) await new Promise((go) => held.waiting.push(go));
    const body = req.method === "GET" || req.method === "HEAD" ? undefined : Readable.toWeb(req);
    const request = new Request(siteOrigin + req.url, { method: req.method, headers: req.headers, body, duplex: "half" });
    const r = await worker.fetch(request, env, ctx);
    if (r.status === 404 && /^\/api\/v1\/(home|my-work)\b/.test(req.url)) notThere.push(req.url);
    if (r.status === 405 || req.url.includes("/null")) refused.push(`${req.method} ${req.url}`);
    const headers = Object.fromEntries(r.headers);
    res.writeHead(r.status, headers);
    if (r.body) for await (const chunk of r.body) res.write(chunk);
    res.end();
  } catch (e) {
    res.writeHead(500);
    res.end(String(e));
  }
});
await new Promise((ok) => http.listen(sitePort, "127.0.0.1", ok));
process.on("exit", () => http.close());

// The accounts server behind the site (docs/view-only.md, "Accounts"): a
// second Patina server, which answers only the Worker. People sign in there
// with a provider; the test signs in with a password, straight at the
// server, and hands the browser its cookie.
const SECRET = "e2e-".padEnd(40, "x");
const accountsPort = await freePort();
// As of someone who signs in with an e-mail address.
const LONG_NAME = "jo.withquitealongname@pathologydepartment.example.org";
async function startAccounts() {
  const dir = mkdtempSync(join(tmpdir(), "patina-accounts-"));
  writeFileSync(join(dir, "proxy.secret"), SECRET);
  const machines = "machines-".padEnd(40, "x");
  writeFileSync(join(dir, "machines.secret"), machines);
  // Google Cloud, which starts a machine for each run of cell detection, and
  // several for a whole slide.
  const google = createServer(async (req, res) => {
    if (req.url === "/token") return res.end('{"access_token":"t"}');
    let body = "";
    for await (const part of req) body += part;
    const { containerOverrides, taskCount = 1 } = JSON.parse(body).overrides;
    const [{ value }] = containerOverrides[0].env;
    for (let task = 0; task < taskCount; task++) {
      const machine = spawn(bin, ["worker", "exec"], { stdio: "inherit", env: { ...process.env, PATINA_JOB: value, CLOUD_RUN_TASK_INDEX: String(task), PATINA_SERVER: `http://127.0.0.1:${accountsPort}`, PATINA_WORKER_NAME: "detect", PATINA_TOKEN: machines, PATINA_PROXY_SECRET: SECRET } });
      process.on("exit", () => machine.kill());
    }
    res.end("{}");
  });
  await new Promise((ok) => google.listen(0, "127.0.0.1", ok));
  process.on("exit", () => google.close());
  const api = `http://127.0.0.1:${google.address().port}`;
  writeFileSync(join(dir, "server.toml"), `[server]\ntrusted_proxy = "worker"\nproxy_secret_file = ${JSON.stringify(join(dir, "proxy.secret"))}\n[limits]\npersonal_groups = true\nmax_projects_per_user = 5\nanalysis_admins_only = true\n[limits.detection]\nmax_area_mm2 = 1\nruns_per_day = 2\nruns_per_day_everyone = 50\n[limits.detection.whole_slide]\nmax_tissue_mm2 = 600\nruns_per_day = 1\nruns_per_day_everyone = 5\n[jobs]\ntoken_file = ${JSON.stringify(join(dir, "machines.secret"))}\n[jobs.cloud_run]\njob = "projects/p/locations/r/jobs/cells"\napi = "${api}"\ntoken_url = "${api}/token"\ntiles_per_machine = 60\n`);
  execFileSync(bin, ["--data", dir, "user", "add", LONG_NAME], { env: { ...process.env, PATINA_PASSWORD: PASSWORD }, stdio: "inherit" });
  const accounts = spawn(bin, ["--data", dir, "--addr", `127.0.0.1:${accountsPort}`, "--https-proxy"], { stdio: ["ignore", "pipe", "inherit"] });
  process.on("exit", () => accounts.kill());
  await new Promise((ok) => accounts.stdout.on("data", (d) => String(d).includes("Patina server on") && ok()));
  Object.assign(env, { ACCOUNTS_ORIGIN: `http://127.0.0.1:${accountsPort}`, ACCOUNTS_SECRET: SECRET });
}
async function sessionCookie() {
  const r = await realFetch(`${env.ACCOUNTS_ORIGIN}/api/v1/auth/session`, {
    method: "POST",
    headers: { "content-type": "application/json", "x-patina-csrf": "1", "x-patina-proxy-secret": SECRET },
    body: JSON.stringify({ login: LONG_NAME, password: PASSWORD, client: "e2e" }),
  });
  const [name, value] = r.headers.getSetCookie()[0].split(";")[0].split("=");
  return { name, value, url: siteOrigin.replace("http:", "https:"), secure: true, httpOnly: true, sameSite: "Lax" };
}

// ---- the browser ----
// Not marked as driven by a program, whose visits the site leaves out.
const browser = await chromium.launch({
  args: [`--user-agent=${PERSON}`, "--disable-blink-features=AutomationControlled", "--use-angle=swiftshader", "--enable-unsafe-swiftshader", "--ignore-gpu-blocklist"],
});
let last = null;
async function freshPage(viewport = { width: 1280, height: 800 }) {
  const context = await browser.newContext({ viewport, ...(viewport.width < 600 ? { isMobile: true, hasTouch: true } : {}) });
  const page = await context.newPage();
  last = page;
  const errors = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  page.on("response", (r) => r.status() >= 400 && console.error(`[${r.status()}] ${r.request().method()} ${r.url().replace(siteOrigin, "")}`));
  page.on("console", (m) => {
    if (m.type() === "error" || process.env.VERBOSE) console.error(`[page ${m.type()}] ${m.text()}`);
  });
  return { context, page, errors };
}
async function waitFor(page, fn, arg, timeout = 120000) {
  const end = Date.now() + timeout;
  while (Date.now() < end) {
    try {
      const v = await page.evaluate(fn, arg);
      if (v) return v;
    } catch {}
    await new Promise((r) => setTimeout(r, 100));
  }
  throw new Error("timed out");
}
const shot = (page, name) => page.screenshot({ path: join(out, `view-only-${name}.png`) });
const taskNames = (page) => page.locator('nav[aria-label="Task"] button').evaluateAll((bs) => bs.map((b) => b.getAttribute("aria-label") || b.textContent.trim()));
/// "View only" is on the page, nothing covers it, and it says why.
async function saysViewOnly(page, where, why, link) {
  const label = page.getByRole("button", { name: "View only" });
  check((await label.count()) === 1, `${where} does not say that it is view-only`);
  await label.click();
  await page.getByText(why).waitFor({ timeout: 5000 });
  if (link) check(await page.getByRole("link", { name: link, exact: true }).last().isVisible(), `${where} does not lead to ${link}`);
  await page.keyboard.press("Escape");
  check(!(await page.getByText(why).count()), `Esc leaves the reason open on ${where}`);
}
const H = sid(he);
const M = sid(mif);

try {
  // ---- the front page links each slide to the new viewer ----
  {
    const { page, context } = await freshPage();
    await page.goto(`${siteOrigin}/`);
    const card = page.locator(`#gallery a.slide[data-slide="${M}"]`);
    await card.waitFor({ timeout: 30000 });
    const link = await card.getAttribute("href");
    check(link === `/app/#/projects/${pid}/slides/${M}`, `the front page links to ${link}`);
    check(!(await page.getByRole("link", { name: "Sign in" }).count()), "a site without accounts offers Sign in on its front page");
    await context.close();
  }

  // ---- Home, then a project, then a slide, with no sign-in ----
  {
    const { page, context, errors } = await freshPage();
    let demos = 0;
    page.on("request", (r) => (demos += r.url().endsWith("/guides/tours/index.json")));
    await page.goto(`${siteOrigin}/app/`);
    await page.getByRole("link", { name: /^Examples/ }).waitFor({ timeout: 30000 });
    // This copy of the site has no demos: it asks for them, but not again and again.
    await page.waitForTimeout(1500);
    check(demos >= 1 && demos <= 2, `Home asked for the list of demos ${demos} times`);
    check(!(await page.getByRole("heading", { name: /Sign in/ }).count()), "a view-only site asks to sign in");
    check(await page.getByText(/view only/).isVisible(), "Home does not say the site is view only");
    await shot(page, "home");
    await saysViewOnly(page, "Home", /not change it.*use the Patina app/, "Get the app");
    const places = page.getByRole("navigation", { name: "Places" });
    check(JSON.stringify(await places.locator("a, button").allInnerTexts()) === JSON.stringify(["Home", "Projects", "Viewer", "Catalog", "View only", "Help"]), `the rail holds ${await places.locator("a, button").allInnerTexts()}`);
    // Benchmarks is for people who are signed in: its address goes Home.
    await page.evaluate(() => void (location.hash = "#/benchmarks"));
    await page.waitForTimeout(500);
    check((await places.locator('[aria-current="page"]').innerText()) === "Home" && !(await page.getByText("Method performance by image type and tissue").count()), "a visitor sees Benchmarks");
    await page.getByRole("heading", { name: "Home", level: 1 }).waitFor();
    await places.getByRole("link", { name: "Catalog" }).click();
    await page.getByRole("link", { name: /Made-up tissue/ }).click();
    await page.getByText("MADE-UP-1").first().waitFor({ timeout: 10000 });
    await places.getByRole("link", { name: "Projects" }).click();
    // Back in the catalog, its dataset is still open.
    await places.getByRole("link", { name: "Catalog" }).click();
    await page.getByText("MADE-UP-1").first().waitFor({ timeout: 10000 });
    await places.getByRole("link", { name: "Projects" }).click();
    await page.getByRole("link", { name: /^Examples/ }).click();
    await page.getByRole("link", { name: "Synthetic H&E" }).click();
    await waitFor(page, (s) => window.patina?.page?.()?.place?.slide === s, H);
    check(JSON.stringify(await taskNames(page)) === JSON.stringify(["Look", "Cells", "Compare"]), `tasks are ${await taskNames(page)}`);
    const card = page.locator("section.card.left");
    await card.getByRole("button", { name: /Tumour region/ }).waitFor({ timeout: 30000 });
    await shot(page, "viewer");
    await saysViewOnly(page, "a slide", /not change it.*use the Patina app/, "Get the app");
    // An annotation's details: read, not edited.
    await card.getByRole("button", { name: /Tumour region/ }).click();
    const right = page.locator("section.card.right");
    await right.getByRole("heading", { name: "Tumour region" }).waitFor({ timeout: 10000 });
    check(!(await right.getByLabel("Name").count()), "the name can be edited on a view-only site");
    check(!(await right.getByRole("button", { name: /Delete/ }).count()), "an annotation can be deleted on a view-only site");
    check(await right.getByText("Tumor").isVisible(), "the details do not show the class");
    // What slide QC outlined is not among the annotations, says what it is,
    // is off until asked for, and can still hide the background (#343): in
    // white on H&E, or black when switched, with flagged areas in grey.
    check((await card.locator("ul.anns li").count()) === 1, "slide QC's outlines are listed as annotations");
    check(!(await card.getByText("Ignored").count()), "a visitor is shown the word Ignored");
    check(await card.getByText(/automatic check of the slide/).isVisible(), "nothing says what slide QC is");
    const qcOn = () => page.evaluate(() => window.patina.page().commands.find((c) => c.id === "view.qc-outlines").on);
    check((await qcOn()) === false, "slide QC's outlines are on for a visitor");
    await card.getByRole("button", { name: "Show slide QC outlines" }).click();
    await card.getByText("Too small to measure (2)").waitFor({ timeout: 10000 });
    check((await qcOn()) === true, "slide QC's outlines can't be switched on");
    await page.waitForTimeout(500);
    await shot(page, "slide-qc-on");
    await card.getByRole("button", { name: "Hide slide QC outlines" }).click();
    const fillIs = (c) => waitFor(page, (c) => window.patina.page().slide.background_fill === c, c);
    await card.getByLabel("Hide the background").check();
    await fillIs("white");
    await card.getByLabel("Hide flagged areas too, in grey").check();
    await page.waitForTimeout(500);
    await shot(page, "slide-qc-white");
    const cover = card.getByRole("group", { name: "Cover the background in" });
    await cover.getByRole("button", { name: "Black" }).click();
    await fillIs("black");
    await page.waitForTimeout(500);
    await shot(page, "slide-qc-black");
    await cover.getByRole("button", { name: "White" }).click();
    await card.getByLabel("Hide the background").uncheck();
    // The menu: no sign out, the classic viewer and the front page.
    await page.getByRole("button", { name: "Menu" }).click();
    check(!(await page.getByRole("menuitem", { name: /Sign out/ }).count()), "the menu offers Sign out");
    check((await page.getByRole("menuitem", { name: "Classic web viewer" }).getAttribute("href")) === "/app/classic.html", "the classic viewer link is wrong");
    check(await page.getByRole("menuitem", { name: "About Patina" }).isVisible(), "no way back to the front page");
    await page.getByRole("button", { name: "Menu" }).click();
    // The slide's name opens a menu: the front page, all examples, this
    // project's slides; it no longer hides the strip at the bottom.
    await page.locator("header.where .slidename").click();
    const sm = page.locator(".slidemenu");
    await sm.waitFor({ timeout: 5000 });
    check((await sm.getByRole("link", { name: "Patina's front page" }).getAttribute("href")) === "/", "the slide menu has no front page");
    check(await sm.getByRole("link", { name: "All examples" }).isVisible(), "the slide menu has no All examples");
    check((await sm.getByRole("button", { name: /Synthetic/ }).count()) >= 2, "the slide menu lists no slides");
    check(await page.locator(".filmstrip:not(.shut)").isVisible(), "the slide menu hid the strip");
    await shot(page, "slide-menu");
    await page.locator("header.where .slidename").click();
    // The way out: back to the project's slides, then Patina's front page.
    await page.getByRole("link", { name: "Back to Examples" }).click();
    await page.getByRole("heading", { name: "Examples" }).waitFor({ timeout: 10000 });
    check((await page.locator("header.top a.brand").getAttribute("href")) === "/", "Patina does not lead to the front page");
    check(errors.length === 0, `page errors: ${errors.join("; ")}`);
    await context.close();
  }

  // ---- a link made for the classic viewer, to the multiplex slide with
  // cells ----
  {
    const { page, context, errors } = await freshPage();
    await page.goto(`${siteOrigin}/app/#project=${pid}&slide=${M}&view=4000,3000,0.1`);
    await waitFor(page, (s) => window.patina?.page?.()?.place?.slide === s, M);
    check(page.url().endsWith(`#/projects/${pid}/slides/${M}?view=4000,3000,0.1`) || page.url().includes(`#/projects/${pid}/slides/${M}`), `the old link went to ${page.url()}`);
    await waitFor(page, () => window.patina.page().slide.detections > 100, undefined, 120000);
    await page.locator('nav[aria-label="Task"]').getByRole("button", { name: "Cells", exact: true }).click();
    const card = page.locator("section.card.left");
    await card.locator("ul.types").waitFor({ timeout: 30000 });
    check(!(await card.getByText("Find more cells").count()), "a view-only site offers the cell detector");
    await page.waitForTimeout(1500);
    await shot(page, "cells");
    // The channels chosen are in the address, so they are there after a
    // reload and in a link; those the slide opens with are not (#1091).
    const showing = () => page.evaluate(() => window.patina.page().slide.display.channels.map((c) => (c.visible ? c.color : "")).join());
    const before = await showing();
    check(!page.url().includes("channels="), `the address of a slide as it opens holds its channels: ${page.url()}`);
    await page.evaluate(async () => {
      const on = window.patina.page().slide.display.channels.map((c) => c.visible);
      await window.patina.act("image.set-channel", { index: on.indexOf(true), visible: false });
      await window.patina.act("image.set-channel", { index: 5, visible: true, color: "#12ab9f" });
    });
    await waitFor(page, () => /channels=/.test(location.hash) && location.hash.includes("5:12ab9f"));
    const chosen = await showing();
    check(chosen !== before, "no channel changed");
    await page.reload();
    await waitFor(page, (s) => window.patina?.page?.()?.place?.slide === s, M);
    await waitFor(page, (want) => window.patina.page().slide.display.channels.map((c) => (c.visible ? c.color : "")).join() === want, chosen, 15000);
    check(page.url().includes("5:12ab9f"), `the address lost the channels: ${page.url()}`);
    // Another slide has its own, and back to the usual ones the address is short again.
    await page.evaluate(() => window.patina.act("image.reset-channels"));
    await waitFor(page, () => !location.hash.includes("5:12ab9f"));
    await page.locator(".strip").getByRole("button", { name: "Synthetic H&E" }).click();
    await waitFor(page, (s) => window.patina.page().place?.slide === s, H);
    check(!page.url().includes("channels="), `another slide has the channels in its address: ${page.url()}`);
    // Nobody has looked for cells there: that is not to say it has none (#1094).
    await page.locator('nav[aria-label="Task"]').getByRole("button", { name: "Cells", exact: true }).click();
    await card.getByText("No cells have been detected or outlined on this slide.").waitFor({ timeout: 10000 });
    check(errors.length === 0, `page errors: ${errors.join("; ")}`);
    await context.close();
  }

  // ---- the cells' measurements come after the cells, however slow those
  // are, and never hold up the page; without any there is no way offered to
  // make them, which this site can't ----
  for (const measured of [true, false]) {
    const { page, context } = await freshPage();
    await page.addInitScript(() => {
      window.held = [];
      const open = XMLHttpRequest.prototype.open;
      XMLHttpRequest.prototype.open = function (method, url, later, ...rest) {
        if (later === false && String(url).includes("/detections")) window.held.push(url);
        return open.call(this, method, url, later, ...rest);
      };
    });
    await page.route(/part=outlines/, async (route) => { await new Promise((ok) => setTimeout(ok, 3000)); await route.continue(); });
    if (!measured) await page.route(/part=values/, (route) => route.fulfill({ status: 204 }));
    await page.goto(`${siteOrigin}/app/#/projects/${pid}/slides/${M}`);
    await waitFor(page, () => window.patina?.page?.()?.slide?.detections > 100);
    await page.locator('nav[aria-label="Task"]').getByRole("button", { name: "Cells", exact: true }).click();
    const card = page.locator("section.card.left");
    await card.getByRole("heading", { name: "Markers" }).waitFor({ timeout: 30000 });
    const seen = measured ? card.locator("ul.markers li").first() : card.getByText(/no marker intensities, so/);
    await seen.waitFor({ timeout: 15000 }).catch(() => check(false, `${measured ? "the cells' markers never show" : "cells without measurements don't say so"}`));
    if (measured) {
      await card.getByRole("button", { name: /not gated/ }).first().click();
      await card.locator("svg.hist rect").first().waitFor({ timeout: 10000 }).catch(() => check(false, "a marker has no histogram"));
    }
    check(!(await card.getByRole("button", { name: /Measure the markers/ }).count()), "a visitor is offered to measure the markers");
    check(!(await page.evaluate(() => window.held.length)), "the page stood still while it fetched the measurements");
    await shot(page, measured ? "markers" : "markers-none");
    await context.close();
  }

  // ---- switching channels while their tiles are slow: the picture
  // follows at once with the channels it has, and the rest fill in ----
  {
    const { page, context, errors } = await freshPage();
    await page.goto(`${siteOrigin}/app/#/projects/${pid}/slides/${M}`);
    await waitFor(page, (s) => window.patina?.page?.()?.place?.slide === s, M);
    const show = (on) => page.evaluate(async (on) => {
      for (let i = 0; i < 6; i++) await window.patina.run("image.set-channel", { index: i, visible: on.includes(i) });
    }, on);
    const settled = () => waitFor(page, async () => !(await window.patina.state()).tiles_loading);
    // The middle of the slide, clear of the cards.
    const picture = async () => (await page.screenshot({ clip: { x: 500, y: 250, width: 400, height: 300 } })).toString("base64");
    const title = page.locator("section.card.left").getByText(/\d of 6/);
    // Tiles keep the channels they have loaded, and a slide opens with all
    // of them: so choose three first, then go somewhere not loaded yet.
    await settled();
    await show([0, 1, 2]);
    await page.evaluate(() => window.patina.act("view.set", { center: [4000, 3000], zoom: 0.8 }));
    await page.waitForTimeout(500);
    await settled();
    await page.waitForTimeout(500);
    const before = await picture();
    held.channels = new Set([3, 4, 5]);
    await show([0, 3]);
    await show([0, 4, 5]);
    await page.waitForTimeout(1500);
    const partial = await picture();
    check(held.waiting.length > 0, "no tile was held back, so nothing was tested");
    check(partial !== before, "the picture stays on the old channels while the new ones load");
    check(/loading/.test(await title.first().textContent()), "nothing says the channels are loading");
    await shot(page, "channels-loading");
    release();
    await settled();
    await page.waitForTimeout(500);
    check((await picture()) !== partial, "the new channels never appeared");
    check(!/loading/.test(await title.first().textContent()), "the channels still say loading");
    await shot(page, "channels");
    check(errors.length === 0, `page errors: ${errors.join("; ")}`);
    await context.close();
  }

  // ---- where people look is counted, said, and can be turned off ----
  {
    // The parts above can leave a look too: pressing an annotation's row moves the view.
    const earlier = rows.length;
    const looks = () => rows.slice(earlier).filter((r) => r.blobs[0] === "look");
    const { page, context, errors } = await freshPage();
    let moved = "";
    const look = async () => {
      await page.goto(`${siteOrigin}/app/#/projects/${pid}/slides/${M}`);
      await waitFor(page, (s) => window.patina?.page?.()?.place?.slide === s, M);
      await waitFor(page, async () => !(await window.patina.state()).tiles_loading);
      await page.waitForTimeout(2500);
      const view = () => page.evaluate(() => JSON.stringify(window.patina.page().place.view));
      const opened = await view();
      await page.mouse.move(640, 400);
      // A view that moves over 3 s after the scroll isn't taken for the
      // visitor's doing (track.js), and a busy machine can draw that late:
      // scroll again until the view follows promptly.
      for (let tries = 0; tries < 5; tries++) {
        const from = await view();
        const scrolled = Date.now();
        await page.mouse.wheel(0, -300);
        while ((await view()) === from && Date.now() - scrolled < 8000) await page.waitForTimeout(100);
        if (Date.now() - scrolled < 1500) break;
      }
      await page.waitForTimeout(6000);
      moved =`${opened} to ${await view()}`;
      await page.goto(`${siteOrigin}/privacy/`); // leaving sends the totals
      await page.waitForTimeout(500);
    };
    await look();
    check(looks().length > 0, `looking at a slide counted nothing (the view went from ${moved})`);
    for (const r of looks()) {
      const [, zoom, col, row, seconds] = r.doubles;
      const size = 512 * 2 ** zoom;
      check(r.blobs[1] === pid && r.blobs[2] === M && r.blobs[3] === "app", `a look is filed under ${r.blobs}`);
      check(r.blobs[4] === "" && r.blobs[5] === "", "a look keeps a country or device");
      check(/^\d(,\d)*$/.test(r.blobs[6]), `a look's channels are ${r.blobs[6]}`);
      check(col * size < 8000 && row * size < 6000 && seconds > 0 && seconds < 15, `an odd look: ${r.doubles}`);
    }
    // The privacy page turns it off, for this browser.
    await page.getByText("Counting is on in this browser").waitFor({ timeout: 5000 });
    await shot(page, "privacy");
    await page.getByRole("button", { name: "Turn counting off" }).click();
    await page.getByText("Counting is off in this browser").waitFor({ timeout: 5000 });
    const before = looks().length;
    await look();
    check(looks().length === before, "looks are counted after being turned off");
    check((await context.cookies()).length === 0, "the site set a cookie");
    // Turned on again, a reload of the page leaves it on.
    await page.getByRole("button", { name: "Turn counting on" }).click();
    await page.reload();
    await page.getByText("Counting is on in this browser").waitFor({ timeout: 5000 });
    check(errors.length === 0, `page errors: ${errors.join("; ")}`);
    await context.close();
  }
  // ---- a browser can be left out of every count by opening a link ----
  // Cloudflare adds its counting script to the end of each page; here a
  // stand-in does, and says when it ran.
  for (const [who, link, driven] of [["a visitor", null, false], ["someone who opened the link", "/privacy/#do-not-count", false], ["a test's browser", null, true]]) {
    const { page, context, errors } = await freshPage();
    let visits = 0;
    const CLOUDFLARE = "https://static.cloudflareinsights.com/beacon.min.js";
    await context.route(CLOUDFLARE, (r) => r.fulfill({ contentType: "text/javascript", headers: { "access-control-allow-origin": "*" }, body: 'fetch("/cdn-cgi/rum", { method: "POST" })' }));
    await context.route("**/cdn-cgi/rum", (r) => {
      visits += 1;
      return r.fulfill({ status: 204 });
    });
    await context.route((u) => u.origin === siteOrigin && /(\/|\.html)$/.test(u.pathname), async (r) => {
      const res = await r.fetch();
      const html = await res.text();
      return r.fulfill({ response: res, body: html.replace(/<\/body>/, `<script type="module" src="${CLOUDFLARE}"></script></body>`) });
    });
    if (driven) await context.addInitScript(() => Object.defineProperty(Navigator.prototype, "webdriver", { get: () => true }));
    if (link) {
      await page.goto(siteOrigin + link);
      await page.getByText("Counting is off in this browser").waitFor({ timeout: 5000 });
      check(!page.url().includes("#"), "the link's ending stays in the address");
    }
    const before = rows.length;
    await page.goto(`${siteOrigin}/look/#${pid}/${H}`);
    await page.waitForTimeout(1500);
    // Close enough for full-detail tiles, which the Worker counts.
    await page.locator("canvas").first().hover();
    for (let i = 0; i < 12; i++) await page.mouse.wheel(0, -500);
    await page.waitForTimeout(2500);
    await shot(page, `counted-look-${driven ? "driven" : link ? "link" : "visitor"}`);
    await page.goto(`${siteOrigin}/app/#/projects/${pid}/slides/${H}`);
    await waitFor(page, (s) => window.patina?.page?.()?.place?.slide === s, H);
    await waitFor(page, async () => !(await window.patina.state()).tiles_loading);
    await page.goto(`${siteOrigin}/`);
    await page.waitForTimeout(1000);
    const events = new Set(rows.slice(before).map((r) => r.blobs[0]));
    if (link || driven) {
      check(!visits, `${who} counts as ${visits} page visits`);
      check(!events.size, `${who} is counted: ${[...events]}`);
    } else {
      check(visits === 3, `${who}'s 3 page visits count as ${visits}`);
      for (const e of ["quicklook_open", "full_res_tile", "viewer_open"]) check(events.has(e), `${who}'s ${e} is not counted`);
    }
    check(errors.length === 0, `page errors, ${who}: ${errors.join("; ")}`);
    await context.close();
  }
  // The notice shows until it is closed, on a laptop and a phone.
  for (const [name, size] of [["laptop", undefined], ["phone", { width: 390, height: 844 }]]) {
    const { page, context } = await freshPage(size);
    await page.goto(`${siteOrigin}/app/#/projects/${pid}/slides/${H}`);
    const notice = page.getByLabel("Privacy notice");
    await notice.waitFor({ timeout: 120000 });
    await page.waitForTimeout(1500);
    await shot(page, `notice-${name}`);
    await notice.getByRole("button", { name: "OK" }).click();
    check(!(await notice.count()), "the privacy notice does not close");
    await page.reload();
    await waitFor(page, (s) => window.patina?.page?.()?.place?.slide === s, H);
    await page.waitForTimeout(1500);
    check(!(await notice.count()), "the privacy notice came back");
    if (name === "phone") {
      // The background is hidden from the sheet, by the same controls.
      const box = page.getByLabel("Hide the background");
      if (!(await box.isVisible())) await page.locator('nav[aria-label="Task"]').getByRole("button", { name: "Look", exact: true }).click();
      await box.scrollIntoViewIfNeeded();
      await box.check();
      await page.getByRole("group", { name: "Cover the background in" }).getByRole("button", { name: "White" }).waitFor({ timeout: 5000 });
      check((await page.evaluate(() => window.patina.page().slide.background_fill)) === "white", "the background is not hidden in white on a phone");
      await page.waitForTimeout(500);
      await shot(page, "slide-qc-phone");
    }
    await page.goto(`${siteOrigin}/terms/`);
    await shot(page, `terms-${name}`);
    await page.goto(`${siteOrigin}/privacy/`);
    check(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1), "the privacy page scrolls sideways");
    await shot(page, `privacy-${name}`);
    await context.close();
  }

  // ---- the tile server is away for a while: tiles that failed load by
  // themselves once it is back, and those the view has left meanwhile are
  // no longer counted as errors ----
  {
    const { page, context, errors } = await freshPage();
    held.failing = true;
    await page.goto(`${siteOrigin}/app/#/projects/${pid}/slides/${M}`);
    await waitFor(page, (s) => window.patina?.page?.()?.place?.slide === s, M);
    // The whole slide's tiles fail first, then those of a closer view.
    const whole = await waitFor(page, async () => { const s = await window.patina.state(); return !s.tiles_loading && s.tile_errors; });
    await page.evaluate(() => window.patina.act("view.set", { center: [2000, 1500], zoom: 0.8 }));
    await waitFor(page, async (n) => (await window.patina.state()).tile_errors > n, whole);
    held.failing = false;
    check(held.failed > 0, "no tile failed, so nothing was tested");
    await waitFor(page, async () => { const s = await window.patina.state(); return s.tile_errors === 0 && !s.tiles_loading; }, undefined, 30000)
      .catch(() => check(false, "failed tiles were not tried again"));
    await shot(page, "tiles-recovered");
    check(errors.length === 0, `page errors: ${errors.join("; ")}`);
    await context.close();
  }

  // ---- the data catalog: datasets, a slide, its pack ----
  for (const viewport of [{ width: 1280, height: 800 }, { width: 390, height: 844 }]) {
    const phone = viewport.width < 600;
    const { page, context, errors } = await freshPage(viewport);
    env.LEDGER = LEDGER;
    await page.goto(`${siteOrigin}/app/`);
    await page.getByRole("link", { name: "Browse the catalog" }).click();
    await page.getByRole("heading", { name: "Data catalog" }).waitFor({ timeout: 10000 });
    await page.getByPlaceholder("Filter datasets").fill("liver");
    check(await page.getByText("0 of 3 datasets").isVisible(), "the dataset filter does not filter");
    // One that opens only in the desktop app is listed apart, and says how.
    await page.getByPlaceholder("Filter datasets").fill("");
    const apart = page.getByRole("list", { name: "For the desktop app" }).getByRole("link");
    check((await apart.count()) === 2, "the datasets for the desktop app are not on their own list");
    await shot(page, phone ? "catalog-elsewhere-phone" : "catalog-elsewhere");
    await apart.filter({ hasText: "Download required" }).click();
    await page.getByRole("heading", { name: "Zipped tissue" }).waitFor({ timeout: 10000 });
    check(await page.getByText(/inside large zip files/).isVisible(), "a dataset to download does not say why");
    check(await page.getByText(/about 123 MB each. All 4,212 take 517 GB/).isVisible(), "a dataset to download does not say how large it is");
    check((await page.getByRole("button", { name: "Send this page" }).isVisible()) === phone, "sending the page is not for phones alone");
    const inApp = page.locator('a[href="patina://catalog/zipped"]');
    check((await inApp.isVisible()) !== phone, "the link that opens the desktop app is not for computers alone");
    check((await page.getByText(/could not be read/).count()) === 0, "a dataset to download asks for a slide list");
    check(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1), "a dataset to download scrolls sideways");
    await shot(page, phone ? "catalog-download-phone" : "catalog-download");
    await page.goto(`${siteOrigin}/app/#/catalog/unlicensed`);
    await page.getByRole("heading", { name: "Desktop app only" }).waitFor({ timeout: 10000 });
    check(await page.getByText("No licence stated").isVisible(), "a dataset without a licence does not say so");
    await page.goto(`${siteOrigin}/app/#/catalog`);
    const box = () => page.getByPlaceholder("Filter datasets").boundingBox();
    const before = await box();
    await page.getByPlaceholder("Filter datasets").fill("no such thing");
    await page.getByText("No dataset fits").waitFor({ timeout: 10000 });
    if (phone) check((await box()).y === before.y, "the search box moves when nothing is found");
    await page.getByPlaceholder("Filter datasets").fill("skin");
    // The filters: a sheet on a phone, a column beside the list else.
    const pick = async (name) => {
      if (phone) await page.getByRole("button", { name: /^Filters/ }).click();
      await page.locator(phone ? "dialog" : "aside.filters").getByRole("button", { name }).click();
      if (phone) await page.locator("dialog").getByRole("button", { name: /^Show 1 / }).click();
    };
    await pick(/^CT 1/);
    check(page.url().includes("scans=CT"), "a picked filter is not in the address");
    await page.reload();
    await page.getByRole("button", { name: "Remove CT" }).waitFor({ timeout: 10000 });
    check(await page.getByText("1 of 3 datasets").isVisible(), "a dataset with CT is not found by it");
    await shot(page, phone ? "catalog-filters-phone" : "catalog-filters");
    await page.getByRole("button", { name: "Remove CT" }).click();
    await page.getByPlaceholder("Filter datasets").fill("");
    // A pick moves no other choice.
    if (phone) await page.getByRole("button", { name: /^Filters/ }).click();
    const choices = page.locator(phone ? "dialog" : "aside.filters").locator("fieldset .chip");
    const places = () => choices.evaluateAll((all) => all.map((c) => [c.firstChild.data.trim(), c.offsetLeft, c.offsetTop].join(" ")));
    const unpicked = await places();
    await choices.filter({ hasText: /^skin 1/ }).click();
    await page.getByRole("button", { name: "Remove skin" }).waitFor({ state: phone ? "attached" : "visible", timeout: 10000 });
    check(JSON.stringify(await places()) === JSON.stringify(unpicked), `a pick moves the choices: ${unpicked} became ${await places()}`);
    await choices.filter({ hasText: /^eye/ }).click();
    // Picked at the end of the filters, the results are still in view.
    if (!phone) check(await page.getByRole("link", { name: /Made-up tissue/ }).evaluate((e) => { const r = e.getBoundingClientRect(); return r.top >= 0 && r.top < innerHeight; }), "a pick leaves its results out of sight");
    if (phone) await page.locator("dialog").getByRole("button", { name: /^Show 2 / }).click();
    await page.getByRole("link", { name: /Made-up tissue/ }).click();
    await page.getByRole("heading", { name: "Made-up tissue" }).waitFor({ timeout: 10000 });
    // What was picked and its slides carry goes along; the rest does not.
    await page.getByRole("button", { name: "Remove skin" }).waitFor({ timeout: 10000 });
    check((await page.getByRole("button", { name: "Remove eye" }).count()) === 0, "a dataset is filtered by an organ none of its slides has");
    await page.getByText("1 found").waitFor({ timeout: 10000 });
    await page.getByRole("button", { name: "Remove skin" }).click();
    check(await page.getByText(/CC-BY-4\.0 · doi:10\.0\/none/).isVisible(), "a dataset's page has no credit");
    const search = page.getByPlaceholder(/Find a case/);
    await search.fill("nothing-like-it");
    await page.getByText("0 found").waitFor({ timeout: 10000 });
    await page.getByText("No slide fits").waitFor({ timeout: 10000 });
    await search.fill("case-1 skin");
    await page.getByText("1 found").waitFor({ timeout: 10000 });
    await pick(/^Tumour outlines 1/);
    await page.getByText("1 found").waitFor({ timeout: 10000 });
    await waitFor(page, () => document.querySelector(".grid img")?.naturalWidth > 100);
    check((await page.locator(".grid img").first().evaluate((e) => getComputedStyle(e).objectFit)) === "contain", "a slide's picture is cut to its middle");
    check(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1), "the catalog scrolls sideways");
    await shot(page, phone ? "catalog-phone" : "catalog");
    await page.getByRole("link", { name: /MADE-UP-1/ }).click();
    await waitFor(page, (s) => window.patina?.page?.()?.place?.slide === s, packed.image);
    await page.getByText(/zoomed-out view only.*back on/).waitFor({ timeout: 10000 });
    await waitFor(page, async () => { const s = await window.patina.state(); return !s.tiles_loading && s.tile_errors === 0; });
    await page.getByRole("button", { name: "OK", exact: true }).click();
    if (phone) await page.locator("nav.dock").getByRole("button", { name: /Look/ }).click();
    await page.getByText("Tumor 1", { exact: true }).first().waitFor({ timeout: 10000 });
    await shot(page, phone ? "catalog-slide-phone" : "catalog-slide");
    // Without the publisher's file the slide still opens, and says so.
    // (A new visitor: this one's browser keeps the file for an hour.)
    bucketAway = true;
    const other = await freshPage(viewport);
    await other.page.goto(`${siteOrigin}/app/#/projects/catalog.made-up.0/slides/${packed.image}`);
    await waitFor(other.page, (s) => window.patina?.page?.()?.place?.slide === s, packed.image);
    if (phone) await other.page.locator("nav.dock").getByRole("button", { name: /Look/ }).click();
    // On the card, and as a message for who has the card folded.
    await other.page.getByRole("region", { name: "On this slide" }).getByText(/annotations could not be loaded/).waitFor({ timeout: 10000 });
    await other.page.getByRole("alert").filter({ hasText: /annotations could not be loaded/ }).waitFor({ timeout: 10000 });
    await other.context.close();
    bucketAway = false;
    // A reload keeps the way back to the list as it was filtered.
    await page.reload();
    await waitFor(page, (s) => window.patina?.page?.()?.place?.slide === s, packed.image);
    await page.getByRole("link", { name: /Back to Made-up tissue/ }).click();
    await page.getByRole("heading", { name: "Made-up tissue" }).waitFor({ timeout: 10000 });
    const kept = () => page.getByRole("button", { name: "Remove Tumour outlines" }).waitFor({ timeout: 5000 }).then(() => true, () => false);
    check((await kept()) && (await page.getByPlaceholder(/Find a case/).inputValue()) === "case-1 skin", `back from a slide the filters are gone: ${page.url()}`);
    // Far down a long list, by the arrow, by the browser's Back, and after
    // going to another task on the slide.
    const long = Array.from({ length: 200 }, (_, i) => (i === 100 ? `${packed.image}\tCASE-1\tMADE-UP-1` : `${String(i).padStart(8, "0")}-0000-5000-8000-000000000000\tCASE-1\tOTHER-${i}`) + "\tH&E\tskin of trunk\tTumour outlines\t\tH&E\tskin");
    await page.route("**/catalog-data/made-up/all.tsv", (r) => r.fulfill({ body: ["image\tcase\tslide\tstain\torgan\tmarks\tscans\tstains\torgans", ...long].join("\n") }));
    await page.goto(`${siteOrigin}/app/#/catalog/made-up`);
    await page.reload();
    await page.getByPlaceholder(/Find a case/).fill("case-1");
    await page.getByText("200 found").waitFor({ timeout: 10000 });
    await page.getByRole("button", { name: /^Show more/ }).click();
    const tile = page.getByRole("link", { name: /MADE-UP-1/ });
    const top = () => tile.evaluate((e) => Math.round(e.getBoundingClientRect().top));
    for (const way of ["arrow", "Back", "task"]) {
      await tile.evaluate((e) => scrollBy({ top: e.getBoundingClientRect().top - 200, behavior: "instant" }));
      const was = await top();
      await tile.click();
      await waitFor(page, (s) => window.patina?.page?.()?.place?.slide === s, packed.image);
      if (way === "task") await page.locator(phone ? "nav.dock" : "nav[aria-label='Task']").getByRole("button", { name: /Compare/ }).click();
      if (way === "Back") await page.goBack();
      else await page.getByRole("link", { name: /Back to Made-up tissue/ }).click();
      const there = await tile.waitFor({ timeout: 10000 }).then(() => true, () => false);
      await page.waitForTimeout(300);
      check(there && Math.abs((await top()) - was) <= 4, `by ${way}, the list is ${there ? `${(await top()) - was} px from where it was left` : "not the one the slide was opened from"}`);
      if (!there) break;
    }
    await page.unroute("**/catalog-data/made-up/all.tsv");
    check(errors.length === 0, `page errors: ${errors.join("; ")}`);
    delete env.LEDGER;
    await context.close();
  }

  // ---- the classic viewer is still there ----
  {
    const { page, context } = await freshPage();
    await page.goto(`${siteOrigin}/app/classic.html#project=${pid}&slide=${H}`);
    await waitFor(page, (s) => window.patina?.page?.()?.place?.slide === s, H);
    check(!(await page.locator("nav[aria-label='Task']").count()), "classic.html shows the shell");
    await shot(page, "classic");
    await context.close();
  }

  // ---- phone ----
  {
    const { page, context, errors } = await freshPage({ width: 390, height: 844 });
    await page.goto(`${siteOrigin}/app/#/projects/${pid}/slides/${H}`);
    await waitFor(page, (s) => window.patina?.page?.()?.place?.slide === s, H);
    const dock = page.locator("nav.dock");
    await dock.waitFor();
    check(JSON.stringify(await taskNames(page)) === JSON.stringify(["Look", "Cells", "Compare"]), `phone tasks are ${await taskNames(page)}`);
    await dock.getByRole("button", { name: "Look" }).click();
    await page.locator("section.sheet").waitFor({ timeout: 10000 });
    check(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1), "the phone page scrolls sideways");
    await page.waitForTimeout(1000);
    await shot(page, "phone");
    // The label is by the slide's name, and the reason in its menu.
    const name = page.locator("header.where .slidename");
    check(/^View only/.test(await name.innerText()), `a phone's slide is headed ${await name.innerText()}`);
    await name.click();
    await page.locator(".slidemenu").getByText(/not change it.*use the Patina app/).waitFor({ timeout: 5000 });
    check(await page.locator(".slidemenu").getByRole("link", { name: "Catalog" }).isVisible(), "the phone's menu does not lead to the catalog");
    await shot(page, "phone-menu");
    await name.click();
    const back = page.getByRole("link", { name: "Back to Examples" });
    const box = await back.boundingBox();
    check(box && box.width >= 32 && box.height >= 40, `the phone's back button is ${JSON.stringify(box)}`);
    await back.click();
    await page.getByRole("heading", { name: "Examples" }).waitFor({ timeout: 10000 });
    await saysViewOnly(page, "a phone's project", /not change it.*use the Patina app/, "Get the app");
    await shot(page, "phone-project");
    check(errors.length === 0, `page errors: ${errors.join("; ")}`);
    await context.close();
  }

  // ---- a long scan shows a slice from near its middle while the rest of
  // its headers are read, and then its own middle slice ----
  for (const phone of [false, true]) {
    const context = await browser.newContext(phone ? { viewport: { width: 390, height: 844 }, isMobile: true, hasTouch: true } : { viewport: { width: 1440, height: 900 } });
    const page = await context.newPage();
    let release;
    const held = new Promise((ok) => (release = ok));
    let files = 0;
    await context.route("https://storage.googleapis.com/idc-open-data**", async (route) => {
      const url = new URL(route.request().url());
      const cors = { "access-control-allow-origin": "*", "access-control-allow-headers": "range" };
      if (route.request().method() === "OPTIONS") return route.fulfill({ status: 204, headers: cors });
      const folder = url.searchParams.get("prefix");
      if (folder) return route.fulfill({ headers: cors, contentType: "application/xml", body: `<ListBucketResult>${Array.from({ length: 90 }, (_, i) => `<Contents><Key>${folder}${i + 100}.dcm</Key></Contents>`).join("")}</ListBucketResult>` });
      // 15 headers and one slice come at once; the other headers wait.
      if (++files > 16) await held;
      const values = Array.from({ length: 64 * 64 }, (_, i) => (i % 64 > 20 && i % 64 < 44 ? 200 : -900));
      await route.fulfill({ headers: cors, contentType: "application/octet-stream", body: dicom({ rows: 64, columns: 64, values, z: (Number(url.pathname.slice(-7, -4)) * 37) % 90 }) }).catch(() => {});
    });
    await page.goto(`${siteOrigin}/app/#radiology=idc:${"3".repeat(8)}-1111-4111-8111-111111111111`);
    const early = await page.waitForFunction(() => window.patina?.page?.()?.series?.one_slice, null, { timeout: 60000 }).catch(() => null);
    check(early, "a long scan shows nothing until every header is read");
    await page.waitForTimeout(300);
    await shot(page, `scan-one-slice${phone ? "-phone" : ""}`);
    release();
    const own = await page.waitForFunction(() => {
      const s = window.patina.page().series;
      return s?.shown && [s.slice, s.slices];
    }, null, { timeout: 30000 }).catch(() => null);
    const at = await own?.jsonValue();
    check(at?.[0] === 45 && at?.[1] === 90, `the scan opens at slice ${at}, not its middle`);
    await context.close();
  }

  // ---- accounts: sign in, make a project, add a catalog slide, draw on it ----
  {
    await startAccounts();
    const visitor = await freshPage();
    await visitor.page.goto(`${siteOrigin}/app/#/catalog/made-up`);
    const signIn = visitor.page.getByRole("banner").getByRole("link", { name: "Sign in" });
    await signIn.waitFor({ timeout: 30000 });
    const to = new URL(await signIn.getAttribute("href"), siteOrigin);
    check(to.pathname.endsWith("/auth/oidc/auth0/authorize") && to.searchParams.get("next") === "/app/#/catalog/made-up", `Sign in goes to ${to}`);
    check(!(await visitor.page.getByRole("checkbox", { name: /^Tick/ }).count()), "a visitor can tick slides");
    // The front page has it too, at any size, and nothing covers it.
    for (const width of [1280, 320]) {
      const front = await freshPage({ width, height: 800 });
      await front.page.goto(`${siteOrigin}/`);
      const enter = front.page.getByRole("banner").getByRole("link", { name: "Sign in" });
      await enter.click({ trial: true, timeout: 30000 });
      const there = new URL(await enter.getAttribute("href"), siteOrigin);
      check(there.pathname.endsWith("/auth/oidc/auth0/authorize") && there.searchParams.get("next") === "/app/", `the front page's Sign in goes to ${there}`);
      check(await front.page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1), `the front page scrolls sideways at ${width}`);
      await front.context.close();
    }
    await saysViewOnly(visitor.page, "the catalog", /Sign in to make your own projects/, "Sign in");
    await visitor.page.getByRole("link", { name: "Home", exact: true }).click();
    await visitor.page.getByRole("heading", { name: "My projects" }).waitFor({ timeout: 10000 });
    await shot(visitor.page, "accounts-visitor");
    await visitor.context.close();

    for (const viewport of [{ width: 1280, height: 800 }, { width: 390, height: 844 }]) {
      const phone = viewport.width < 600;
      const tag = phone ? "-phone" : "";
      const { page, context, errors } = await freshPage(viewport);
      await context.addCookies([await sessionCookie()]);
      const fits = async (where) => check(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1), `${where} scrolls sideways${tag}`);
      await page.goto(`${siteOrigin}/`);
      const toMine = page.getByRole("banner").getByRole("link", { name: "My projects" });
      await toMine.waitFor({ timeout: 30000 });
      check((await toMine.getAttribute("href")) === "/app/#/projects", "the front page does not lead to one's projects");
      await page.goto(`${siteOrigin}/app/`);
      await page.getByRole("heading", { name: "Examples" }).waitFor({ timeout: 30000 });
      check(!(await page.getByRole("link", { name: "Sign in" }).count()), "Sign in shows to someone signed in");
      check(!(await page.getByText(/view only/i).count()) || !(await page.getByText(/change nothing/).count()), "Home says view only to someone signed in");
      // A server that is slow to answer, as one that slept.
      const held = [];
      const slow = async (route) => {
        if (route.request().method() === "POST") await new Promise((go) => held.push(go));
        await route.continue();
      };
      const letGo = async () => { await waitFor(page, () => true); for (const end = Date.now() + 10000; !held.length && Date.now() < end; ) await page.waitForTimeout(50); held.shift()?.(); };
      await page.route(/\/api\/v1\/projects$|\/slides\/from-catalog$/, slow);
      const mine = `My cases${tag}`;
      await page.getByLabel("Name of the new project").fill(mine);
      const form = await page.getByLabel("Name of the new project").boundingBox();
      const examples = await page.getByRole("heading", { name: "Examples" }).boundingBox();
      check(form.y < examples.y, "the form for a new project is below the examples");
      await page.getByRole("button", { name: "New project" }).click();
      await page.getByText(/Still making it/).waitFor({ timeout: 10000 });
      await letGo();
      await page.getByRole("heading", { name: mine }).waitFor({ timeout: 10000 });
      await page.getByText(/No slides yet/).waitFor({ timeout: 10000 });
      await fits("an empty project");
      check(!(await page.getByRole("button", { name: "View only" }).count()), "one's own project says view only");
      if (phone) {
        const [crumb, account] = [await page.getByRole("navigation", { name: "Breadcrumb" }).boundingBox(), await page.getByRole("button", { name: `Account: ${LONG_NAME}` }).boundingBox()];
        check(crumb.width > 120 && crumb.x + crumb.width <= account.x + 1, `the account covers the breadcrumbs: ${JSON.stringify([crumb, account])}`);
      }
      await shot(page, `accounts-empty${tag}`);

      // A slide of the catalog, ticked.
      await page.getByRole("link", { name: "Add slides and scans from the data catalog" }).click();
      // The catalog knows which project they came from.
      await page.getByText(`Adding slides to ${mine}.`).waitFor({ timeout: 10000 });
      await page.getByRole("link", { name: /Made-up tissue/ }).click();
      await page.getByRole("checkbox", { name: "Tick MADE-UP-1" }).check();
      const put = page.getByRole("button", { name: `Add to ${mine}` });
      await put.waitFor({ timeout: 10000 });
      await page.evaluate(() => { document.querySelector(".grid").style.paddingBottom = "3000px"; scrollTo(0, 1500); });
      await page.waitForTimeout(300);
      check(await put.evaluate((e) => { const b = e.getBoundingClientRect(); return document.elementFromPoint(b.x + b.width / 2, b.y + b.height / 2)?.closest("button") === e; }), `the button that adds scrolls away${tag}`);
      await shot(page, `accounts-add${tag}`);
      await put.click();
      // No dialog to wait in: a card says how far it is, and the project
      // shows the slide before it is there.
      await page.getByText(`Adding slide 1 of 1 to ${mine}…`).waitFor({ timeout: 10000 });
      await page.goto(`${siteOrigin}/app/#/`);
      await page.getByRole("link", { name: new RegExp(`^${mine}`) }).click();
      await page.getByRole("list", { name: "Slides being added" }).getByText("MADE-UP-1").waitFor({ timeout: 10000 });
      check(!(await page.getByText(/No slides yet/).count()), "a project says it has no slides while one is on its way");
      await page.getByText(/taking longer than usual/).waitFor({ timeout: 15000 });
      await fits("a project with a slide on its way");
      await shot(page, `accounts-adding${tag}`);
      await letGo();
      await page.getByText(`Added 1 slide to ${mine}.`).waitFor({ timeout: 30000 });
      await page.locator("a.tile").getByText("MADE-UP-1").waitFor({ timeout: 10000 });
      await shot(page, `accounts-added${tag}`);
      await page.unroute(/\/api\/v1\/projects$|\/slides\/from-catalog$/);
      await page.getByRole("link", { name: "Open it there" }).click();
      const place = await waitFor(page, () => { const p = window.patina?.page?.()?.place; return p?.slide && !p.project.startsWith("catalog.") && p; });
      check(!/^catalog/.test(place.project), `it opened in ${place.project}`);
      await waitFor(page, async () => { const s = await window.patina.state(); return !s.tiles_loading && s.tile_errors === 0; });
      check((await taskNames(page)).includes("Annotate"), `one's own project has the tasks ${await taskNames(page)}`);

      // What its publisher outlined came along, and stays theirs.
      const stored = () => page.evaluate(async ([p, s]) => (await (await fetch(`/api/v1/projects/${p}/slides/${s}/annotations`)).json()).features.features, [place.project, place.slide]);
      const brought = await stored();
      check(brought.length === 1 && brought[0].id === "catalog-made-up-l-0" && brought[0].properties.isLocked && brought[0].properties.catalogInfo.maker === "Someone", `the slide's published outlines in the project: ${JSON.stringify(brought)}`);

      // On a slow line Review is there before the slide: a note can't be added
      // yet, and what was written stays.
      const review = async () => page.locator(phone ? "nav.dock" : 'nav[aria-label="Task"]').getByRole("button", { name: /Review/ }).click({ timeout: 60000 });
      const record = new RegExp(`/projects/${place.project}/slides/${place.slide}$`);
      let slideCame;
      const wait = new Promise((ok) => (slideCame = ok));
      await page.route(record, async (route) => { await wait; await route.continue(); });
      await page.reload();
      await review();
      const early = page.getByRole("button", { name: "Add note" });
      await page.getByRole("textbox", { name: "Write a note" }).fill("Too early");
      check((await early.getAttribute("aria-disabled")) === "true", "a note can be added before the slide is open");
      slideCame();
      await waitFor(page, () => window.patina?.page?.()?.slide);
      await page.locator('button:text-is("Add note")[aria-disabled="false"]').waitFor({ timeout: 10000 }).catch(() => check(false, "a note can't be added once the slide is open"));
      await page.getByText("1 annotation", { exact: true }).waitFor({ timeout: 5000 }).catch(() => check(false, "one annotation is not called one"));
      await page.unroute(record);

      // Draw, find it saved after a reload, and save it as a file.
      await page.evaluate(() => window.patina.run("objects.add", { rectangle: [2000, 2000, 9000, 7000], name: "Mine" }));
      await waitFor(page, async () => (await (await fetch(`/api/v1/projects/${window.patina.page().place.project}/slides/${window.patina.page().place.slide}/annotations`)).text()).includes("Mine"));
      await page.reload();
      if (phone) await page.locator("nav.dock").getByRole("button", { name: /Look/ }).click({ timeout: 60000 });
      await page.getByRole("button", { name: /^Mine/ }).waitFor({ timeout: 60000 });
      const [file] = await Promise.all([page.waitForEvent("download"), page.getByRole("button", { name: "Save as GeoJSON" }).click()]);
      check(file.suggestedFilename() === "MADE-UP-1.geojson" && readFileSync(await file.path(), "utf8").includes("Mine"), `the export is ${file.suggestedFilename()}`);
      await page.waitForTimeout(500);
      await shot(page, `accounts-viewer${tag}`);

      // Whoever drew it, however long their address, is clear of the bin.
      const { id: mineId } = (await stored()).find((f) => f.properties.name === "Mine");
      await page.evaluate((id) => window.patina.run("objects.select", { ids: [id] }), mineId);
      // On a phone they show once the list is put away.
      if (phone) await page.getByRole("button", { name: "Close panel" }).click().then(() => page.evaluate((id) => window.patina.run("objects.select", { ids: [id] }), mineId));
      const bin = page.getByRole("button", { name: "Delete Mine" }).first();
      if (await bin.waitFor({ timeout: 10000 }).then(() => true, () => false)) {
        const who = page.locator(".details .facts", { hasText: LONG_NAME }).first();
        const [text, button] = [await who.evaluate((e) => { const r = document.createRange(); r.selectNodeContents(e); return r.getBoundingClientRect().right; }), await bin.boundingBox()];
        check(text <= button.x + 1, `who drew it (to ${text}) covers the bin (from ${button.x})${tag}`);
        await shot(page, `accounts-details${tag}`);
      } else check(false, `no details of a selected annotation${tag}`);

      // Write a note about it, which is there after a reload.
      await review();
      const box = page.getByRole("textbox", { name: "Write a note" });
      if (await box.waitFor({ timeout: 10000 }).then(() => true, () => false)) {
        await page.getByText("About the selected annotation").waitFor({ timeout: 5000 });
        await box.fill("Ask about this edge");
        await page.getByRole("button", { name: "Add note" }).click();
        await page.locator(".notes .note").getByText("Ask about this edge").waitFor({ timeout: 10000 });
        check((await box.inputValue()) === "", "the note's box is not emptied");
        await waitFor(page, async ([p, s]) => (await (await fetch(`/api/v1/projects/${p}/slides/${s}/notes`)).text()).includes("Ask about this edge"), [place.project, place.slide], 10000);
        await page.reload();
        await review();
        await page.locator(".notes .note").getByText("Ask about this edge").waitFor({ timeout: 60000 });
        await shot(page, `accounts-note${tag}`);
      } else check(false, `nowhere to write a note${tag}`);

      // Find cells in an area they drew: not in one that is too large, and
      // as often as a day allows. The cells are kept, and Undo takes them off.
      const pick = (id) => page.evaluate((id) => window.patina.run("objects.select", { ids: [id] }), id);
      const cells = () => page.evaluate(() => window.patina.page().slide.detections);
      const task = async (name) => page.locator(phone ? "nav.dock" : 'nav[aria-label="Task"]').getByRole("button", { name }).click();
      await waitFor(page, () => window.patina?.page?.()?.slide);
      await page.evaluate(() => window.patina.run("objects.select", { ids: [] }));
      await task(/Cells/);
      const find = page.getByRole("button", { name: "Find cells in the selected area" });
      const left = phone ? "1 run left today." : "2 runs left today.";
      await page.getByText(left).waitFor({ timeout: 10000 });
      await page.getByRole("button", { name: "Draw an area" }).waitFor({ timeout: 5000 });
      check(!(await page.getByRole("button", { name: "Whole slide", exact: true }).count()), "the whole slide is offered");
      await shot(page, `accounts-cells-none${tag}`);
      await pick(mineId);
      await page.getByText(/Draw a smaller one/).waitFor({ timeout: 5000 });
      check(await find.isDisabled(), "an area that is too large can be used");
      await shot(page, `accounts-cells-large${tag}`);
      await page.evaluate(() => window.patina.run("objects.add", { rectangle: [3000, 3000, 1500, 1200], name: "Small" }));
      const small = await waitFor(page, async ([p, s]) => (await (await fetch(`/api/v1/projects/${p}/slides/${s}/annotations`)).json()).features.features.find((f) => f.properties.name === "Small")?.id, [place.project, place.slide]);
      await page.getByText("An agent Add rectangle").waitFor({ timeout: 5000 }).catch(() => check(false, "the note runs the agent's name into what it did"));
      await pick(small);
      await fits("the Cells card");
      await find.click();
      await page.getByText("Getting ready").waitFor({ timeout: 10000 }).catch(() => check(false, `nothing says that cells are being looked for${tag}`));
      await shot(page, `accounts-cells-busy${tag}`);
      await waitFor(page, () => window.patina.page().slide.detections > 0, undefined, 60000);
      await page.waitForTimeout(1000);
      await shot(page, `accounts-cells-found${tag}`);
      const count = await cells();
      const kept = () => page.evaluate(async ([p, s]) => (await (await fetch(`/api/v1/projects/${p}/slides/${s}/detections/summary`)).json()).count, [place.project, place.slide]);
      check((await kept()) === count, `${count} cells show and ${await kept()} are kept`);
      if (phone) {
        await page.getByText("Today's runs are used up.").waitFor({ timeout: 10000 });
        check(await find.isDisabled(), "a run can be started with none left");
      }
      await page.evaluate(() => window.patina.run("edit.undo"));
      await waitFor(page, () => window.patina.page().slide.detections === 0, undefined, 20000);
      await waitFor(page, async ([p, s]) => !(await (await fetch(`/api/v1/projects/${p}/slides/${s}/detections/summary`)).json()).count, [place.project, place.slide], 20000);

      // The whole slide: what it takes comes first, and one is all there is
      // in a day.
      const wholeSlide = page.getByRole("button", { name: "Whole slide…" });
      if (phone) {
        await page.getByText("No whole slide is left today.").waitFor({ timeout: 10000 });
        check(await wholeSlide.isDisabled(), "a whole slide can be started with none left");
        await shot(page, `accounts-whole-none${tag}`);
      } else {
        await page.getByText("1 whole slide left today.").waitFor({ timeout: 10000 });
        // Not before there is a slide to ask about.
        let open;
        const opened = new Promise((go) => (open = go));
        const record = `**/api/v1/projects/${place.project}/slides/${place.slide}`;
        await page.route(record, async (r) => (await opened, r.continue()));
        await page.reload();
        await waitFor(page, () => window.patina?.page?.()?.place);
        await task(/Cells/);
        await page.getByText("1 whole slide left today.").waitFor({ timeout: 20000 });
        check(await wholeSlide.isDisabled(), "the whole slide can be asked for before the slide is open");
        open();
        await waitFor(page, () => window.patina?.page?.()?.slide);
        await page.unroute(record);
        await wholeSlide.click();
        await page.getByText(/About \d+ mm² of tissue, which takes about \d+ minutes/).waitFor({ timeout: 20000 });
        await fits("the Cells card with a whole slide");
        await shot(page, `accounts-whole${tag}`);
        await page.getByRole("button", { name: "Cancel", exact: true }).click();
        await wholeSlide.click();
        await page.getByRole("button", { name: "Find cells in the whole slide" }).click();
        await page.getByText(/Finding cells: \d+%/).waitFor({ timeout: 60000 }).catch(() => check(false, "nothing says how far the whole slide is"));
        await shot(page, `accounts-whole-busy${tag}`);
        await waitFor(page, () => window.patina.page().slide.detections > 0, undefined, 180000);
        const all = await cells();
        check(all > count, `${all} cells on the whole slide, and ${count} in a part of it`);
        check((await kept()) === all, `${all} cells show and ${await kept()} are kept`);
        await page.waitForTimeout(1000);
        await shot(page, `accounts-whole-found${tag}`);
        await page.evaluate(() => window.patina.run("edit.undo"));
        await waitFor(page, () => window.patina.page().slide.detections === 0, undefined, 20000);
      }
      await page.evaluate((id) => window.patina.run("objects.select", { ids: [id] }).then(() => window.patina.run("edit.delete")), small);
      await waitFor(page, async ([p, s]) => (await (await fetch(`/api/v1/projects/${p}/slides/${s}/annotations`)).json()).features.features.length === 2, [place.project, place.slide], 20000);

      // The same slide in the catalog is still to look at only, and can be
      // added from the viewer.
      await page.goto(`${siteOrigin}/app/#/projects/catalog.made-up.0/slides/${packed.image}`);
      await waitFor(page, (s) => window.patina?.page?.()?.place?.slide === s, packed.image);
      check(!(await taskNames(page)).includes("Annotate"), "a catalog slide can be annotated");
      if (phone) check(/^View only/.test(await page.locator("header.where .slidename").innerText()), "a phone's catalog slide does not say view only");
      else await saysViewOnly(page, "a catalog slide", /add it to a project of your own/);
      await page.getByRole("button", { name: /^Account:/ }).click();
      await page.getByRole("menuitem", { name: "Add to my project" }).click();
      await page.getByRole("dialog").getByRole("button", { name: mine, exact: true }).click();
      await page.getByText(`Already in ${mine}.`).waitFor({ timeout: 30000 });
      await page.getByRole("button", { name: "Close", exact: true }).click();
      check((await stored()).length === 2, "adding a slide again changed what is on it");

      // One that can't be added says so, and can be tried again.
      await page.route(/\/slides\/from-catalog$/, (route) => route.fulfill({ status: 503, json: { error: "accounts_unavailable", message: "Accounts can't be reached right now." } }));
      await page.getByRole("button", { name: /^Account:/ }).last().click();
      await page.getByRole("menuitem", { name: "Add to my project" }).click();
      await page.getByRole("dialog").getByRole("button", { name: mine, exact: true }).click();
      await page.getByText("1 slide could not be added: Accounts can't be reached right now.").waitFor({ timeout: 10000 });
      await shot(page, `accounts-failed${tag}`);
      await page.unroute(/\/slides\/from-catalog$/);
      await page.getByRole("button", { name: "Try again" }).click();
      await page.getByText(`Already in ${mine}.`).waitFor({ timeout: 30000 });
      await page.getByRole("button", { name: "Close", exact: true }).click();

      // Slides added while the project's page is elsewhere: when it opens,
      // it does not say that it is empty.
      const second = `Second${tag}`;
      await page.goto(`${siteOrigin}/app/#/`);
      await page.getByLabel("Name of the new project").fill(second);
      await page.getByRole("button", { name: "New project" }).click();
      await page.getByText(/No slides yet/).waitFor({ timeout: 10000 });
      await page.getByRole("link", { name: "Add slides and scans from the data catalog" }).click();
      await page.getByRole("link", { name: /Made-up tissue/ }).click();
      await page.getByRole("checkbox", { name: "Tick MADE-UP-1" }).check();
      // The dataset is away: the slide comes, and the card says what is missing.
      bucketAway = true;
      await page.getByRole("button", { name: `Add to ${second}` }).click();
      await page.getByText(`Added 1 slide to ${second}.`).waitFor({ timeout: 30000 });
      check(await page.getByText(/outlines published with it could not be read/).count(), "a slide without its outlines does not say so");
      bucketAway = false;
      const { project: secondId } = await page.getByRole("link", { name: "Open it there" }).evaluate((a) => ({ project: a.hash.split("/")[2] }));
      await page.getByRole("button", { name: "Close", exact: true }).click();
      const lists = new RegExp(`/projects/${secondId}/slides/query$`);
      let caught;
      const asked = new Promise((ok) => (caught = ok));
      await page.route(lists, (route) => caught(route));
      await page.evaluate((id) => (location.hash = `#/projects/${id}`), secondId);
      const list = await asked;
      await page.waitForTimeout(300);
      check(!(await page.getByText(/No slides yet/).count()), "a project with slides says it has none while its list loads");
      await list.continue();
      await page.unroute(lists);
      await page.locator("a.tile").getByText("MADE-UP-1").waitFor({ timeout: 10000 });

      // The archive's public buckets, with made-up slices: a bright square.
      await page.context().route("https://storage.googleapis.com/idc-open-*/**", (route) => {
        const url = new URL(route.request().url());
        const cors = { "access-control-allow-origin": "*", "access-control-allow-headers": "range" };
        if (route.request().method() === "OPTIONS") return route.fulfill({ status: 204, headers: cors });
        const folder = url.searchParams.get("prefix");
        if (folder) return route.fulfill({ headers: cors, contentType: "application/xml", body: `<ListBucketResult>${[0, 1, 2].map((i) => `<Contents><Key>${folder}${i}.dcm</Key></Contents>`).join("")}</ListBucketResult>` });
        const values = Array.from({ length: 64 * 64 }, (_, i) => (i % 64 > 20 && i % 64 < 44 && i > 20 * 64 && i < 44 * 64 ? 200 : -900));
        return route.fulfill({ headers: cors, contentType: "application/octet-stream", body: dicom({ rows: 64, columns: 64, values, z: Number(url.pathname.at(-5)) }) });
      });
      // Scans of the slide's patient: marked in the list, offered with the
      // slide, shown beside it, taken out, and put back.
      const say = (pattern, change) => page.route(pattern, async (route) => {
        const was = await (await route.fetch()).json().catch(() => null);
        await route.fulfill({ json: change(was) });
      });
      await say("**/catalog-data/datasets.json", (d) => ({ ...d, datasets: d.datasets.map((x) => ({ ...x, scans: ["CT", "MR"], scanned: 1 })) }));
      await say("**/catalog-data/made-up/0.json", (l) => l.map((x) => ({ ...x, scans: ["CT", "MR", "PET"] })));
      await say("**/catalog-data/made-up/facets.json", (f) => ({ ...f, scans: [["CT", 1], ["MR", 1]] }));
      await page.evaluate((id) => sessionStorage.setItem("patina.filling", id), secondId);
      await page.goto(`${siteOrigin}/app/#/catalog/made-up`);
      await page.reload();
      await page.getByText("Patient has CT, MRI and PET").waitFor({ timeout: 10000 });
      if (phone) await page.getByRole("button", { name: "Filters" }).click();
      await page.getByRole("button", { name: /^MRI/ }).first().waitFor({ timeout: 10000 });
      if (phone) await page.getByRole("dialog", { name: "Filters" }).getByRole("button", { name: /^Show/ }).click();
      await page.getByRole("checkbox", { name: "Tick MADE-UP-1" }).check();
      await page.getByRole("button", { name: `Add to ${second}` }).click();
      const asks = page.getByRole("dialog", { name: "Add scans of the same patient?" });
      await asks.getByRole("button", { name: "Add 1 slide", exact: true }).waitFor({ timeout: 10000 });
      await asks.getByRole("checkbox", { name: /CHEST/ }).check();
      await asks.getByRole("button", { name: "Add 1 slide and 1 scan" }).waitFor();
      check(await asks.getByRole("checkbox", { name: "All scans of CASE-1" }).evaluate((e) => e.indeterminate), "a patient with one of two scans ticked looks all or none");
      await asks.getByRole("button", { name: "Tick all 2" }).click();
      await fits("the question about scans");
      await shot(page, `accounts-scans-ask${tag}`);
      await asks.getByRole("button", { name: "Add 1 slide and 2 scans" }).click();
      await page.getByText(`Added 2 scans to ${second}. 1 slide already there.`).waitFor({ timeout: 30000 });
      await page.getByRole("link", { name: "Open the project" }).click();
      const patient = page.getByRole("region", { name: "CASE-1" });
      await patient.getByText("CHEST").waitFor({ timeout: 10000 });
      check(await patient.locator("a.tile").count() === 3, "the slide and its patient's scans are not together");
      check(/\/scans\//.test(await patient.locator("a.tile.scan").first().getAttribute("href")), "a scan does not lead to the viewer");
      await patient.getByRole("link", { name: "Open side by side" }).waitFor();
      // Each scan shows a slice of itself, made in the browser.
      const drawn = await page.waitForFunction(() => {
        const all = [...document.querySelectorAll("a.tile.scan img")];
        return all.length === 2 && all.every((i) => i.src.startsWith("blob:") && i.naturalWidth === 64);
      }, null, { timeout: 15000 }).catch(() => null);
      check(drawn, "a scan has no picture");
      check(/idc-2/.test(await patient.locator("a.tile.scan", { hasText: "AX T2" }).getAttribute("href")), "a scan of the second bucket is looked for in the first");
      await fits("a project with scans");
      await shot(page, `accounts-scans${tag}`);
      await patient.getByRole("checkbox", { name: "Tick CHEST" }).check();
      await page.getByText("1 scan ticked").waitFor();
      await page.getByRole("button", { name: "Remove from project" }).click();
      await patient.getByText("CHEST").waitFor({ state: "detached", timeout: 10000 });
      check(await patient.locator("a.tile").count() === 2, "more than the ticked scan went");
      await page.locator(".said").getByRole("button", { name: "Undo" }).click();
      await patient.getByText("CHEST").waitFor({ timeout: 10000 });
      await page.unroute("**/catalog-data/datasets.json");
      await page.unroute("**/catalog-data/made-up/0.json");
      await page.unroute("**/catalog-data/made-up/facets.json");

      // Home shows it first; then it is deleted.
      await page.goto(`${siteOrigin}/app/#/`);
      const card = page.getByRole("link", { name: new RegExp(`^${mine}`) });
      await card.waitFor({ timeout: 10000 });
      check(await page.getByRole("link", { name: /^Examples/ }).isVisible(), "the examples are gone for someone signed in");
      await page.waitForTimeout(500);
      await fits("Home");
      await shot(page, `accounts-home${tag}`);
      await card.click();
      // It is theirs to organise, and what they remove can come back.
      const tile = page.locator("a.tile").getByText("MADE-UP-1");
      await page.getByLabel("Tick MADE-UP-1").check();
      await page.getByRole("button", { name: "Remove from project" }).click();
      await tile.waitFor({ state: "detached", timeout: 10000 });
      await page.locator(".said").getByRole("button", { name: "Undo" }).click();
      await tile.waitFor({ timeout: 10000 });
      await fits("their project");
      await shot(page, `accounts-project${tag}`);
      await page.getByRole("button", { name: "Delete project" }).click();
      await page.getByRole("button", { name: "Delete it" }).click();
      await page.getByRole("heading", { name: "My projects" }).waitFor({ timeout: 10000 });
      check(!(await card.count()), "a deleted project is still on Home");

      // Signed out, and with a session the server no longer knows, the
      // site is a visitor's again.
      if (phone) await context.addCookies([{ ...(await sessionCookie()), value: "gone" }]);
      else {
        // The server may send the browser on, to end the provider's session.
        await page.route("**/api/v1/auth/session", async (route) => {
          await route.fetch();
          await route.fulfill({ json: { continue: `${siteOrigin}/app/?signed-out` } });
        });
        await page.getByRole("banner").locator(".account > button").click();
        await page.getByRole("menuitem", { name: "Sign out" }).click();
        await page.waitForURL(/\?signed-out/, { timeout: 10000 });
      }
      await page.waitForTimeout(500);
      await page.goto(`${siteOrigin}/app/`);
      await page.reload();
      await page.getByRole("banner").getByRole("link", { name: "Sign in" }).waitFor({ timeout: 30000 });
      check(errors.length === 0, `page errors: ${errors.join("; ")}`);
      await context.close();
    }
  }

  // ---- a visitor's AI agent, through the browser's own WebMCP ----
  {
    const agentBrowser = await chromium.launch({
      args: [`--user-agent=${PERSON}`, "--enable-features=WebMCP", "--use-angle=swiftshader", "--enable-unsafe-swiftshader", "--ignore-gpu-blocklist"],
    });
    const page = await (await agentBrowser.newContext({ viewport: { width: 1280, height: 800 } })).newPage();
    last = page;
    const errors = [];
    page.on("pageerror", (e) => errors.push(String(e)));
    const names = () => page.evaluate(async () => (await document.modelContext.getTools()).map((t) => t.name));
    /// Call a tool as the browser's agent does; { value } or { error }.
    const use = (name, args = {}) =>
      page.evaluate(async ([name, args]) => {
        const tool = (await document.modelContext.getTools()).find((t) => t.name === name);
        if (!tool) return { error: `${name} is not offered` };
        try {
          const out = await document.modelContext.executeTool(tool, args);
          if (typeof out !== "string") return { value: out };
          if (out.startsWith("Failed: ")) return { error: out };
          try { return { value: JSON.parse(out) }; } catch { return { value: out }; }
        } catch (e) {
          return { error: String(e?.message || e) };
        }
      }, [name, args]);
    const ok = async (name, args) => {
      const r = await use(name, args);
      check(!r.error, `an agent's ${name} ${JSON.stringify(args ?? {})} fails: ${r.error}`);
      return r.value;
    };

    // The front page has no viewer: it says what there is, with links.
    await page.goto(`${siteOrigin}/`);
    await waitFor(page, async () => (await document.modelContext.getTools()).length);
    check((await names()).join() === "find_slides", `the front page offers ${await names()}`);
    const front = await ok("find_slides", { query: "multiplex" });
    check(front?.examples.length === 1 && front.examples[0].link === `${siteOrigin}/app/#/projects/${pid}/slides/${M}`, `the front page finds ${JSON.stringify(front)}`);

    // In the app the tools are there before any slide is.
    await page.goto(`${siteOrigin}/app/`);
    await waitFor(page, async () => (await document.modelContext.getTools()).length > 5);
    const offered = await names();
    check(offered.length < 80, `a visitor's agent is offered ${offered.length} tools`);
    for (const n of ["objects_add", "analysis_detect", "notes_post", "project_update", "server_sign_out", "file_demo"]) check(!offered.includes(n), `a visitor's agent is offered ${n}`);
    check((await page.evaluate(() => window.patina.tools().map((t) => t.name))).sort().join() === [...offered].sort().join(), "window.patina.tools() lists others than WebMCP");
    check(await page.evaluate(() => /nothing can be changed/.test(window.patina.instructions())), "the instructions are not a visitor's");
    check((await ok("state_get"))?.slide === null, "a slide is open on Home");

    // It opens a slide when the person says so, asking once.
    const card = page.getByRole("alert", { name: "An agent asks" });
    const said = async (button, call) => {
      const r = call();
      await card.waitFor({ timeout: 15000 });
      const text = await card.innerText();
      await card.getByRole("button", { name: button }).click();
      return [await r, text];
    };
    const mifAt = { project: pid, slide: String(M) };
    const [stay] = await said("Stay here", () => ok("open_slide", mifAt));
    check(stay?.moved === false && new URL(page.url()).hash.length < 3, "an agent opened a slide after Stay here");
    const [opened, asked] = await said("Go there", () => ok("open_slide", mifAt));
    check(/open the project “Examples”/.test(asked), `the card says ${asked}`);
    check(opened?.opened === true && opened.name === "Synthetic multiplex", `open_slide answers ${JSON.stringify(opened)}`);
    await page.waitForURL(new RegExp(`/projects/${pid}/slides/${M}`), { timeout: 10000 });
    await page.locator("section.card.left").waitFor({ timeout: 10000 });
    await shot(page, "agent-opened");

    // Everything offered works here. Following, so that nothing asks.
    await page.evaluate(() => window.patina.act("notes.follow", { on: true }));
    await ok("wait");
    const anns = (await ok("objects_get")).features;
    const ann = anns.find((f) => f.geometry.type === "Polygon").id;
    const column = Object.keys((await ok("detections_table", { limit: 1 })).rows[0].measurements)[0];
    const layer = (await ok("layers_list")).layers[0].id;
    const marker = (await ok("multiplex_markers")).markers[1].marker;
    const with_ = {
      find_slides: { query: "skin" },
      open_slide: { slide: String(H) },
      view_set: { region: [0, 0, 3000, 2000] },
      image_adjust: { brightness: 0.1 },
      image_set_channel: { index: 1, visible: false },
      image_pixel: { x: 100, y: 100 },
      layers_describe: { id: layer },
      objects_select: { ids: [ann] },
      detections_select: { index: 0 },
      detections_color_by: { by: column },
      detections_show_class: { class: "", shown: true },
      multiplex_histogram: { marker },
      stats_histogram: { measurement: column },
      stats_scatter: { x: column, y: column, max: 10 },
      selection_set: { column, min: 0 },
      project_list_slides: {},
      project_slide: { slide: String(H) },
      compare_layout: { rows: 1, cols: 2 },
      compare_open: { slide: String(H), pane: 1 },
      compare_view: { pane: 1, zoom: 0.1 },
      compare_link: { mode: "screen" },
      compare_lens: { mode: "split" },
      compare_overlay: { slide: String(H) },
      compare_close: { pane: 1 },
      screenshot: { max_size: 128 },
    };
    // These need what this small project lacks, and say so.
    const lacking = {
      channels_view: [{ name: "none" }, /view/i],
      genes_list: [{ search: "EPCAM" }, /gene counts/i],
      compare_map_point: [{ point_px: [10, 10] }, /regist/i],
      view_qc_blackout: [{ on: true }, /slide QC/i],
      registration_show: [{ registration: "none" }, /regist/i],
    };
    const last_ = ["compare_layout", "compare_open", "compare_view", "compare_link", "compare_lens", "compare_state", "compare_map_point", "compare_overlay", "compare_close", "registration_show", "open_slide"];
    const order = [...offered.filter((n) => !last_.includes(n)), ...last_.filter((n) => offered.includes(n))];
    for (const n of order) {
      if (lacking[n]) {
        const r = await use(n, lacking[n][0]);
        check(lacking[n][1].test(r.error ?? ""), `${n} answers ${JSON.stringify(r).slice(0, 300)}`);
      } else if (n.startsWith("series_")) {
        // No scan is open.
        const r = await use(n, { index: 0, on: true, mode: "only", source: "idc:none", sources: [], marks: [], x: 0, y: 0, column: 0, row: 0, fit: true, series: 0, preset: "Lung" });
        check(!/read-only|cannot|permission|unknown tool|not offered|Mac app/i.test(r.error ?? ""), `${n} answers ${r.error}`);
      } else await ok(n, with_[n]);
    }
    await waitFor(page, (s) => window.patina.page().place.slide === s, String(H));

    // The data catalog: a dataset, its slide, and opening it.
    const { datasets } = await ok("find_slides", { query: "made-up skin" });
    check(datasets?.length === 1 && datasets[0].dataset === "made-up", `the catalog gives ${JSON.stringify(datasets)}`);
    const zipped = (await ok("find_slides", { query: "zipped breast" })).desktop_app_only;
    check(zipped?.length === 1 && /after a download/.test(zipped[0].opens) && zipped[0].link.endsWith("#/catalog/zipped"), `an agent is told ${JSON.stringify(zipped)}`);
    check(/only in the Patina desktop app/.test((await ok("find_slides", { dataset: "zipped" })).opens ?? ""), "an agent asking for its slides is not told where it opens");
    const { slides: [found] } = await ok("find_slides", { dataset: "made-up", query: "CASE-1" });
    check(found?.project === "catalog.made-up.0" && found.slide === packed.image, `the dataset lists ${JSON.stringify(found)}`);
    const cat = await ok("open_slide", { project: found.project, slide: found.slide });
    check(cat?.name === "MADE-UP-1", `opening it answers ${JSON.stringify(cat)}`);
    await page.waitForURL(/catalog\.made-up\.0/, { timeout: 10000 });
    check(/no dataset/.test((await use("find_slides", { dataset: "none" })).error ?? ""), "a dataset that isn't there gives no reason");
    check(errors.length === 0, `page errors with an agent: ${errors.join("; ")}`);
    await agentBrowser.close();
  }

  check(notThere.length === 0, `a visitor's page asked for ${notThere.join(", ")}`);
  check(refused.length === 0, `the site refused changes: ${refused.join(", ")}`);
} catch (e) {
  failures.push(String(e?.stack || e));
  console.error(e);
  if (last) {
    console.error("at", last.url());
    console.error(await last.evaluate(() => JSON.stringify({ place: window.patina?.page?.()?.place, mode: window.patina?.page?.()?.mode, text: document.body.innerText.slice(0, 400) })).catch(String));
    await shot(last, "failed").catch(() => {});
  }
} finally {
  await browser.close();
}
if (failures.length) {
  console.error(`view-only site: ${failures.length} failed`);
  process.exit(1);
}
console.log("view-only site: ok");
process.exit(0);
