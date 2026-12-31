// The data catalog on the view-only site: slides from tile packs, the tile
// server within its monthly limit, and the daily clean-up.

import { carried, counted, filtered, readPicked, writePicked } from "../../../web-shell/src/lib/facets.js";
import { test, beforeEach } from "node:test";
import assert from "node:assert/strict";
import { DatabaseSync } from "node:sqlite";
import worker, { reset } from "../src/worker.js";
import { Books, nextMonth } from "../src/books.js";
import { coldest } from "../src/cleanup.js";
import { packKey } from "../src/packs.js";
import { RENDERER, versions } from "../src/renderer.js";
import { IDLE_MS, USD_PER_SECOND } from "../tiles/cost.js";
import { imageId, missing, version } from "../scripts/warm-catalog.mjs";
import { sign } from "../scripts/r2.mjs";
import { forgetLists, isRun, scanOutlines } from "../src/catalog.js";
import { features } from "../src/outlines.js";
import { execFileSync } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const utf8 = (s) => new TextEncoder().encode(s);

/** R2 with ranges, conditions and listings. */
class Bucket {
  objects = new Map();
  reads = [];
  async get(key, { range, onlyIf } = {}) {
    this.reads.push([key, range?.offset, range?.length]);
    const o = this.objects.get(key);
    if (!o) return null;
    if (onlyIf && onlyIf.etagMatches !== o.etag) return { key, etag: o.etag };
    const b = range ? o.bytes.slice(range.offset, range.offset + range.length) : o.bytes;
    return { key, size: o.bytes.length, etag: o.etag, httpMetadata: o.meta ?? {}, arrayBuffer: async () => b.slice().buffer, text: async () => new TextDecoder().decode(b), body: new Blob([b]).stream() };
  }
  async put(key, value, opts = {}) {
    const bytes = typeof value === "string" ? utf8(value) : new Uint8Array(value);
    this.objects.set(key, { bytes, etag: `e${this.objects.size}`, meta: opts.httpMetadata });
  }
  async delete(keys) {
    for (const k of [keys].flat()) this.objects.delete(k);
  }
  async list({ prefix, delimiter }) {
    const keys = [...this.objects.keys()].filter((k) => k.startsWith(prefix)).sort();
    if (delimiter) return { objects: [], delimitedPrefixes: [...new Set(keys.map((k) => k.slice(0, k.indexOf("/") + 1)))], truncated: false };
    return { objects: keys.map((key) => ({ key, size: this.objects.get(key).bytes.length })), truncated: false };
  }
}

/** A pack as `patina-server pack-tiles` writes it. `tiles`: every index
 * entry's bytes, in order. */
function makePack({ info, levels, per_tile = 1, tiles, stats, pad = 0 }) {
  const thumb = utf8("THUMB");
  const header = utf8(JSON.stringify({ uri: "s3://x/y/", info, stats, per_tile, levels, tiles: tiles.length, thumbnail: true, pad: "x".repeat(pad) }));
  const parts = [...tiles, thumb];
  let at = 8 + header.length + parts.length * 12;
  const out = new Uint8Array(at + parts.reduce((n, p) => n + p.length, 0));
  const v = new DataView(out.buffer);
  out.set(utf8("PTP1"));
  v.setUint32(4, header.length, true);
  out.set(header, 8);
  parts.forEach((p, i) => {
    v.setBigUint64(8 + header.length + i * 12, BigInt(at), true);
    v.setUint32(8 + header.length + i * 12 + 8, p.length, true);
    out.set(p, at);
    at += p.length;
  });
  return out;
}

const jpeg = (s) => new Uint8Array([0xff, 0xd8, ...utf8(s)]);
const URI = "s3://idc-open-data/0001/";
const IMG = imageId(URI);
const PAGE = "/api/v1/projects/catalog.gtex.0";
const LISTS = {
  "datasets.json": { page: 60, slides: 1, datasets: [{ id: "gtex", title: "GTEx", description: "Normal tissue", licence: "CC-BY-4.0", citation: "doi:1", homepage: "https://x", organs: ["skin"], stains: ["H&E"], slides: 1, pages: 1 }] },
  "gtex/0.json": [{ image: IMG, name: "GTEX-1", case: "GTEX-1", fields: { Stain: "H&E", Organ: "skin" } }],
  [`images/${IMG.slice(0, 2)}.json`]: { [IMG]: ["gtex", 0, URI] },
};
const INFO = { name: "a", levels: [{ width: 1000, height: 500, downsample: 1 }, { width: 250, height: 125, downsample: 4 }], tile_size: 256, channels: "Rgb", associated: [] };

