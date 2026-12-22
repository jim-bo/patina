// Radiology read straight from the Imaging Data Commons in a browser,
// without the viewer: the source and decoders patina.bio relies on.
//
// For each series it (1) lists and sorts it in Chromium and decodes every
// slice there, and compares each slice's digest and the order with the
// desktop decoders' on the same files, fetched from S3 (the browser reads
// Google's copy); (2) measures time to the list, to the first slice and to
// the whole series, on a simulated connection and an empty cache.
//
//   cargo build --release -p patina-radiology --example idc_browser --target wasm32-unknown-unknown
//   cargo build --release -p patina-radiology --example idc_digest
//   node e2e/radiology/idc-browser.mjs [--mbit 50] [UUID...]
//
// Needs wasm-bindgen (trunk's copy is found by itself) and the network.
import { execFileSync } from "node:child_process";
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { homedir, tmpdir } from "node:os";
import { join } from "node:path";
import { createRequire } from "node:module";

const { chromium } = createRequire(import.meta.url)("playwright");
const args = process.argv.slice(2);
const at = args.indexOf("--mbit");
const mbit = at < 0 ? 50 : Number(args.splice(at, 2)[1]);
// The showcase's series, whose headers the site keeps: a kidney CT, a
// prostate MR, and a chest PET/CT.
const kept = "deploy/cloudflare/public/radiology";
const uuids = args.length ? args : readdirSync(kept).filter((f) => /^[0-9a-f-]{36}\.json$/.test(f)).map((f) => f.slice(0, 36));
const target = process.env.CARGO_TARGET_DIR || "target";

const work = mkdtempSync(join(tmpdir(), "patina-idc-"));
const site = join(work, "site");
mkdirSync(site);
function bindgen() {
  if (process.env.WASM_BINDGEN) return process.env.WASM_BINDGEN;
  try {
    execFileSync("wasm-bindgen", ["--version"], { stdio: "ignore" });
    return "wasm-bindgen";
  } catch {
    const cache = join(homedir(), ".cache", "trunk");
    const dir = readdirSync(cache).filter((d) => d.startsWith("wasm-bindgen-")).sort().at(-1);
    return join(cache, dir, "wasm-bindgen");
  }
}
execFileSync(bindgen(), [
  "--target", "web", "--no-typescript", "--out-dir", site,
  join(target, "wasm32-unknown-unknown/release/examples/idc_browser.wasm"),
]);
writeFileSync(join(site, "index.html"), "<!doctype html><title>idc</title>");
const indexed = (uuid) => existsSync(join(kept, `${uuid}.json`));
for (const u of uuids.filter(indexed)) copyFileSync(join(kept, `${u}.json`), join(site, `${u}.json`));
const server = createServer((req, res) => {
  const name = req.url === "/" ? "index.html" : req.url.slice(1);
  try {
    const type = name.endsWith(".js") ? "text/javascript" : name.endsWith(".wasm") ? "application/wasm" : "text/html";
    res.writeHead(200, { "content-type": type }).end(readFileSync(join(site, name.replaceAll("..", ""))));
  } catch {
    res.writeHead(404).end();
  }
}).listen(0, "127.0.0.1");
await new Promise((ok) => server.once("listening", ok));
const origin = `http://127.0.0.1:${server.address().port}/`;

const S3 = "https://idc-open-data.s3.amazonaws.com";
async function desktop(uuid) {
  const dir = join(work, uuid);
  mkdirSync(dir);
  const xml = await (await fetch(`${S3}/?list-type=2&prefix=${uuid}/`)).text();
  if (xml.includes("<IsTruncated>true")) throw new Error("over 1,000 images: pick a smaller series");
  const keys = [...xml.matchAll(/<Key>([\w./-]+\.dcm)<\/Key>/g)].map((m) => m[1]);
  let next = 0;
  await Promise.all(
    Array.from({ length: 16 }, async () => {
      while (next < keys.length) {
        const k = keys[next++];
        const r = await fetch(`${S3}/${k}`);
        if (!r.ok) throw new Error(`${k}: ${r.status}`);
        writeFileSync(join(dir, k.split("/")[1]), Buffer.from(await r.arrayBuffer()));
      }
    }),
  );
  return execFileSync(join(target, "release/examples/idc_digest"), [dir], { encoding: "utf8" }).trim().split("\n");
}

