// The tile server's Durable Object against a pretend container.

import { test } from "node:test";
import assert from "node:assert/strict";
import { registerHooks } from "node:module";
import { fingerprint } from "../scripts/tiles.mjs";

// `cloudflare:workers` exists only on Cloudflare.
registerHooks({
  resolve: (name, context, next) =>
    name === "cloudflare:workers"
      ? {
          url: "data:text/javascript,export class DurableObject { constructor(ctx, env) { this.ctx = ctx; this.env = env; } }",
          shortCircuit: true,
        }
      : next(name, context),
});
const { TileServer } = await import("../tiles/container.js");

/** A container; `answers()` says whether it answers now. */
function container({ running, answers }) {
  const c = {
    running,
    images: { base: "image" },
    log: [],
    start() {
      assert.ok(!c.running, "started while running");
      c.running = true;
      c.log.push("start");
    },
    async destroy() {
      c.running = false;
      c.log.push("destroy");
    },
    setInactivityTimeout() {},
    getTcpPort: () => ({
      async fetch(r) {
        const url = typeof r === "string" ? r : r.url;
        if (!answers(c, url)) throw new Error("Network connection lost.");
        return new Response(url.endsWith("/health") ? "ok" : "tile");
      },
    }),
  };
  return c;
}

const tile = () => new Request("http://tiles/api/v1/images/x/tiles/0/0/0");

test("a sleeping container is started once for requests that arrive together", async () => {
  const c = container({ running: false, answers: (c) => c.running });
  const s = new TileServer({ container: c }, {});
  const all = await Promise.all([s.fetch(tile()), s.fetch(tile()), s.fetch(tile())]);
  assert.deepEqual(await Promise.all(all.map((r) => r.text())), ["tile", "tile", "tile"]);
  assert.deepEqual(c.log, ["start"]);
});

test("a container that is running but never answers is restarted", async (t) => {
  // Time runs 100 times as fast.
  const real = globalThis.setTimeout;
  const t0 = Date.now();
  const now = Date.now;
  t.mock.method(Date, "now", () => t0 + (now() - t0) * 100);
  t.mock.method(globalThis, "setTimeout", (f, ms, ...a) => real(f, ms / 100, ...a));
  t.mock.method(console, "warn", () => {});
  const c = container({ running: true, answers: (c) => c.log.includes("start") });
  const s = new TileServer({ container: c }, {});
  assert.equal(await (await s.fetch(tile())).text(), "tile");
  assert.deepEqual(c.log, ["destroy", "start"]);
});

test("a connection lost on the way is tried once more", async (t) => {
  t.mock.method(console, "warn", () => {});
  let lost = 1;
  const c = container({ running: true, answers: (_, url) => url.endsWith("/health") || lost-- <= 0 });
  const s = new TileServer({ container: c }, {});
  assert.equal(await (await s.fetch(tile())).text(), "tile");
  assert.deepEqual(c.log, []);
});

test("the tile server's fingerprint follows its image and its files", () => {
  const files = { "a.js": "1", "b.js": "2" };
  const one = fingerprint("sha256:x", files);
  assert.equal(fingerprint("sha256:x", { "b.js": "2", "a.js": "1" }), one);
  assert.notEqual(fingerprint("sha256:y", files), one);
  assert.notEqual(fingerprint("sha256:x", { ...files, "a.js": "3" }), one);
});
