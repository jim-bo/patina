// The view-only Worker against an in-memory R2 bucket. Run with
// `npm test` (Node 20 or later); no packages needed.
//
// With SNAPSHOT_DIR set to a `publish-static --out` folder, the
// "a real snapshot" test serves every path in it as well.

import { test, beforeEach } from "node:test";
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { existsSync, readFileSync, readdirSync, statSync } from "node:fs";
import { join, relative } from "node:path";
import worker, { reset } from "../src/worker.js";

class Bucket {
  constructor() {
    this.objects = new Map();
    this.reads = 0;
  }
  async get(key) {
    this.reads++;
    const o = this.objects.get(key);
    if (!o) return null;
    return {
      body: new Blob([o.bytes]).stream(),
      httpMetadata: o.httpMetadata,
      text: async () => new TextDecoder().decode(o.bytes),
      arrayBuffer: async () => o.bytes.slice().buffer,
    };
  }
  async put(key, value, opts = {}) {
    const bytes = typeof value === "string" ? new TextEncoder().encode(value) : new Uint8Array(value);
    this.objects.set(key, { bytes, httpMetadata: opts.httpMetadata ?? {} });
  }
}

function ctx() {
  const waits = [];
  return { waits, waitUntil: (p) => waits.push(p), done: () => Promise.all(waits) };
}

const IMAGE = "0123456789abcdef0123";
const P = "/api/v1/projects/p1";

async function publish(bucket, version, routes) {
  const entries = {};
  for (const [path, r] of Object.entries(routes)) {
    const bytes = new TextEncoder().encode(r.body ?? "");
    const hash = createHash("sha256").update(bytes).digest("hex");
    await bucket.put(`blobs/${hash}`, bytes);
    entries[path] = { blob: `blobs/${hash}`, content_type: r.type ?? "application/json", bytes: bytes.length, ...(r.status ? { status: r.status } : {}) };
  }
  const m = { format: 1, version, created_at: "", patina: "0.2.0", server_name: "Demo", projects: ["p1"], images: [IMAGE], image_uris: { [IMAGE]: "s3://open/slide.svs" }, catalog: ["camelyon16"], routes: entries };
  await bucket.put(`manifests/${version}.json`, JSON.stringify(m));
  await bucket.put("current.json", JSON.stringify({ format: 1, version, manifest: `manifests/${version}.json` }));
}

let env;
beforeEach(async () => {
  reset();
  const bucket = new Bucket();
  env = {
    SNAPSHOT: bucket,
    TILES: bucket,
    ASSETS: { fetch: async (req) => new Response(`asset ${new URL(req.url).pathname}`) },
    TILE_ORIGIN: "",
  };
  await publish(bucket, "v1", {
    "/api/v1/server": { body: JSON.stringify({ name: "Demo", read_only: true, anonymous: true }) },
    "/api/v1/projects": { body: JSON.stringify([{ id: "p1", name: "Showcase" }]) },
    [`${P}/slides`]: { body: "[]" },
    [`${P}/slides/s1`]: { body: JSON.stringify({ id: "s1" }) },
    [`${P}/slides/s1/detections`]: { status: 204 },
    [`${P}/slides/s2/detections`]: { body: "cells ".repeat(1000), type: "application/octet-stream" },
    [`${P}/slides/s1/thumbnail`]: { body: "PNG", type: "image/png" },
    "/api/v1/catalog": {
      body: JSON.stringify({
        query: "", count: 2, facets: {},
        datasets: [
          { id: "camelyon16", name: "CAMELYON16", description: "Lymph node sections, breast cancer metastases" },
          { id: "tcga-chol", name: "TCGA-CHOL", description: "Cholangiocarcinoma" },
        ],
      }),
    },
  });
});

const get = (path, init) => worker.fetch(new Request(`https://patina.example${path}`, init), env, ctx());

test("API paths answer from the snapshot", async () => {
  const r = await get("/api/v1/server");
  assert.equal(r.status, 200);
  assert.equal(r.headers.get("content-type"), "application/json");
  assert.equal(r.headers.get("cache-control"), "public, max-age=60");
  assert.deepEqual(await r.json(), { name: "Demo", read_only: true, anonymous: true });
  const thumb = await get(`${P}/slides/s1/thumbnail`);
  assert.equal(thumb.headers.get("content-type"), "image/png");
  assert.equal(await thumb.text(), "PNG");
  // A trailing slash and a query don't change the answer.
  assert.equal((await get("/api/v1/projects/?x=1")).status, 200);
});

