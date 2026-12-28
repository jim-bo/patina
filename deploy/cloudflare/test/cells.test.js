// Xenium runs on the view-only site (src/cells.js): the cells and each gene's
// counts from one file, and nothing worked out by a server.

import { test, beforeEach } from "node:test";
import assert from "node:assert/strict";
import { gzipSync } from "node:zlib";
import worker, { reset } from "../src/worker.js";
import { cellsKey } from "../src/cells.js";
import { cleanup } from "../src/cleanup.js";
import { imageId } from "../scripts/warm-catalog.mjs";
import { planned } from "../scripts/prepare-xenium.mjs";

const URI = "https://x/run_outs.zip#{experiment.xenium,cells.parquet}";
const RUN = imageId(URI);
const PLAIN = "a".repeat(20);
const RUNS = "/api/v1/projects/catalog.xenium-10x.0";
const LISTS = {
  "datasets.json": { datasets: [{ id: "xenium-10x", title: "Xenium", licence: "CC-BY-4.0", slides: 1, pages: 1 }] },
  "xenium-10x/0.json": [{ image: RUN, name: "Kidney", case: "Kidney", fields: {} }, { image: PLAIN, name: "No cells", case: "", fields: {} }],
  [`images/${RUN.slice(0, 2)}.json`]: { [RUN]: ["xenium-10x", 0, URI] },
};

/** As crates/patina-server/src/cell_packs.rs writes it. */
function makeCells({ outlines, values, genes, counts }) {
  const parts = [outlines, values, genes, ...counts].map((p) => gzipSync(p));
  const sizes = parts.map((p) => p.length);
  const header = Buffer.from(JSON.stringify({ uri: URI, cells: 2, outlines: sizes[0], values: sizes[1], genes: sizes[2], counts: sizes.slice(3) }));
  const start = Buffer.alloc(8);
  start.write("PCP1");
  start.writeUInt32LE(header.length, 4);
  return Buffer.concat([start, header, ...parts]);
}

let objects, reads, asked, env;
const get = (path, headers = {}) => worker.fetch(new Request(`https://site${path}`, { headers }), env, { waitUntil() {} });
beforeEach(() => {
  reset();
  reads = [];
  asked = [];
  objects = new Map([
    ["current.json", Buffer.from('{"format":1,"version":"v","manifest":"m"}')],
    ["m", Buffer.from('{"version":"v","images":[],"image_uris":{},"projects":[],"routes":{}}')],
    [cellsKey(RUN), makeCells({ outlines: "OUTLINES", values: "VALUES", genes: "LIST", counts: ["EPCAM", "", "PTPRC"] })],
  ]);
  const bucket = {
    async get(key, { range, onlyIf } = {}) {
      reads.push(key);
      const all = objects.get(key);
      if (!all) return null;
      const etag = `e${all.length}`;
      if (onlyIf && onlyIf.etagMatches !== etag) return { key, etag };
      const b = new Uint8Array(range ? all.subarray(range.offset, range.offset + range.length) : all);
      return { key, etag, size: all.length, arrayBuffer: async () => b.slice().buffer, text: async () => new TextDecoder().decode(b), body: new Blob([b]).stream() };
    },
  };
  env = {
    SNAPSHOT: bucket,
    TILES: bucket,
    ASSETS: { fetch: async (r) => { const l = LISTS[new URL(r.url).pathname.replace("/catalog-data/", "")]; return l ? Response.json(l) : new Response("", { status: 404 }); } },
    TILE_SERVER: { getByName: () => ({ fetch: async (r) => (asked.push(r.url), new Response("made")) }) },
  };
});