let env, waits, asked, lease;
const ctx = { waitUntil: (p) => waits.push(p) };
const get = (path, opts = {}) => worker.fetch(new Request(`https://site${path}`, opts), env, ctx);
beforeEach(async () => {
  reset();
  waits = [];
  asked = [];
  lease = { ok: true };
  const bucket = new Bucket();
  await bucket.put("current.json", JSON.stringify({ format: 1, version: "v", manifest: "m" }));
  await bucket.put("m", JSON.stringify({ version: "v", images: [], image_uris: {}, projects: [], routes: {} }));
  const calls = [];
  const books = {
    calls,
    lease: async (i) => (calls.push(["lease", i]), lease),
    state: async () => ({ paused: !lease.ok, until: "2027-01-01T00:00:00.000Z" }),
    stored: async (...a) => void calls.push(["stored", ...a]),
    viewed: async (i) => void calls.push(["viewed", i]),
  };
  env = {
    SNAPSHOT: bucket,
    TILES: bucket,
    ASSETS: {
      fetch: async (r) => {
        const list = LISTS[new URL(r.url).pathname.replace("/catalog-data/", "")];
        return list ? Response.json(list) : new Response("<html>", { headers: { "content-type": "text/html" } });
      },
    },
    TILE_SERVER: { getByName: () => ({ fetch: async (r) => (asked.push([new URL(r.url).pathname, r.headers.get("x-patina-uri")]), new Response(jpeg("made"), { headers: { "content-type": "image/jpeg" } })) }) },
    LEDGER: { getByName: () => books },
    books,
  };
});
const putPack = (which = "overview", v = 1, over = {}) =>
  env.TILES.put(packKey(which, v, IMG), makePack({ info: INFO, levels: [{ level: 1, cols: 1, rows: 1, first: 0 }], tiles: [jpeg(`${which}${v}`)], ...over }));

test("a page of a dataset is a read-only project to the viewer", async () => {
  const p = await (await get(PAGE)).json();
  assert.equal(p.name, "GTEx");
  assert.equal(p.access.level, "read-only");
  assert.deepEqual(await (await get(`${PAGE}/slides`)).json(), [{ id: IMG, name: "GTEX-1", uri: `/api/v1/images/${IMG}`, stain: "H&E" }]);
  const [r] = await (await get(`${PAGE}/slides/query`)).json();
  assert.ok(r.metadata.some((m) => m.key === "Licence" && m.value === "CC-BY-4.0"));
  assert.ok(r.metadata.some((m) => m.key === "Source" && m.value === "doi:1"), "the credit goes with the slide");
  assert.equal(await (await get(`${PAGE}/slides/${IMG}/display`)).json(), null);
  assert.equal((await get(`${PAGE}/slides/${IMG}/detections?part=outlines`)).status, 204);
  assert.equal((await get(`${PAGE}/slides/${IMG}/annotations`, { method: "PUT", body: "{}" })).status, 405);
  for (const path of ["/api/v1/projects/catalog.gtex.7", "/api/v1/projects/catalog.nope.0", `${PAGE}/slides/${"0".repeat(20)}`]) {
    assert.equal((await get(path)).status, 404, path);
  }
});

test("a prepared slide opens from its pack, with one read and no tile server", async () => {
  await putPack();
  env.TILES.reads.length = 0;
  assert.deepEqual(await (await get(`${PAGE}/slides/${IMG}/info`)).json(), INFO);
  assert.equal(await (await get(`/api/v1/images/${IMG}/thumbnail`)).text(), "THUMB");
  const t = await get(`/api/v1/images/${IMG}/tiles/1/0/0`);
  assert.equal(t.headers.get("content-type"), "image/jpeg");
  assert.deepEqual(new Uint8Array(await t.arrayBuffer()), jpeg("overview1"));
  assert.equal(env.TILES.reads.filter(([k]) => k.startsWith("packs/")).length, 1);
  assert.deepEqual(asked, []);
  assert.deepEqual(env.books.calls, [["viewed", IMG]]);
});