test("a published 204 stays a 204", async () => {
  const r = await get(`${P}/slides/s1/detections`);
  assert.equal(r.status, 204);
  assert.equal(await r.text(), "");
});

test("large binary blobs are gzipped for browsers that take it", async () => {
  const want = "cells ".repeat(1000);
  const zipped = await get(`${P}/slides/s2/detections`, { headers: { "accept-encoding": "gzip, deflate, br" } });
  assert.equal(zipped.headers.get("content-encoding"), "gzip");
  // Its size once unpacked: the viewer says how far along it is.
  assert.equal(Number(zipped.headers.get("x-patina-bytes")), (await (await get(`${P}/slides/s2/detections`)).arrayBuffer()).byteLength);
  const back = await new Response(zipped.body.pipeThrough(new DecompressionStream("gzip"))).text();
  assert.equal(back, want);
  const plain = await get(`${P}/slides/s2/detections`);
  assert.equal(plain.headers.get("content-encoding"), null);
  assert.equal(await plain.text(), want);
});

test("a project published before findings has none", async () => {
  const r = await get(`${P}/findings`);
  assert.equal(r.status, 200);
  assert.deepEqual(await r.json(), { findings: [], can_add: false });
  assert.equal((await get("/api/v1/projects/nope/findings")).status, 404);
});

test("a published project has no workflows; others are not found", async () => {
  const r = await get(`${P}/workflows`);
  assert.equal(r.status, 200);
  assert.deepEqual(await r.json(), []);
  assert.equal((await get("/api/v1/projects/nope/workflows")).status, 404);
});

test("a published slide has no agent notes; other slides are not found", async () => {
  const r = await get(`${P}/slides/s1/notes`);
  assert.equal(r.status, 204);
  assert.equal(await r.text(), "");
  assert.deepEqual(await (await get(`${P}/slides/s1/notes/rev`)).json(), { rev: 0 });
  assert.equal((await get(`${P}/slides/nope/notes`)).status, 404);
});

test("unknown paths are 404 in the server's error shape", async () => {
  const r = await get(`${P}/slides/nope`);
  assert.equal(r.status, 404);
  assert.equal((await r.json()).error, "not_found");
});

test("ETags let a viewer skip unchanged answers", async () => {
  const r = await get("/api/v1/server");
  const etag = r.headers.get("etag");
  assert.match(etag, /^"[0-9a-f]{64}"$/);
  const again = await get("/api/v1/server", { headers: { "if-none-match": etag } });
  assert.equal(again.status, 304);
});

test("nothing can be changed", async () => {
  for (const method of ["POST", "PUT", "PATCH", "DELETE"]) {
    const r = await get(`${P}/slides/s1/annotations`, { method, body: "{}" });
    assert.equal(r.status, 405, method);
    assert.equal(r.headers.get("allow"), "GET, HEAD");
    assert.equal((await r.json()).error, "read_only");
  }
  const me = await get("/api/v1/me");
  assert.equal(me.status, 401);
});

test("catalog search runs over the published entries", async () => {
  const all = await (await get("/api/v1/catalog")).json();
  assert.equal(all.count, 2);
  const hits = await (await get("/api/v1/catalog?q=breast%20LYMPH")).json();
  assert.equal(hits.count, 1);
  assert.equal(hits.datasets[0].id, "camelyon16");
  assert.equal(hits.query, "breast LYMPH");
});

test("other paths are static assets", async () => {
  assert.equal(await (await get("/app/index.html")).text(), "asset /app/index.html");
  assert.equal(await (await get("/")).text(), "asset /");
});

test("a new publish takes over once current.json moves", async () => {
  await get("/api/v1/server");
  await publish(env.SNAPSHOT, "v2", { "/api/v1/server": { body: '{"name":"Renamed"}' } });
  // Within 30 s the old manifest still answers ...
  assert.equal((await (await get("/api/v1/server")).json()).name, "Demo");
  // ... and after it, the new one.
  reset();
  assert.equal((await (await get("/api/v1/server")).json()).name, "Renamed");
});

