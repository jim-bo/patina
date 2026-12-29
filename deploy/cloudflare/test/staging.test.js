// A staging copy (src/staging.js, scripts/config.mjs --staging) reads the
// live site's bucket and must have no way to change anything of it.
import { test } from "node:test";
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { cpSync, existsSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import staging from "../src/staging.js";
import { reset } from "../src/worker.js";

const folder = fileURLToPath(new URL("..", import.meta.url));

/** The settings the workflow deploys with, made in a copy of the folder. */
const settings = (...args) => settingsFrom((site) => site, ...args);

/** The same, had wrangler.jsonc been as `edit` makes it. */
function settingsFrom(edit, ...args) {
  const dir = mkdtempSync(join(tmpdir(), "patina-staging-"));
  try {
    for (const f of ["package.json", "wrangler.jsonc", "scripts/config.mjs"]) cpSync(join(folder, f), join(dir, f), { recursive: true });
    writeFileSync(join(dir, "wrangler.jsonc"), edit(readFileSync(join(dir, "wrangler.jsonc"), "utf8")));
    execFileSync("node", [join(dir, "scripts/config.mjs"), ...args]);
    return JSON.parse(readFileSync(join(dir, "wrangler.generated.json"), "utf8"));
  } finally {
    rmSync(dir, { recursive: true });
  }
}

test("a copy is not the live Worker, and has none of its addresses, timers, counts or tile servers", () => {
  const live = settings();
  const copy = settings("--staging");
  assert.equal(live.name, "patina-view-only");
  assert.equal(copy.name, "patina-staging");
  for (const k of ["routes", "triggers", "r2_buckets", "durable_objects", "analytics_engine_datasets"]) assert.equal(copy[k], undefined, k);
  const p = copy.previews;
  assert.equal(p.analytics_engine_datasets, undefined);
  assert.deepEqual(p.durable_objects.bindings, [{ name: "LEDGER", class_name: "Ledger" }]);
  assert.deepEqual(copy.exports, { Ledger: live.exports.Ledger });
  const ids = (c) => c.ratelimits.map((r) => r.namespace_id);
  assert.equal(new Set([...ids(live), ...ids(p)]).size, 2 * ids(live).length);
});

test("a copy has every other binding the live Worker has", () => {
  const live = settings();
  const { previews } = settings("--staging");
  assert.deepEqual(previews.r2_buckets, live.r2_buckets);
  assert.deepEqual(previews.ratelimits.map((r) => r.name), live.ratelimits.map((r) => r.name));
  assert.deepEqual(Object.keys(previews.vars), Object.keys(live.vars));
});

test("a copy has the accounts of a server for staging, never the live site's", () => {
  const live = (site) => site.replace(/("ACCOUNTS_ORIGIN": )"[^"]*"/, '$1"https://live.example"');
  assert.equal(settingsFrom(live).vars.ACCOUNTS_ORIGIN, "https://live.example");
  const origin = (...args) => settingsFrom(live, "--staging", ...args).previews.vars.ACCOUNTS_ORIGIN;
  assert.equal(origin(), "");
  assert.equal(origin("--accounts", ""), "");
  assert.equal(origin("--accounts", "https://staging.example"), "https://staging.example");
});

test("a copy shows a tile the live site makes, and stores nothing", async () => {
  reset();
  const IMAGE = "0123456789abcdef0123";
  const objects = {
    "current.json": { format: 1, version: "v1", manifest: "manifests/v1.json" },
    "manifests/v1.json": { format: 1, version: "v1", images: [IMAGE], image_uris: { [IMAGE]: "s3://open/slide.svs" }, projects: [], routes: {} },
  };
  const wrote = [];
  const bucket = {
    get: async (key) => (objects[key] ? { text: async () => JSON.stringify(objects[key]) } : null),
    list: async () => ({ objects: [], truncated: false }),
    put: async (key) => wrote.push(key),
    delete: async (key) => wrote.push(key),
  };
  const waits = [];
  const asked = [];
  const real = globalThis.fetch;
  globalThis.fetch = async (url, init) => {
    asked.push([url, init.headers.dnt]);
    return new Response(new Uint8Array([0xff, 0xd8]), { headers: { "content-type": "image/jpeg" } });
  };
  try {
    const path = `/api/v1/images/${IMAGE}/tiles/0/1/2`;
    const env = { SNAPSHOT: bucket, TILES: bucket, TILE_ORIGIN: "https://patina.bio" };
    const r = await staging.fetch(new Request(`https://copy.example${path}`), env, { waitUntil: (p) => waits.push(p) });
    assert.equal(r.status, 200);
    await Promise.all(waits);
    // Not counted there as a visitor's.
    assert.deepEqual(asked, [[`https://patina.bio${path}`, "1"]]);
    assert.deepEqual(wrote, []);
  } finally {
    globalThis.fetch = real;
  }
});

test("on a domain of its own the live site has no second address", () => {
  {
    const out = join(folder, "wrangler.generated.json");
    const had = existsSync(out) ? readFileSync(out, "utf8") : null;
    try {
      execFileSync(process.execPath, [join(folder, "scripts/config.mjs"), "--bucket", "b", "--domain", "a.example,b.example"], { stdio: "ignore" });
      const made = JSON.parse(readFileSync(out, "utf8"));
      assert.equal(made.workers_dev, false);
      assert.deepEqual(made.routes.map((r) => r.pattern), ["a.example", "b.example"]);
      assert.ok(made.ratelimits.some((r) => r.name === "ASK_LIMIT"));
    } finally {
      if (had === null) rmSync(out, { force: true });
      else writeFileSync(out, had);
    }
  }
});

test("no workflow picks an empty text with `&& '' ||`, which always gives the other one", () => {
  // In a workflow expression '' counts as false, so `a && '' || 'b'` is 'b'
  // whatever `a` is: a ticked box would be read as unticked.
  const workflows = join(folder, "..", "..", ".github", "workflows");
  for (const name of readdirSync(workflows)) {
    const text = readFileSync(join(workflows, name), "utf8");
    assert.doesNotMatch(text, /&&\s*(''|"")\s*\|\|/, name);
  }
});