test("a close-up is made once, counted, and kept", async () => {
  await putPack();
  const t = await get(`/api/v1/images/${IMG}/tiles/0/1/1`);
  assert.equal(t.headers.get("x-patina-tile"), "rendered");
  await Promise.all(waits);
  assert.deepEqual(asked, [[`/api/v1/images/${IMG}/tiles/0/1/1`, URI]]);
  assert.deepEqual(env.books.calls, [["lease", IMG], ["stored", IMG, 6]]);
  assert.equal((await get(`/api/v1/images/${IMG}/tiles/0/1/1`)).headers.get("x-patina-tile"), "stored");
  assert.equal(asked.length, 1);
});

test("with the month's money spent, only what is stored is shown, and why", async () => {
  await putPack();
  lease = { ok: false, why: "paused" };
  const t = await get(`/api/v1/images/${IMG}/tiles/0/1/1`);
  assert.equal(t.status, 503);
  assert.equal((await t.json()).error, "render_paused");
  assert.deepEqual(asked, []);
  assert.equal((await get(`/api/v1/images/${IMG}/tiles/1/0/0`)).status, 200);
  assert.deepEqual(await (await get(`/api/v1/images/${IMG}/ready`)).json(), { overview: true, full: false, paused: true, until: "2027-01-01T00:00:00.000Z" });
});

test("a visitor over the limit is told to wait, and costs nothing", async () => {
  env.RENDER_LIMIT = { limit: async ({ key }) => ({ success: key !== "1.2.3.4" }) };
  const path = `/api/v1/images/${IMG}/tiles/0/1/1`;
  const t = await get(path, { headers: { "cf-connecting-ip": "1.2.3.4" } });
  assert.equal(t.status, 429);
  assert.deepEqual([asked, env.books.calls], [[], []]);
  assert.equal((await get(path, { headers: { "cf-connecting-ip": "5.6.7.8" } })).status, 200);
});

test("an image that is neither published nor in the catalog is refused", async () => {
  for (const part of ["tiles/0/0/0", "info", "ready"]) assert.equal((await get(`/api/v1/images/${"0".repeat(20)}/${part}`)).status, 404);
  assert.deepEqual(asked, []);
});

test("a full pack answers every level; a damaged tile is not asked for again", async () => {
  await putPack();
  // Bigger than what is read whole, so the index and tile are ranges.
  const tiles = Array.from({ length: 9 }, (_, i) => (i === 5 ? new Uint8Array() : i === 8 ? new Uint8Array(9e6) : jpeg(`f${i}`)));
  await putPack("full", 1, { levels: [{ level: 1, cols: 1, rows: 1, first: 0 }, { level: 0, cols: 4, rows: 2, first: 1 }], tiles, pad: 70_000 });
  const at = (c, r) => get(`/api/v1/images/${IMG}/tiles/0/${c}/${r}`);
  assert.deepEqual(new Uint8Array(await (await at(1, 1)).arrayBuffer()), jpeg("f6"));
  assert.equal((await at(0, 1)).status, 404);
  assert.deepEqual(asked, []);
  assert.equal((await (await get(`/api/v1/images/${IMG}/ready`)).json()).full, true);
});

test("a multiplex pack holds a tile per channel", async () => {
  const info = { ...INFO, channels: { Multi: { pixel_type: "U16", channels: [{ name: "DNA" }, { name: "CD8" }] } } };
  const tiles = ["PCV1-a", "PCV1-b"].map(utf8);
  await putPack("overview", 1, { info, per_tile: 2, tiles, stats: [{ min: 0 }, { min: 1 }] });
  const t = await get(`/api/v1/images/${IMG}/tiles/1/0/0?c=1&enc=view`);
  assert.equal(await t.text(), "PCV1-b");
  assert.equal(t.headers.get("content-type"), "application/x-patina-view");
  assert.equal((await (await get(`/api/v1/images/${IMG}/stats`)).json()).length, 2);
});