test("cached tiles are served; others come from the origin once", async () => {
  const path = `/api/v1/images/${IMAGE}/tiles/3/1/2`;
  assert.equal((await get(path)).status, 404);

  // As rclone uploads a rendered tile: no content type, so it is sniffed.
  await env.TILES.put(`tiles/${IMAGE}/3/1/2`, new Uint8Array([0xff, 0xd8]));
  const hit = await get(path);
  assert.equal(hit.status, 200);
  assert.equal(hit.headers.get("content-type"), "image/jpeg");
  assert.equal(hit.headers.get("cache-control"), "public, max-age=86400, immutable");
  assert.deepEqual(new Uint8Array(await hit.arrayBuffer()), new Uint8Array([0xff, 0xd8]));

  // A miss goes to the origin, with the channels, and is kept.
  env.TILE_ORIGIN = "https://origin.example/";
  const asked = [];
  const realFetch = globalThis.fetch;
  globalThis.fetch = async (url, init) => {
    asked.push(`${url} ${new Headers(init?.headers).get("x-patina-uri")}`);
    return new Response(new Uint8Array([1, 2, 3]), { headers: { "content-type": "image/png" } });
  };
  try {
    const c = ctx();
    const r = await worker.fetch(new Request(`https://patina.example${path}?c=0,3`), env, c);
    await c.done();
    assert.equal(r.status, 200);
    assert.equal(r.headers.get("content-type"), "image/png");
    assert.deepEqual(asked, [`https://origin.example${path}?c=0,3 s3://open/slide.svs`]);
    const kept = env.TILES.objects.get(`tiles/${IMAGE}/3/1/2.c0,3`);
    assert.equal(kept.httpMetadata.contentType, "image/png");
    // View tiles are asked for as such and kept apart from raw ones.
    const c2 = ctx();
    const v = await worker.fetch(new Request(`https://patina.example${path}?c=3&enc=view`), env, c2);
    await c2.done();
    assert.equal(v.status, 200);
    assert.equal(asked[1], `https://origin.example${path}?c=3&enc=view s3://open/slide.svs`);
    assert.ok(env.TILES.objects.get(`tiles/${IMAGE}/3/1/2.c3.view`));
    asked.pop();
    // Bad channel lists, unknown encodings and images not in the snapshot
    // never reach it.
    assert.equal((await get(`${path}?c=x`)).status, 400);
    assert.equal((await get(`${path}?c=3&enc=png`)).status, 400);
    assert.equal((await get(`/api/v1/images/ffffffffffffffffffff/tiles/0/0/0`)).status, 404);
    assert.equal(asked.length, 1);
  } finally {
    globalThis.fetch = realFetch;
  }
});

test("tiles not cached come from the image's own container", async () => {
  const path = `/api/v1/images/${IMAGE}/tiles/0/0/0`;
  const asked = [];
  env.TILE_SERVER = {
    getByName(name) {
      return {
        fetch: async (req) => {
          asked.push([name, req.url, req.headers.get("x-patina-uri")]);
          return new Response(new Uint8Array([0xff, 0xd8, 9]), { headers: { "content-type": "image/jpeg" } });
        },
      };
    },
  };
  const c = ctx();
  const r = await worker.fetch(new Request(`https://patina.example${path}`), env, c);
  await c.done();
  assert.equal(r.status, 200);
  assert.deepEqual(asked, [[IMAGE, `http://tiles${path}`, "s3://open/slide.svs"]]);
  // Kept, so the container is not asked again.
  assert.ok(env.TILES.objects.has(`tiles/${IMAGE}/0/0/0`));
  assert.equal((await get(path)).status, 200);
  assert.equal(asked.length, 1);
});

test("a lost connection to the tile server is tried once more", async () => {
  const path = `/api/v1/images/${IMAGE}/tiles/0/0/0`;
  let asked = 0;
  let down = 1;
  env.TILE_SERVER = {
    getByName: () => ({
      fetch: async () => {
        if (asked++ < down) throw new Error("Network connection lost.");
        return new Response(new Uint8Array([0xff, 0xd8, 9]), { headers: { "content-type": "image/jpeg" } });
      },
    }),
  };
  assert.equal((await get(path)).status, 200);
  assert.equal(asked, 2);
  env.TILES.objects.clear();
  asked = 0;
  down = 9;
  assert.equal((await get(path)).status, 500);
  assert.equal(asked, 2);
});

