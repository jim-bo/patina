// Signing in on the site: what goes to the accounts server, and what stays
// here (src/accounts.js). The server is a stand-in that notes what it is
// asked.

import { test, beforeEach, afterEach } from "node:test";
import assert from "node:assert/strict";
import worker, { reset } from "../src/worker.js";
import { MAX_POINTS, keepable } from "../src/outlines.js";

const SECRET = "0123456789abcdef0123456789abcdef";
const COOKIE = "__Host-patina_session=token";
const PUBLISHED = {
  "/api/v1/server": { name: "Patina", read_only: true, anonymous: true },
  "/api/v1/projects": [{ id: "p1", name: "Showcase" }],
  "/api/v1/projects/p1": { id: "p1", name: "Showcase" },
};

const [SLIDE, OTHER] = ["ab" + "0".repeat(18), "ab" + "1".repeat(18)];
const dataset = (id) => ({ id, title: id.toUpperCase(), licence: "CC0-1.0", citation: "Someone 2020", pages: 1 });
const LISTS = {
  "/catalog-data/datasets.json": { datasets: [dataset("one"), dataset("two")] },
  "/catalog-data/images/ab.json": { [SLIDE]: ["one", 0, "s3://open/a.svs"], [OTHER]: ["two", 0, "s3://open/b.svs"] },
  "/catalog-data/one/0.json": [{ image: SLIDE, name: "A", case: "C1", fields: { Stain: "H&E" } }],
  "/catalog-data/one/scans.json": { C1: [["1".repeat(8) + "-1111-4111-8111-" + "1".repeat(12), "CT", "CHEST", "chest", 90], ["2".repeat(8) + "-1111-4111-8111-" + "1".repeat(12), "MR", "T2", "pelvis", 20, "idc-2"]] },
  "/catalog-data/two/0.json": [{ image: OTHER, name: "B", case: "", fields: {} }],
};

let env, asked, answer;
const realFetch = globalThis.fetch;

beforeEach(() => {
  reset();
  const files = {
    "current.json": { format: 1, version: "v1", manifest: "m.json" },
    "m.json": { format: 1, version: "v1", projects: ["p1"], images: [], routes: Object.fromEntries(Object.keys(PUBLISHED).map((p) => [p, { blob: `blobs${p}`, content_type: "application/json" }])) },
    ...Object.fromEntries(Object.entries(PUBLISHED).map(([p, body]) => [`blobs${p}`, body])),
  };
  const bucket = {
    get: async (key) => (key in files ? { body: new Blob([JSON.stringify(files[key])]).stream(), text: async () => JSON.stringify(files[key]) } : null),
  };
  env = {
    SNAPSHOT: bucket,
    TILES: bucket,
    ASSETS: {
      fetch: async (r) => {
        const { pathname } = new URL(r.url);
        return pathname in LISTS ? Response.json(LISTS[pathname]) : new Response(`asset ${pathname}`);
      },
    },
    ACCOUNTS_ORIGIN: "https://accounts.example.run.app",
    ACCOUNTS_SECRET: SECRET,
  };
  asked = [];
  answer = () => Response.json({ from: "server" });
  globalThis.fetch = async (url, init) => {
    asked.push({ url: String(url), ...init, headers: new Headers(init.headers) });
    return answer(new URL(url), init);
  };
});
afterEach(() => (globalThis.fetch = realFetch));

const ask = (path, { cookie, ...init } = {}) =>
  worker.fetch(
    new Request(`https://patina.bio${path}`, { ...init, headers: { "cf-connecting-ip": "203.0.113.7", ...(cookie ? { cookie } : {}), ...init.headers } }),
    env,
    { waitUntil() {} },
  );
const paths = () => asked.map((a) => new URL(a.url).pathname);

test("without the settings nobody signs in and nothing is sent on", async () => {
  for (const off of ["ACCOUNTS_ORIGIN", "ACCOUNTS_SECRET"]) {
    const kept = env[off];
    env[off] = "";
    assert.deepEqual(await (await ask("/api/v1/server", { cookie: COOKIE })).json(), PUBLISHED["/api/v1/server"]);
    assert.equal((await ask("/api/v1/me", { cookie: COOKIE })).status, 401);
    assert.equal((await ask("/api/v1/projects", { cookie: COOKIE, method: "POST", body: "{}" })).status, 405);
    assert.equal(await (await ask("/theme/patina.css")).text(), "asset /theme/patina.css");
    env[off] = kept;
  }
  assert.deepEqual(asked, []);
});