test("raising a renderer version redoes that kind of slide only, and old tiles stay until then", async () => {
  const next = { ...RENDERER, dicom: 2 };
  const uris = [URI, "s3://b/slide.tif"];
  const have = new Set(uris.map((u) => packKey("overview", 1, imageId(u))));
  assert.deepEqual(missing(uris, "overview", have, RENDERER), []);
  assert.deepEqual(missing(uris, "overview", have, next), [URI]);
  assert.equal(version(URI, next), 2);
  assert.deepEqual(versions("dicom", next), [2, 1]);
});

test("the books charge a visit once and stop at the month's limit", () => {
  const db = new DatabaseSync(":memory:");
  const sql = { exec: (q, ...a) => db.prepare(q).all(...a) };
  const visit = ((IDLE_MS + 20_000) / 1000) * USD_PER_SECOND;
  const b = new Books(sql, { usd: visit * 2.5, running: 2 });
  const t = Date.UTC(2026, 11, 30);
  assert.equal(b.lease("a", t).ok, true);
  assert.equal(b.lease("a", t).ok, true, "the same moment costs nothing more");
  assert.ok(Math.abs(b.state(t).used_usd - visit) < 1e-9);
  b.lease("a", t + 60_000);
  assert.ok(Math.abs(b.state(t).used_usd - visit - 60 * USD_PER_SECOND) < 1e-9);
  assert.equal(b.lease("b", t + 60_000).ok, true);
  assert.deepEqual(b.lease("c", t + 60_000), { ok: false, why: "paused", until: "2027-01-01T00:00:00.000Z" });
  assert.equal(b.state(t).paused, true);
  const january = Date.UTC(2027, 0, 1);
  assert.equal(b.state(january).paused, false);
  assert.equal(b.lease("a", january).ok && b.lease("b", january).ok, true);
  assert.equal(nextMonth(january), "2027-02-01T00:00:00.000Z");
  const c = new Books({ exec: ((d) => (q, ...a) => d.prepare(q).all(...a))(new DatabaseSync(":memory:")) }, { usd: 10, running: 2 });
  assert.ok(c.lease("a", t).ok && c.lease("b", t).ok);
  assert.equal(c.lease("c", t).why, "busy");
  assert.equal(c.lease("a", t + 1000).ok, true, "one already running goes on");
  assert.equal(c.lease("c", t + IDLE_MS + 30_000).ok, true, "asleep by now");
});

test("the clean-up deletes the least viewed first, never the examples", async () => {
  assert.deepEqual(coldest([{ size: 5, views: 1 }], 5), []);
  assert.deepEqual(coldest([{ size: 5, views: 3 }, { size: 5, views: 1 }, { size: 5, views: 2 }], 11).map((i) => i.views), [1, 2]);

  const [example, hot, cold] = ["a", "b", "c"].map((c) => c.repeat(20));
  const big = new Uint8Array(600);
  for (const i of [example, hot, cold]) await env.TILES.put(packKey("full", 1, i), big);
  await env.TILES.put(packKey("overview", 1, hot), big);
  await env.TILES.put(packKey("overview", 2, hot), big);
  await env.TILES.put(`tiles/${cold}/0/0/0`, big);
  await env.TILES.put(`tiles/${example}/0/0/0`, big);
  await env.TILES.put("m", JSON.stringify({ version: "v", images: [example], image_uris: {}, projects: [], routes: {} }));
  let cleaned;
  Object.assign(env.books, { slides: async () => ({ [hot]: [0, 9], [cold]: [600, 1], [example]: [600, 0] }), cleaned: async (i) => (cleaned = i) });
  Object.assign(env, { CLOSEUP_GB: "0.000001", OVERVIEW_GB: "1" });
  await worker.scheduled({}, env);
  const left = [...env.TILES.objects.keys()].filter((k) => /^(packs|tiles)/.test(k)).sort();
  assert.deepEqual(left, [packKey("full", 1, example), packKey("full", 1, hot), packKey("overview", 2, hot), `tiles/${example}/0/0/0`].sort());
  assert.deepEqual(cleaned, [cold]);
});