class Dataset {
  constructor() {
    this.points = [];
  }
  writeDataPoint(p) {
    this.points.push(p);
  }
}

const UA = { "user-agent": "Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) Safari/605.1" };
const post = (path, body, headers = UA) => get(path, { method: "POST", body: typeof body === "string" ? body : JSON.stringify(body), headers });

test("usage events are counted without naming the visitor", async () => {
  env.EVENTS = new Dataset();
  const r = await post("/api/v1/events", { event: "showcase_open", project: "p1", slide: "s1", where: "front", detail: "look", ip: "1.2.3.4" });
  assert.equal(r.status, 204);
  assert.deepEqual(env.EVENTS.points, [
    { indexes: ["showcase_open"], blobs: ["showcase_open", "p1", "s1", "front", "", "phone", "look"], doubles: [1] },
  ]);
  // The full viewer's "opened" note counts too.
  assert.equal((await post(`${P}/slides/s9/opened`, "")).status, 204);
  assert.deepEqual(env.EVENTS.points[1].blobs, ["viewer_open", "p1", "s9", "app", "", "phone", ""]);
});

test("odd, unknown, large or robot events are dropped, still with a 204", async () => {
  env.EVENTS = new Dataset();
  for (const body of ["not json", "null", { event: "steal" }, { event: "hero_zoom", pad: "x".repeat(5000) }]) {
    assert.equal((await post("/api/v1/events", body)).status, 204);
  }
  // A script's requests (`node` is check-live.mjs's) are nobody's visit.
  for (const ua of ["Googlebot/2.1", "node", ""]) {
    await post("/api/v1/events", { event: "hero_zoom" }, { "user-agent": ua });
    await post(`${P}/slides/s9/opened`, "", { "user-agent": ua });
  }
  assert.equal(env.EVENTS.points.length, 0);
  // Fields that aren't ids are blanked rather than stored.
  await post("/api/v1/events", { event: "deep_zoom", project: "<script>", slide: 7, where: "elsewhere", detail: "A B" });
  assert.deepEqual(env.EVENTS.points[0].blobs, ["deep_zoom", "", "", "", "", "phone", ""]);
  // Only POST: a GET is not found, other methods stay read-only.
  assert.equal((await get("/api/v1/events")).status, 404);
  assert.equal((await get("/api/v1/events", { method: "PUT", body: "{}" })).status, 405);
});

test("where people look is kept per area, with no country or device", async () => {
  env.EVENTS = new Dataset();
  const areas = [[2, 4, 1, 12, "0,3"], [0, 9, 9, 3, "<b>"], [13, 0, 0, 1, ""], [0, -1, 0, 1, ""], [0, 0, 0, 999, ""], [0, 0, 0, 0, ""], "x"];
  assert.equal((await post("/api/v1/events", { event: "look", project: "p1", slide: "s1", where: "app", areas })).status, 204);
  assert.deepEqual(env.EVENTS.points, [
    { indexes: ["look"], blobs: ["look", "p1", "s1", "app", "", "", "0,3"], doubles: [1, 2, 4, 1, 12] },
    { indexes: ["look"], blobs: ["look", "p1", "s1", "app", "", "", ""], doubles: [1, 0, 9, 9, 3] },
  ]);
  for (const bad of [{ slide: "s1", areas }, { project: "p1", slide: "s1" }]) await post("/api/v1/events", { event: "look", ...bad });
  assert.equal(env.EVENTS.points.length, 2);
  await post("/api/v1/events", { event: "look", project: "p", slide: "s", areas: Array(60).fill([0, 0, 0, 1]) });
  assert.equal(env.EVENTS.points.length, 42);
});

test("nothing is counted for a browser that asks not to be tracked, or is left out", async () => {
  env.EVENTS = new Dataset();
  for (const h of [{ dnt: "1" }, { "sec-gpc": "1" }, { "x-patina-not-counted": "1" }]) {
    const headers = { ...UA, ...h };
    await post("/api/v1/events", { event: "hero_zoom" }, headers);
    await post("/api/v1/events", { event: "look", project: "p", slide: "s", areas: [[0, 0, 0, 1]] }, headers);
    assert.equal((await post(`${P}/slides/s9/opened`, "", headers)).status, 204);
  }
  assert.deepEqual(env.EVENTS.points, []);
});