test("a visitor who has not signed in never reaches the server", async () => {
  assert.equal((await ask("/api/v1/me")).status, 401);
  assert.equal((await (await ask("/api/v1/projects")).json()).length, 1);
  assert.equal((await ask("/api/v1/projects/p1")).status, 200);
  assert.equal((await ask("/api/v1/projects/mine")).status, 404);
  assert.equal((await ask("/api/v1/projects", { method: "POST", body: "{}" })).status, 405);
  const server = await (await ask("/api/v1/server")).json();
  assert.equal(server.anonymous, true);
  assert.equal(server.sign_in_url, "/api/v1/auth/oidc/auth0/authorize?client=web");
  assert.deepEqual(asked, []);
});

test("signing in is sent on, and its redirects and cookies come back", async () => {
  answer = () => {
    const headers = new Headers({ location: "https://login.example/authorize" });
    headers.append("set-cookie", "a=1");
    headers.append("set-cookie", "b=2");
    return new Response(null, { status: 303, headers });
  };
  const r = await ask("/api/v1/auth/oidc/auth0/authorize?client=web&next=%2Fapp%2F");
  assert.equal(r.status, 303);
  assert.equal(r.headers.get("location"), "https://login.example/authorize");
  assert.deepEqual(r.headers.getSetCookie(), ["a=1", "b=2"]);
  assert.equal(r.headers.get("cache-control"), "no-store");
  assert.equal(asked[0].url, "https://accounts.example.run.app/api/v1/auth/oidc/auth0/authorize?client=web&next=%2Fapp%2F");
  assert.equal(asked[0].redirect, "manual");
});

test("the site vouches for the visitor, whatever they claim", async () => {
  await ask("/api/v1/me", { cookie: COOKIE, headers: { "x-patina-proxy-secret": "guess", "x-patina-visitor": "198.51.100.1" } });
  assert.equal(asked[0].headers.get("x-patina-proxy-secret"), SECRET);
  assert.equal(asked[0].headers.get("x-patina-visitor"), "203.0.113.7");
  assert.equal(asked[0].headers.get("cookie"), COOKIE);
});

test("someone signed in has their own projects, then the published ones", async () => {
  answer = () => Response.json([{ id: "mine", name: "My study" }]);
  const list = await (await ask("/api/v1/projects", { cookie: COOKIE })).json();
  assert.deepEqual(list.map((p) => [p.id, p.mine]), [["mine", true], ["p1", undefined]]);
});

test("their own projects are the server's, the site's own are not", async () => {
  const init = { cookie: COOKIE, method: "PUT", body: '{"a":1}', headers: { "x-patina-csrf": "1" } };
  assert.equal((await ask("/api/v1/projects/mine/slides/s/annotations", init)).status, 200);
  assert.equal(new TextDecoder().decode(asked[0].body), '{"a":1}');
  assert.equal(asked[0].method, "PUT");
  assert.equal(asked[0].headers.get("x-patina-csrf"), "1");
  asked = [];
  assert.equal((await ask("/api/v1/projects/p1", { cookie: COOKIE })).status, 200);
  assert.equal((await ask("/api/v1/projects/p1/slides/s/annotations", init)).status, 405);
  assert.equal((await ask("/api/v1/projects/catalog.camelyon16.0/slides/s/annotations", init)).status, 405);
  assert.equal((await ask("/api/v1/projects/p1/slides/s1/opened", { cookie: COOKIE, method: "POST" })).status, 204);
  assert.deepEqual(asked, []);
});