test("requests to R2 are signed as S3 asks", () => {
  // The GET-object example in Amazon's Signature Version 4 documentation.
  const empty = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
  const h = sign({ method: "GET", url: "https://examplebucket.s3.amazonaws.com/test.txt", id: "AKIAIOSFODNN7EXAMPLE", secret: "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY", now: "2013-05-24T00:00:00.000Z", region: "us-east-1", headers: { range: "bytes=0-9" }, payload: empty });
  assert.match(h.authorization, /Signature=f0e8bdb87c964420e857bd35b5d6ed310bd44f0170aba48dd91039c6036bdb41$/);
});

test("a marker is found with or without its hyphen", () => {
  const items = [{ text: "breast IHC: Ki-67", has: {} }, { text: "breast H&E", has: {} }];
  for (const words of ["Ki67", "ki-67", "breast KI67"]) assert.equal(filtered(items, words, {}).length, 1, words);
});

test("catalog filters: alternatives in a group, all groups must hold, live counts", () => {
  const items = [
    { text: "Lung one", has: { stain: ["H&E", "IHC"], organ: ["lung"] } },
    { text: "Lung two", has: { stain: ["H&E"], organ: ["lung", "colon"] } },
    { text: "Skin", has: { stain: ["Giemsa"], organ: ["skin"] } },
  ];
  const names = (words, picked) => filtered(items, words, picked).map((i) => i.text);
  assert.deepEqual(names("", { stain: ["IHC", "Giemsa"], organ: [] }), ["Lung one", "Skin"]);
  assert.deepEqual(names("LUNG", { stain: ["H&E"], organ: ["colon"] }), ["Lung two"]);
  assert.deepEqual(counted(items, "", { stain: ["IHC"], organ: ["skin"] }, ["stain", "organ"]), {
    stain: [["H&E", 0, 2], ["Giemsa", 1, 1], ["IHC", 0, 1]],
    organ: [["lung", 1, 2], ["colon", 0, 1], ["skin", 0, 1]],
  });
  // A pick changes counts, not the order or what is offered.
  const order = (picked) => counted(items, "", picked, ["stain", "organ"]).stain.map(([v]) => v);
  for (const picked of [{ organ: ["skin"] }, { stain: ["IHC"], organ: ["lung"] }]) assert.deepEqual(order(picked), order({}));
  // A link made with a study's own word finds what it found.
  const part = { text: "x", has: { organ: ["pancreas"] }, published: { organ: "head of pancreas" } };
  assert.equal(filtered([part], "", { organ: ["head of pancreas"] }).length, 1);
  assert.equal(filtered([part], "", { organ: ["tail of pancreas"] }).length, 0);
  const picked = { stain: ["H&E", "IHC"], organ: [] };
  assert.deepEqual(readPicked(writePicked("a b", picked), ["stain", "organ"]), picked);
});

test("organs and stains picked among the datasets go along to one whose slides carry them", () => {
  const gtex = { organs: ["skin", "pancreas"], methods: ["H&E"], not_on_slides: [] };
  const picked = { organ: ["pancreas", "eye"], stain: ["IHC"], type: ["Brightfield"] };
  assert.equal(carried(gtex, picked), "organ=pancreas");
  assert.equal(carried(gtex, { stain: ["H&E"] }), "stain=H%26E");
  assert.equal(carried({ ...gtex, not_on_slides: ["pancreas"] }, picked), "");
  assert.equal(carried(gtex, { organ: [], stain: [] }), "");
});

const file = (p) => readFileSync(new URL(p, import.meta.url), "utf8");

test("the outlines published for a scan are those the apps list", async () => {
  const out = mkdtempSync(join(tmpdir(), "lists-"));
  execFileSync("python3", [fileURLToPath(new URL("../scripts/catalog.py", import.meta.url)), out]);
  const env = { ASSETS: { fetch: async (r) => new Response(readFileSync(join(out, new URL(r.url).pathname.replace("/catalog-data/", ""))), { headers: { "content-type": "application/json" } }) } };
  forgetLists();
  // The same file is held to `of_scan` in crates/patina-catalog/src/outlines.rs.
  const { scan, outlines } = JSON.parse(file("fixtures/scan-outlines.json"));
  assert.deepEqual(await scanOutlines(env, scan), { outlines });
  assert.deepEqual(await scanOutlines(env, "00000000-0000-4000-8000-000000000000"), { outlines: [] });
  // What may not be used commercially is left out here.
  const sets = JSON.parse(readFileSync(join(out, "outlines/sets.json"), "utf8"));
  assert.ok(Object.values(sets).every((s) => /^CC(0| BY) /.test(s.licence)) && !sets.nsclc_radiomics);
  forgetLists();
  rmSync(out, { recursive: true });
});