test("a site without the dataset counts nothing", async () => {
  assert.equal((await post("/api/v1/events", { event: "hero_zoom" })).status, 204);
  assert.equal((await post(`${P}/slides/s1/opened`, "")).status, 204);
});

test("full-resolution tiles are counted, with where they came from", async () => {
  env.EVENTS = new Dataset();
  await env.TILES.put(`tiles/${IMAGE}/0/0/0`, new Uint8Array([0xff, 0xd8]));
  await env.TILES.put(`tiles/${IMAGE}/3/0/0`, new Uint8Array([0xff, 0xd8]));
  assert.equal((await get(`/api/v1/images/${IMAGE}/tiles/0/0/0`, { headers: UA })).status, 200);
  assert.equal((await get(`/api/v1/images/${IMAGE}/tiles/3/0/0`, { headers: UA })).status, 200);
  assert.deepEqual(env.EVENTS.points.map((p) => p.blobs), [["full_res_tile", "", "", "", "", "phone", "stored"]]);
});

test("a real snapshot", { skip: !process.env.SNAPSHOT_DIR && "set SNAPSHOT_DIR to a publish-static folder" }, async () => {
  const dir = process.env.SNAPSHOT_DIR;
  const bucket = new Bucket();
  const walk = (d) => readdirSync(d).flatMap((f) => (statSync(join(d, f)).isDirectory() ? walk(join(d, f)) : [join(d, f)]));
  for (const f of walk(dir)) await bucket.put(relative(dir, f), readFileSync(f));
  env.SNAPSHOT = env.TILES = bucket;
  const current = JSON.parse(readFileSync(join(dir, "current.json"), "utf8"));
  const m = JSON.parse(readFileSync(join(dir, current.manifest), "utf8"));
  for (const [path, e] of Object.entries(m.routes)) {
    const r = await get(path);
    assert.equal(r.status, e.status ?? 200, path);
    if (r.status === 200) {
      const body = new Uint8Array(await r.arrayBuffer());
      assert.deepEqual(body, new Uint8Array(readFileSync(join(dir, e.blob))), path);
    }
  }
  // Rendered tiles, as rclone would upload them (no content type).
  // Multichannel images have a view tile per channel instead.
  for (const [image, set] of Object.entries(m.tiles ?? {})) {
    const level = set.levels[0];
    const multi = !existsSync(join(dir, `tiles/${image}/${level}/0/0`));
    const r = await get(`/api/v1/images/${image}/tiles/${level}/0/0${multi ? "?c=0&enc=view" : ""}`);
    assert.equal(r.status, 200, image);
    assert.equal(r.headers.get("content-type"), multi ? "application/x-patina-view" : "image/jpeg");
    const want = readFileSync(join(dir, `tiles/${image}/${level}/0/0${multi ? ".c0.view" : ""}`));
    assert.deepEqual(new Uint8Array(await r.arrayBuffer()), new Uint8Array(want));
  }
});

test("every answer carries the browser headers, files too", async () => {
  const { HEADERS } = await import("../src/worker.js");
  const env = { SNAPSHOT: new Bucket(), TILES: new Bucket(), ASSETS: { fetch: async () => fetch("data:text/html,hello") } };
  // What the Worker makes itself, and a file passed on with headers that can't be changed.
  for (const path of ["/api/v1/events", "/mcp", "/app/"]) {
    const res = await worker.fetch(new Request(`https://site.test${path}`, { method: path === "/api/v1/events" ? "POST" : "GET" }), env, ctx());
    for (const [name, value] of Object.entries(HEADERS)) assert.equal(res.headers.get(name), value, `${path}: ${name}`);
  }
  // An answer's own choice stays.
  const own = { ...env, ASSETS: { fetch: async () => new Response("x", { headers: { "x-frame-options": "SAMEORIGIN" } }) } };
  assert.equal((await worker.fetch(new Request("https://site.test/app/"), own, ctx())).headers.get("x-frame-options"), "SAMEORIGIN");
  // The files the Worker never sees get the same from public/_headers.
  const file = readFileSync(new URL("../public/_headers", import.meta.url), "utf8").toLowerCase();
  for (const [name, value] of Object.entries(HEADERS)) assert.ok(file.includes(`  ${name}: ${value.toLowerCase()}`), `_headers: ${name}`);
  // Browsers keep the viewer and the shell, whose files are named by content.
  for (const path of ["/app/patina-*", "/app/shell/assets/*"]) assert.match(file, new RegExp(`^${path.replaceAll("*", "\\*")}\n  cache-control: public, max-age=31536000, immutable$`, "m"));
});