test("finding cells in one's own project is the server's to allow", async () => {
  const init = { cookie: COOKIE, headers: { "x-patina-csrf": "1" } };
  for (const [method, path] of [
    ["GET", "/api/v1/analysis/detectors"],
    ["POST", "/api/v1/projects/mine/slides/s/analysis"],
    ["POST", "/api/v1/projects/mine/slides/s/analysis/estimate"],
    ["GET", "/api/v1/jobs/j1-ab"],
    ["POST", "/api/v1/jobs/j1-ab/cancel"],
    ["PUT", "/api/v1/projects/mine/slides/s/detections"],
    ["DELETE", "/api/v1/projects/mine/slides/s/detections"],
  ]) {
    asked = [];
    assert.equal((await ask(path, { ...init, method })).status, 200, path);
    assert.deepEqual(paths(), [path]);
  }
  // More than Google Cloud takes is refused in words.
  asked = [];
  const many = await ask("/api/v1/projects/mine/slides/s/detections", { ...init, method: "PUT", body: new Uint8Array(32_000_001) });
  assert.equal(many.status, 413);
  assert.match((await many.json()).message, /too many cells/);
  assert.deepEqual(asked, []);
  // Not on the site's own slides, not everyone's runs, and not without a
  // session.
  asked = [];
  assert.equal((await ask("/api/v1/projects/p1/slides/s/analysis", { ...init, method: "POST" })).status, 405);
  assert.equal((await ask("/api/v1/projects/p1/slides/s/analysis/estimate", { ...init, method: "POST" })).status, 405);
  assert.equal((await ask("/api/v1/projects/p1/slides/s/detections", { ...init, method: "PUT" })).status, 405);
  await ask("/api/v1/jobs", init);
  await ask("/api/v1/worker/jobs/j1-ab/detections", { ...init, method: "POST" });
  await ask("/api/v1/analysis/models/download", { ...init, method: "POST" });
  await ask("/api/v1/jobs/j1-ab");
  await ask("/api/v1/analysis/detectors");
  assert.deepEqual(asked, []);
});

test("nothing else of the server can be reached", async () => {
  for (const [path, method] of [
    ["/mcp", "POST"],
    ["/api/v1/users", "GET"],
    ["/api/v1/audit", "GET"],
    ["/api/v1/files", "GET"],
    ["/api/v1/auth/login", "POST"],
    ["/api/v1/auth/session", "POST"],
    ["/api/v1/auth/guest", "POST"],
    ["/api/v1/auth/device", "POST"],
    ["/api/v1/viewers/connect", "GET"],
    ["/api/v1/projects/mine/slides/s/notes/changes", "GET"],
    ["/api/v1/projects/../users", "GET"],
    ["/api/v1/projects/%2e%2e/users", "GET"],
    ["/api/v1/projects/..%2fusers", "GET"],
  ]) {
    await ask(path, { cookie: COOKIE, method });
    assert.ok(!paths().some((p) => !p.startsWith("/api/v1/projects/")), `${path} went to ${paths()}`);
  }
  assert.ok(!paths().some((p) => p.endsWith("/changes")));
});

test("signed in, /server is the server's own answer", async () => {
  answer = (url) => Response.json(url.pathname.endsWith("/me") ? { user: { login: "a" } } : { name: "Patina", anonymous: false });
  const r = await ask("/api/v1/server", { cookie: COOKIE });
  assert.deepEqual(await r.json(), { name: "Patina", anonymous: false, public_site: true });
});

test("a session that is over leaves a visitor, and its cookie goes", async () => {
  answer = () => Response.json({ error: "unauthorized" }, { status: 401 });
  const r = await ask("/api/v1/server", { cookie: COOKIE });
  assert.equal((await r.json()).anonymous, true);
  assert.match(r.headers.get("set-cookie"), /^__Host-patina_session=; Path=\/; Max-Age=0; .*Secure/);
  const list = await (await ask("/api/v1/projects", { cookie: COOKIE })).json();
  assert.deepEqual(list.map((p) => p.id), ["p1"]);
});