const proxy = process.env.HTTPS_PROXY ? { server: process.env.HTTPS_PROXY, bypass: "127.0.0.1" } : undefined;
const browser = await chromium.launch({ proxy });
let failed = false;
for (const uuid of uuids) {
  const want = await desktop(uuid);
  const page = await browser.newPage();
  page.on("console", (m) => m.type() === "error" && console.error("page:", m.text()));
  await page.goto(origin);
  const got = await page.evaluate(async (uuid) => {
    const m = await import("/idc_browser.js");
    await m.default();
    const p = await m.Page.open(uuid);
    const n = p.slices();
    const out = new Array(n);
    let next = 0;
    await Promise.all(Array.from({ length: 8 }, async () => {
      while (next < n) { const i = next++; out[i] = await p.digest(i); }
    }));
    return { label: p.label(), out };
  }, uuid);
  const bad = want.filter((w, i) => w !== got.out[i]).length + Math.abs(want.length - got.out.length);
  if (bad) failed = true;
  console.log(`${bad ? "FAILED" : "ok"}: ${got.label}: ${want.length - bad} of ${want.length} slices the same as the desktop decoders, in the same order`);
  await page.close();

  // Speed, on a new page with an empty cache: as patina.bio opens it, with
  // the site's own headers, and from the bucket alone.
  for (const index of indexed(uuid) ? [`/${uuid}.json`, undefined] : [undefined]) {
  const context = await browser.newContext();
  const slow = await context.newPage();
  const cdp = await context.newCDPSession(slow);
  await slow.goto(origin);
  await cdp.send("Network.enable");
  await cdp.send("Network.emulateNetworkConditions", {
    offline: false, latency: 20, downloadThroughput: (mbit * 1e6) / 8, uploadThroughput: 1e6,
  });
  let bytes = 0;
  cdp.on("Network.loadingFinished", (e) => (bytes += e.encodedDataLength));
  const t = await slow.evaluate(async ({ uuid, index }) => {
    const m = await import("/idc_browser.js");
    await m.default();
    const t0 = performance.now();
    const p = await m.Page.open(uuid, index);
    const listed = performance.now() - t0;
    const n = p.slices(), mid = n >> 1;
    let work = [];
    const one = async (i) => {
      const b = await p.grey(i);
      work.push(new DataView(b.buffer, b.byteOffset + b.length - 8, 8).getFloat64(0, true));
    };
    await one(mid);
    const first = performance.now() - t0;
    // The whole series, nearest the middle first, as the viewer loads it.
    const order = Array.from({ length: n }, (_, i) => i).filter((i) => i !== mid).sort((a, b) => Math.abs(a - mid) - Math.abs(b - mid));
    const t1 = performance.now();
    let next = 0;
    await Promise.all(Array.from({ length: 8 }, async () => { while (next < order.length) await one(order[next++]); }));
    work.sort((a, b) => a - b);
    return { listed, first, all: performance.now() - t1, n, p50: work[work.length >> 1], max: work.at(-1) };
  }, { uuid, index });
  console.log(
    `  ${index ? "headers from the site" : "headers from the bucket"}, at ${mbit} Mbit/s: listed ${Math.round(t.listed)} ms, first slice ${Math.round(t.first)} ms, all ${t.n} slices ${(t.all / 1000).toFixed(1)} s ` +
      `(${(t.n / (t.all / 1000)).toFixed(0)} slices/s), decode + window ${t.p50.toFixed(0)} ms median, ${t.max.toFixed(0)} ms worst, ${(bytes / 1e6).toFixed(0)} MB`,
  );
  await context.close();
  }
}
await browser.close();
server.close();
process.exit(failed ? 1 : 0);