test("a missing file is not remembered, whatever public/_headers says of its name", async () => {
  const kept = { "cache-control": "public, max-age=31536000, immutable" };
  const at = async (status) => (await worker.fetch(new Request("https://site.test/app/patina-0123456789abcdef_bg.wasm"), { ...env, ASSETS: { fetch: async () => new Response(status === 304 ? null : "x", { status, headers: kept }) } }, ctx())).headers.get("cache-control");
  assert.equal(await at(404), "no-store");
  assert.equal(await at(200), kept["cache-control"]);
  assert.equal(await at(304), kept["cache-control"]);
});

test("a tile is kept under one address, whatever else is added to it", async () => {
  const { tileAddress } = await import("../src/worker.js");
  const at = (rest) => tileAddress(new URL(`https://site.test/api/v1/images/${"a".repeat(20)}/tiles/0/1/2${rest}`));
  assert.equal(at("?x=1&y=2"), at(""));
  assert.equal(at("?enc=raw"), at(""));
  assert.equal(at("?zz=9&c=0,3&enc=view"), at("?c=0,3&enc=view"));
  assert.notEqual(at("?c=0,3"), at("?c=0,4"));
  assert.notEqual(at("?c=0&enc=view"), at("?c=0"));
});

test("searches and usage counts have a limit, and an error says nothing of the inside", async () => {
  const asked = [];
  const limit = { limit: async ({ key }) => (asked.push(key), { success: asked.length <= 2 }) };
  const rows = [];
  const bucket = new Bucket();
  const catalog = JSON.stringify({ datasets: [{ id: "one", title: "Kidney" }] });
  await bucket.put("blobs/catalog", catalog);
  await bucket.put("manifests/v.json", JSON.stringify({ version: "v", images: [], routes: { "/api/v1/catalog": { blob: "blobs/catalog", content_type: "application/json" } } }));
  await bucket.put("current.json", JSON.stringify({ format: 1, version: "v", manifest: "manifests/v.json" }));
  reset();
  const env = { SNAPSHOT: bucket, TILES: bucket, ASK_LIMIT: limit, EVENTS: { writeDataPoint: (p) => rows.push(p) } };
  const from = { "cf-connecting-ip": "203.0.113.7", "user-agent": "Mozilla/5.0 (X11; Linux x86_64) Firefox/140" };
  const search = (q) => worker.fetch(new Request(`https://site.test/api/v1/catalog?q=${q}`, { headers: from }), env, ctx());
  assert.equal((await search("k".repeat(201))).status, 400);
  assert.equal(asked.length, 0, "refused before it counts");
  assert.equal((await (await search("kidney")).json()).count, 1);
  const count = () => worker.fetch(new Request("https://site.test/api/v1/events", { method: "POST", headers: from, body: JSON.stringify({ event: "hero_open", where: "front", detail: "look" }) }), env, ctx());
  assert.equal((await count()).status, 204);
  assert.equal(rows.length, 1);
  // Over the limit: the page hears the same, and nothing is counted.
  assert.equal((await count()).status, 204);
  assert.equal(rows.length, 1);
  assert.equal((await search("kidney")).status, 429);
  assert.deepEqual([...new Set(asked)], ["203.0.113.7"]);

  // A bucket that fails: the visitor is not told how.
  reset();
  const broken = { get: async () => { throw new Error("R2 said: internal key blobs/secret-name"); } };
  const logged = [];
  const { error: was } = console;
  console.error = (m) => logged.push(String(m));
  try {
    const res = await worker.fetch(new Request("https://site.test/api/v1/projects"), { SNAPSHOT: broken, TILES: broken }, ctx());
    assert.equal(res.status, 500);
    assert.ok(!(await res.text()).includes("secret-name"));
    assert.ok(logged.some((m) => m.includes("secret-name")), "it is in the log");
  } finally {
    console.error = was;
    reset();
  }
});