test("with the server down the site still shows everything else", async () => {
  answer = () => {
    throw new TypeError("unreachable");
  };
  const r = await ask("/api/v1/server", { cookie: COOKIE });
  assert.equal((await r.json()).anonymous, true);
  assert.equal(r.headers.get("set-cookie"), null, "the session may still be good");
  assert.equal((await ask("/api/v1/projects/p1", { cookie: COOKIE })).status, 200);
  assert.equal((await (await ask("/api/v1/projects", { cookie: COOKIE })).json()).length, 1);
  const mine = await ask("/api/v1/projects/mine", { cookie: COOKIE });
  assert.equal(mine.status, 503);
  assert.match((await mine.json()).message, /can't be reached/);
});

test("requests to the server are limited per visitor", async () => {
  const keys = [];
  env.ACCOUNTS_LIMIT = { limit: async ({ key }) => (keys.push(key), { success: false }) };
  const r = await ask("/api/v1/me", { cookie: COOKIE });
  assert.equal(r.status, 429);
  assert.deepEqual(keys, ["203.0.113.7"]);
  assert.deepEqual(asked, []);
});

test("a catalog slide is added by its image id, with who to credit", async () => {
  const add = (images) => ask("/api/v1/projects/mine/slides/from-catalog", { cookie: COOKIE, method: "POST", body: JSON.stringify({ images }), headers: { "content-length": "9" } });
  assert.equal((await add([SLIDE])).status, 200);
  assert.deepEqual(paths(), ["/api/v1/projects/mine/slides/register"]);
  // The length of what the page sent would cut the new body short.
  assert.equal(asked[0].headers.get("content-length"), null);
  assert.deepEqual(JSON.parse(asked[0].body), {
    slides: [{ path: "s3://open/a.svs", name: "A", case: "C1", metadata: { Stain: "H&E", Dataset: "ONE", Licence: "CC0-1.0", Source: "Someone 2020" } }],
    source: "catalog:one",
  });
  asked = [];
  for (const [images, status] of [
    [["ff".repeat(10)], 404],
    [[SLIDE, OTHER], 400],
    [[], 400],
    [["s3://open/a.svs"], 400],
    [Array(21).fill(SLIDE), 400],
    [undefined, 400],
  ]) {
    assert.equal((await add(images)).status, status, JSON.stringify(images));
  }
  // A Xenium or Visium HD run is not one file that the accounts server can read.
  const list = LISTS[`/catalog-data/images/${SLIDE.slice(0, 2)}.json`];
  const was = list[SLIDE];
  for (const uri of [
    "https://x/run.zip#{cells.parquet}",
    "https://x/Visium_HD_{tissue_image.btf=tissue_image.btf,outs/segmented_outputs/cell_segmentations.geojson=segmented_outputs.tar.gz#segmented_outputs/cell_segmentations.geojson}",
  ]) {
    list[SLIDE] = [was[0], was[1], uri];
    reset();
    const run = await add([SLIDE]);
    assert.equal(run.status, 400);
    assert.match((await run.json()).message, /Xenium and Visium HD/);
  }
  list[SLIDE] = was;
  assert.deepEqual(asked, []);
});

test("a project takes the scans this site offers, and no others, and lets them go", async () => {
  const [ct, mr] = LISTS["/catalog-data/one/scans.json"].C1.map(([series]) => series);
  const other = "3".repeat(8) + "-1111-4111-8111-" + "1".repeat(12);
  let kept = [];
  answer = (url, init) => {
    if (init.method === "GET") return Response.json(kept);
    kept = init.method === "PUT" ? [JSON.parse(init.body)] : [];
    return init.method === "PUT" ? Response.json(kept[0]) : new Response(null, { status: 204 });
  };
  const change = (what, body) => ask(`/api/v1/projects/mine/scans/${what}`, { cookie: COOKIE, method: "POST", body: JSON.stringify(body) });
  const keys = () => kept.flatMap((s) => s.scans.map((x) => x.key));

  assert.deepEqual(await (await change("from-catalog", { dataset: "one", scans: [ct, ct] })).json(), { changed: 1, scans: 1 });
  assert.deepEqual(kept, [{ catalog: "one", title: "ONE", licence: "CC0-1.0", citation: "Someone 2020", scans: [{ key: `idc:${ct}`, case: "C1", name: "CHEST", modality: "CT", images: 90 }] }]);
  // Beside what is there; again changes nothing.
  await change("from-catalog", { dataset: "one", scans: [mr] });
  assert.deepEqual(keys(), [`idc:${ct}`, `idc-2:${mr}`]);
  asked = [];
  assert.equal((await (await change("from-catalog", { dataset: "one", scans: [ct] })).json()).changed, 0);
  assert.deepEqual(asked.map((a) => a.method), ["GET"]);

  for (const [body, status] of [
    [{ dataset: "one", scans: [ct, other] }, 404],
    [{ dataset: "two", scans: [ct] }, 404],
    [{ dataset: "../one", scans: [ct] }, 404],
    [{ dataset: "one", scans: [] }, 400],
    [{ dataset: "one", scans: ["idc:x"] }, 400],
    [{ scans: [ct] }, 400],
  ]) assert.equal((await change("from-catalog", body)).status, status, JSON.stringify(body));
  assert.equal(keys().length, 2);
  // Nor by the server's own way, which takes any public series.
  asked = [];
  assert.equal((await ask("/api/v1/projects/mine/scans/one", { cookie: COOKIE, method: "PUT", body: "{}" })).status, 403);
  assert.deepEqual(asked, []);

  await change("remove", { dataset: "one", scans: [ct] });
  assert.deepEqual(keys(), [`idc-2:${mr}`]);
  await change("remove", { dataset: "one", scans: [mr] });
  assert.deepEqual(kept, []);
});

const XML = `<ASAP_Annotations><Annotations>${[0, 1].map((n) => `<Annotation Name="Annotation ${n}" Type="Polygon" PartOfGroup="Tumor"><Coordinates>${[[0, 0], [9, 0], [9, 9]].map(([x, y], i) => `<Coordinate Order="${i}" X="${x + n}" Y="${y}" />`).join("")}</Coordinates></Annotation>`).join("")}</Annotations></ASAP_Annotations>`;
const OUTLINES = "https://b.s3.amazonaws.com/a.xml";

test("the outlines published with a slide come along, once, beside what is there", async (t) => {
  LISTS["/catalog-data/one/outlines.json"] = { prefix: "catalog-one-l", classes: {}, properties: { isLocked: true, patina: { author: "Someone", description: "d" } } };
  LISTS["/catalog-data/one/0.json"][0].outlines = OUTLINES;
  t.after(() => {
    delete LISTS["/catalog-data/one/outlines.json"];
    delete LISTS["/catalog-data/one/0.json"][0].outlines;
  });
  const mine = { type: "Feature", id: "mine", geometry: { type: "Point", coordinates: [1, 1] }, properties: {} };
  let kept, xml, clash;
  answer = (url, init) => {
    if (String(url) === OUTLINES) return xml();
    if (url.pathname.endsWith("/register")) return Response.json({ slides: [{ path: "s3://open/a.svs", id: "7", name: "A", existing: false }], added: 1 });
    assert.equal(url.pathname, "/api/v1/projects/mine/slides/7/annotations");
    if (init.method === "GET") return Response.json(kept);
    const sent = JSON.parse(init.body);
    if (clash-- > 0) {
      kept = { ...kept, revision: kept.revision + 1 };
      return problem409();
    }
    assert.equal(sent.base_revision, kept.revision);
    kept = { revision: kept.revision + 1, features: sent.features };
    return Response.json({ revision: kept.revision });
  };
  const problem409 = () => Response.json({ error: "conflict" }, { status: 409 });
  const add = async () => (await (await ask("/api/v1/projects/mine/slides/from-catalog", { cookie: COOKIE, method: "POST", body: JSON.stringify({ images: [SLIDE] }) })).json()).slides[0];
  const ids = () => kept.features.features.map((f) => f.id);

  // Someone else saves in between, once.
  [kept, xml, clash] = [{ revision: 3, features: { type: "FeatureCollection", features: [mine] } }, () => new Response(XML), 1];
  assert.equal((await add()).outlines_missing, undefined);
  assert.deepEqual(ids(), ["mine", "catalog-one-l-0", "catalog-one-l-1"]);
  assert.equal(kept.features.features[1].properties.isLocked, true);

  // Again: nothing is written. One deleted since comes back; the rest stay.
  asked = [];
  await add();
  assert.ok(!asked.some((a) => a.method === "PUT"));
  kept.features.features.splice(1, 1);
  await add();
  assert.deepEqual(ids(), ["mine", "catalog-one-l-1", "catalog-one-l-0"]);

  // They can't be read, or saved: the slide is added all the same.
  xml = () => new Response("away", { status: 503 });
  assert.deepEqual(await add(), { path: "s3://open/a.svs", id: "7", name: "A", existing: false, outlines_missing: true });
  [kept, xml, clash] = [{ revision: 0, features: { type: "FeatureCollection", features: [] } }, () => new Response(XML), 5];
  assert.equal((await add()).outlines_missing, true);
});

test("an outline of more points than the server takes is thinned, and says so", () => {
  const ring = Array.from({ length: 20001 }, (_, i) => [Math.round(9000 * Math.cos((i % 20000) * Math.PI / 10000)), Math.round(9000 * Math.sin((i % 20000) * Math.PI / 10000))]);
  const feature = (coordinates) => ({ type: "Feature", id: "a", geometry: { type: "Polygon", coordinates: [coordinates] }, properties: { patina: { author: "x", description: "d" } } });
  const few = feature(ring.slice(0, 100));
  assert.equal(keepable(few), few);
  const { geometry, properties } = keepable(feature(ring));
  const out = geometry.coordinates[0];
  assert.ok(out.length <= MAX_POINTS && out.length > 100, String(out.length));
  assert.deepEqual([out[0], out.at(-1)], [ring[0], ring.at(-1)]);
  const [, off] = properties.patina.description.match(/^d, thinned to within ([\d.]+) pixels$/);
  // Still the circle, but for rounding.
  assert.ok(out.every(([x, y]) => Math.abs(Math.hypot(x, y) - 9000) <= 1));
  assert.ok(Number(off) <= 1, off);
});

test("a slide can't be added by its address, nor work started", async () => {
  for (const [method, rest] of [
    ["POST", "/slides"],
    ["POST", "/slides/register"],
    ["POST", "/relink"],
    ["POST", "/catalog/one/load"],
    ["POST", "/dicomweb/idc"],
    ["POST", "/dicomweb/studies"],
    ["PUT", "/phi"],
    ["POST", "/phi/check"],
    ["POST", "/steps"],
    ["POST", "/workflows"],
    ["GET", "/slides/s/tiles/0/0/0"],
  ]) {
    const r = await ask(`/api/v1/projects/mine${rest}`, { cookie: COOKIE, method });
    assert.equal(r.status, 403, `${method} ${rest}`);
  }
  assert.deepEqual(asked, []);
  for (const [method, rest] of [
    ["DELETE", ""],
    ["GET", "/slides"],
    ["POST", "/slides/query"],
    ["POST", "/slides/remove"],
    ["PUT", "/slides/s/annotations"],
    ["POST", "/slides/s/notes"],
    ["POST", "/slides/s/opened"],
    ["POST", "/tags/apply"],
    ["GET", "/trash"],
    ["POST", "/trash/7/restore"],
  ]) {
    assert.equal((await ask(`/api/v1/projects/mine${rest}`, { cookie: COOKIE, method })).status, 200, `${method} ${rest}`);
  }
});

test("a published project's slides can be asked for as a server's are", async () => {
  const slides = await ask("/api/v1/projects/catalog.one.0/slides/query", { cookie: COOKIE, method: "POST", body: "{}" });
  assert.deepEqual((await slides.json()).map((s) => s.name), ["A"]);
  assert.equal((await ask("/api/v1/projects/catalog.one.0/slides", { cookie: COOKIE, method: "POST", body: "{}" })).status, 405);
  assert.deepEqual(asked, []);
});

test("a server that does not answer is given up on, but a long download is not cut off", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const real = AbortSignal.timeout;
  AbortSignal.timeout = (ms) => {
    const c = new AbortController();
    setTimeout(() => c.abort(), ms);
    return c.signal;
  };
  try {
    const path = "/api/v1/projects/mine/slides/s/detections";
    assert.equal((await ask(path, { cookie: COOKIE })).status, 200);
    t.mock.timers.tick(10 * 60_000);
    assert.equal(asked[0].signal.aborted, false, "cut off while it is being read");

    answer = (_, { signal }) =>
      new Promise((_, no) => {
        signal.addEventListener("abort", () => no(signal.reason));
        setImmediate(() => t.mock.timers.tick(60_000));
      });
    assert.ok((await ask(path, { cookie: COOKIE })).status >= 500);
  } finally {
    AbortSignal.timeout = real;
  }
});