test("published outlines become the features the apps make of them", () => {
  const out = mkdtempSync(join(tmpdir(), "lists-"));
  execFileSync("python3", [fileURLToPath(new URL("../scripts/catalog.py", import.meta.url)), out]);
  const read = (p) => JSON.parse(readFileSync(join(out, p), "utf8"));
  const layer = read("camelyon16/outlines.json");
  assert.deepEqual(features(layer, "tumor_001", file("fixtures/outlines.xml")), JSON.parse(file("fixtures/outlines.json")));
  assert.throws(() => features(layer, "x", "<html>"), /not ASAP/);
  const all = ["camelyon16", "camelyon17"].map((d) => Array.from({ length: read("datasets.json").datasets.find((x) => x.id === d).pages }, (_, i) => read(`${d}/${i}.json`)).flat().filter((s) => s.outlines));
  assert.deepEqual(all.map((s) => s.length), [160, 50]);
  assert.match(all[0][0].outlines, /^https:\/\/camelyon-dataset\.s3\.amazonaws\.com\/CAMELYON16\/annotations\/.*\.xml$/);

  // Filters offer shared terms; the slide keeps its published words.
  const { organ, stain } = read("hcmi-cmdc/facets.json");
  assert.ok(organ.some(([o]) => o === "pancreas") && !organ.some(([o]) => o === "head of pancreas"));
  assert.ok(stain.length);
  // In the order the page keeps, and what no slide says is not carried along.
  assert.deepEqual(organ, [...organ].sort((a, b) => b[1] - a[1] || (a[0] < b[0] ? -1 : 1)));
  const sets = read("datasets.json").datasets;
  assert.deepEqual(sets.find((d) => d.id === "camelyon16").not_on_slides.sort(), ["breast", "lymph node"]);
  for (const d of sets) {
    const facets = read(`${d.id}/facets.json`);
    for (const [key, values] of [["organ", d.organs], ["stain", d.methods]])
      for (const v of values) assert.ok(d.not_on_slides.includes(v) || facets[key].some(([f]) => f === v), `${d.id}: ${v}`);
  }
  const [head, ...rows] = readFileSync(join(out, "hcmi-cmdc/all.tsv"), "utf8").trimEnd().split("\n").map((l) => l.split("\t"));
  const at = (name) => head.indexOf(name);
  assert.equal(rows.filter((r) => r[at("organs")].split("|").includes("pancreas")).length, organ.find(([o]) => o === "pancreas")[1]);
  assert.ok(rows.some((r) => r[at("organ")] === "head of pancreas" && r[at("organs")] === "pancreas"));
  assert.deepEqual(read("datasets.json").datasets.find((d) => d.id === "xenium-10x").methods, ["DAPI", "Cell segmentation stains", "Multiplex IF"]);

  // Of the Xenium and Visium HD runs, only those prepared for the site.
  for (const [id, listFile] of [["xenium-10x", "../xenium.tsv"], ["visium-hd-10x", "../visium-hd.tsv"]]) {
    const runs = read(`${id}/0.json`);
    assert.deepEqual(runs.length, file(listFile).split("\n").filter((l) => l.startsWith(`${id}\t`)).length);
    const of = read("datasets.json").datasets.find((d) => d.id === id);
    assert.equal(of.slides, runs.length);
    assert.match(of.description, new RegExp(`^${runs.length} of these \\d+ runs open here\\.`));
    assert.ok(runs.every((r) => isRun(read(`images/${r.image.slice(0, 2)}.json`)[r.image][2])));
  }

  // The scans of a slide's patient, and only those on the list.
  const found = read("cmb-lca/scans.json");
  const { scans, scanned } = read("datasets.json").datasets.find((d) => d.id === "cmb-lca");
  assert.deepEqual([scans, Object.keys(found).length], [["CT", "MR", "PET"], scanned]);
  const listed = new Set(file("../scans.tsv").split("\n").filter((l) => l.startsWith("cmb-lca\t")).map((l) => l.split("\t")[1]));
  assert.deepEqual(new Set(Object.values(found).flat().map(([series]) => series)), listed);
  const kinds = Object.values(read("tcga-lusc/scans.json")).flat().map(([, kind]) => kind);
  assert.deepEqual([...new Set(kinds)].sort(), ["CT", "PET"]);
  // Two datasets' scans are in the archive's second bucket.
  assert.ok(Object.values(read("cptac-cm/scans.json")).flat().every((s) => s[5] === "idc-2"));
  assert.ok(Object.values(found).flat().every((s) => s.length === 5));
  const slides = Array.from({ length: read("datasets.json").datasets.find((d) => d.id === "cmb-lca").pages }, (_, i) => read(`cmb-lca/${i}.json`)).flat();
  assert.ok(slides.every((s) => !!s.scans === s.case in found));
  assert.equal(read("cmb-lca/facets.json").scans[0][0], "CT");
  rmSync(out, { recursive: true });
});