test("each part of a run's cells is one range of its file", async () => {
  const text = async (path) => (await get(`${RUNS}/slides/${RUN}/${path}`)).text();
  assert.equal(await text("detections?format=4&part=outlines"), "OUTLINES");
  assert.equal(await text("detections?format=4&part=values"), "VALUES");
  assert.equal(await text("genes"), "LIST");
  assert.equal(await text("genes/0"), "EPCAM");
  assert.equal(await text("genes/1"), "", "a gene that no cell has");
  assert.equal(await text("genes/2"), "PTPRC");
  // The file is opened once.
  assert.equal(reads.filter((k) => k === cellsKey(RUN)).length, 7);
});

test("a browser gets the bytes as they are stored", async () => {
  const r = await get(`${RUNS}/slides/${RUN}/genes/2`, { "accept-encoding": "gzip, br" });
  assert.equal(r.headers.get("content-encoding"), "gzip");
  assert.deepEqual(Buffer.from(await r.arrayBuffer()), gzipSync("PTPRC"));
  assert.match(r.headers.get("cache-control"), /max-age/);
});

test("what is not there is not there, and nobody else is asked", async () => {
  for (const path of [`slides/${RUN}/genes/3`, `slides/${RUN}/genes/x`, `slides/${PLAIN}/genes`, `slides/${"b".repeat(20)}/genes`]) {
    assert.equal((await get(`${RUNS}/${path}`)).status, 404, path);
  }
  assert.equal((await get(`${RUNS}/slides/${PLAIN}/detections?part=outlines`)).status, 204);
  // The tile server cannot read a run.
  assert.equal((await get(`/api/v1/images/${RUN}/tiles/0/0/0`)).status, 404);
  assert.deepEqual(asked, []);
});

test("a header longer than the first read is read whole", async () => {
  const counts = Array.from({ length: 20_000 }, (_, i) => `gene ${i}`);
  objects.set(cellsKey(RUN), makeCells({ outlines: "O", values: "V", genes: "L", counts }));
  assert.equal(await (await get(`${RUNS}/slides/${RUN}/genes/19999`)).text(), "gene 19999");
});

test("a run that is prepared again is not mixed with the old one", async () => {
  await get(`${RUNS}/slides/${RUN}/genes/0`);
  objects.set(cellsKey(RUN), makeCells({ outlines: "NEW OUTLINES", values: "V", genes: "L", counts: ["NEW"] }));
  assert.notEqual((await get(`${RUNS}/slides/${RUN}/genes/0`)).status, 200);
  assert.equal(await (await get(`${RUNS}/slides/${RUN}/genes/0`)).text(), "NEW");
});

test("the clean-up leaves the runs alone", async () => {
  const held = [[`packs/overview/1/${RUN}.pack`, 900], [`packs/overview/1/${PLAIN}.pack`, 900], [cellsKey(RUN), 10]];
  const gone = [];
  const bucket = {
    list: async ({ prefix, delimiter }) => ({ objects: delimiter ? [] : held.filter(([k]) => k.startsWith(prefix)).map(([key, size]) => ({ key, size })), delimitedPrefixes: [], truncated: false }),
    delete: async (keys) => void gone.push(...keys),
  };
  await cleanup({ bucket, ledger: { slides: async () => ({}), cleaned: async () => {} }, keep: new Set(), overviewGb: 1e-7, closeupGb: 1 });
  assert.deepEqual(gone, [`packs/overview/1/${PLAIN}.pack`]);
});

test("preparing leaves out the runs that are there", () => {
  const rows = [{ series: "one", uri: URI }, { series: "two", uri: `${URI}2` }];
  const keys = (r) => [r.pack, r.cells];
  const all = planned(rows, new Set());
  assert.deepEqual(all.map((r) => r.series), ["one", "two"]);
  assert.deepEqual(keys(all[0]), [`packs/overview/1/${RUN}.pack`, cellsKey(RUN)]);
  assert.deepEqual(planned(rows, new Set(keys(all[0]))).map((r) => r.series), ["two"]);
  // Half of one is not a run.
  assert.equal(planned(rows, new Set([all[0].pack])).length, 2);
});