test("a slide's outlines are read from its dataset when it is opened", async (t) => {
  const other = "f".repeat(20);
  LISTS["gtex/outlines.json"] = { prefix: "p", classes: {}, properties: { patina: { description: "d" } } };
  const page = LISTS["gtex/0.json"];
  LISTS["gtex/0.json"] = [{ ...page[0], outlines: "https://b.s3.amazonaws.com/a.xml" }, { ...page[0], image: other }];
  t.after(() => {
    LISTS["gtex/0.json"] = page;
    delete LISTS["gtex/outlines.json"];
  });
  const read = [];
  let answer = () => new Response(file("fixtures/outlines.xml"));
  t.mock.method(globalThis, "fetch", async (u) => (read.push(u), answer()));
  const ask = (i) => get(`${PAGE}/slides/${i}/annotations`);
  assert.equal((await (await ask(other)).json()).features.features.length, 0);
  assert.deepEqual(read, []);
  const got = await (await ask(IMG)).json();
  assert.equal(got.revision, 1);
  assert.deepEqual(got.features.features.map((f) => f.properties.name), ["Tumor 1", "Tumor 2", "Exclusion 1", "Edge & \u03b2", "Annotation 5"]);
  assert.deepEqual(read, ["https://b.s3.amazonaws.com/a.xml"]);
  // Not "none": the reader is told.
  for (const bad of [() => new Response("no", { status: 503 }), () => new Response("<html>"), () => new Response("x", { headers: { "content-length": "99999999" } })]) {
    answer = bad;
    const r = await ask(IMG);
    assert.deepEqual([r.status, r.headers.get("cache-control")], [503, "no-store"]);
  }
});

test("datasets that don't open on the site are listed apart, with why, and none of their slides", (t) => {
  const out = mkdtempSync(join(tmpdir(), "patina-catalog-"));
  t.after(() => rmSync(out, { recursive: true }));
  execFileSync("python3", [fileURLToPath(new URL("../scripts/catalog.py", import.meta.url)), out]);
  const { datasets, elsewhere } = JSON.parse(readFileSync(join(out, "datasets.json"), "utf8"));
  const of = (id) => elsewhere.find((d) => d.id === id);
  assert.deepEqual([of("acrobat").needs, of("acrobat").why], ["download", ["zip"]]);
  assert.deepEqual([of("nadt-prostate").needs, of("nadt-prostate").why], ["download", ["aspera"]]);
  // CZI files can't be read in parts, though its rule names no action.
  assert.equal(of("surgen").needs, "download");
  assert.deepEqual([of("tiger").needs, of("tiger").why], ["app", ["non-commercial"]]);
  assert.deepEqual(of("hest-1k").why, ["archive", "non-commercial", "account"]);
  for (const d of elsewhere) {
    assert.ok(d.why.length && ["download", "app"].includes(d.needs), d.id);
    assert.ok(!datasets.some((x) => x.id === d.id), d.id);
    assert.ok(!existsSync(join(out, d.id)), d.id);
  }
});
