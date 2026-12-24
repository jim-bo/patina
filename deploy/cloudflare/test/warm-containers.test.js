// Preparing the catalog on Cloudflare Containers: the run, the Worker and the
// program in the container, with a stand-in for each neighbour.
import { test } from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { mkdirSync, mkdtempSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { registerHooks } from "node:module";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { check, cost, run, toMake } from "../scripts/warm-containers.mjs";

registerHooks({
  resolve: (name, context, next) =>
    name === "cloudflare:workers"
      ? { url: "data:text/javascript,export class DurableObject { constructor(ctx, env) { this.ctx = ctx; this.env = env; } }", shortCircuit: true }
      : next(name, context),
});
// Cloudflare's: a stream that must be as long as it says.
globalThis.FixedLengthStream ??= class extends TransformStream {
  constructor(size) {
    let n = 0;
    super({ transform: (b, c) => ((n += b.byteLength), c.enqueue(b)), flush: () => { if (n !== size) throw new TypeError("wrong length"); } });
  }
};
const { default: worker, Machine } = await import("../warm-containers/index.js");

const id = (n) => String(n).padStart(20, "0");
const slide = (n) => ({ image: id(n), uri: `s3://b/${id(n)}`, key: `packs/overview/1/${id(n)}.pack` });
const TOKEN = "t".repeat(64);

/** A bucket as Workers see it. */
function bucket() {
  const objects = new Map();
  return {
    objects,
    async put(key, stream) {
      const b = Buffer.from(await new Response(stream).arrayBuffer());
      objects.set(key, b);
      return { size: b.length };
    },
  };
}

/** The Worker with its machines, whose containers are at `ports[n]`. */
function site(ports, packs, env = {}) {
  const machines = new Map();
  const log = [];
  Object.assign(env, {
    TOKEN,
    INSTANCE: "standard-4",
    PACKS: packs,
    MACHINE: {
      idFromName: (n) => n,
      get: (n) => {
        if (!machines.has(n)) {
          const container = {
            running: false,
            images: { base: "image" },
            start: () => ((container.running = true), log.push(`start ${n}`)),
            destroy: async () => ((container.running = false), log.push(`stop ${n}`)),
            setInactivityTimeout() {},
            getTcpPort: () => ({ fetch: (url, init) => ports(n, url.replace("http://container", ""), init) }),
          };
          machines.set(n, new Machine({ container, waitUntil: (p) => p }, env));
        }
        return machines.get(n);
      },
    },
  });
  const call = (n, what, init = {}, token = TOKEN) =>
    worker.fetch(new Request(`http://warm/machine/${n}/${what}`, { ...init, headers: { authorization: `Bearer ${token}` } }), env);
  return { call, log };
}

test("what a run costs, and which slides it makes", () => {
  const all = cost({ slides: 78976, machines: 40, live: true });
  assert.ok(all.likely > 3 && all.likely < 7, `${all.likely}`);
  assert.ok(all.most < 20 && all.traffic < 6);
  const slides = [1, 2, 3].map(slide);
  const held = [{ key: slides[0].key }, { key: slides[1].key }, { key: "packs/overview/0/x.pack" }];
  assert.deepEqual(toMake(slides, held).map((s) => s.image), [id(3)]);
  assert.deepEqual(toMake(slides, held, [id(1)]).map((s) => s.image), [id(1), id(3)]);
  assert.throws(() => toMake(slides, held, [id(9)]), /not catalog slides/);
});

test("the Worker answers only its own run", async () => {
  const { call, log } = site(async () => new Response("ok"), bucket());
  assert.equal((await call(0, "health", {}, "wrong")).status, 404);
  const { call: open } = site(async () => new Response("ok"), bucket());
  assert.equal((await worker.fetch(new Request("http://warm/machine/0/health", { headers: { authorization: "Bearer undefined" } }), {})).status, 404);
  assert.equal((await open(0, "health")).status, 200);
  assert.equal((await call(0, "elsewhere")).status, 404);
  assert.equal((await call(0, "work")).status, 404, "work is a POST");
  const elsewhere = { at_once: 1, slides: [{ key: "current.json", uri: "s3://b/x" }] };
  assert.equal((await call(0, "work", { method: "POST", body: JSON.stringify(elsewhere) })).status, 400, "writes packs and nothing else");
  assert.deepEqual(log, [], "nothing was started for them");
});

test("slides are shared out, failures tried again, and all is checked", async () => {
  const slides = Array.from({ length: 200 }, (_, n) => slide(n));
  const packs = bucket();
  const asked = new Map();
  const byMachine = {};
  const { call, log } = site(async (n, path) => {
    if (path === "/stats") return Response.json({ cpu_seconds: 10, peak_mb: 5 });
    if (path === "/health") return new Response("ok");
    const uri = new URL(path, "http://c").searchParams.get("uri");
    const image = uri.slice(-20);
    const times = asked.get(image) ?? 0;
    asked.set(image, times + 1);
    byMachine[n] = (byMachine[n] ?? 0) + 1;
    if (image === id(7)) return Response.json({ image, uri, error: "damaged file" }, { status: 422 });
    if (image === id(8) && !times) throw new Error("Network connection lost.");
    // Cut short on the way the first time.
    const body = `pack of ${image}`;
    const said = image === id(9) && !times ? body.length + 1 : body.length;
    return new Response(body, { headers: { "content-length": said, "x-report": JSON.stringify({ image, uri, tiles: 1 }) } });
  }, packs);
  const r = await run(slides, { machines: 3, minutes: 1, call, log: () => {} });
  assert.equal(r.made, 199);
  assert.deepEqual(Object.keys(r.not_made), [id(7)]);
  assert.equal(asked.get(id(7)), 3);
  assert.equal(r.stopped, null);
  assert.equal(r.peak_mb, 5);
  assert.equal(Object.keys(byMachine).length, 3);
  assert.deepEqual(log.filter((l) => l.startsWith("stop")).sort(), ["stop 0", "stop 1", "stop 2"], "no machine is left running");
  assert.equal(packs.objects.size, 199);

  packs.objects.delete(slides[3].key);
  const store = { list: async () => [...packs.objects].map(([key, b]) => ({ key, size: b.length })), get: async (k) => packs.objects.get(k) };
  const work = mkdtempSync(join(tmpdir(), "check-"));
  assert.deepEqual(await check(store, slides, r.sizes, work, 5), { stored: 198, read_back: 5, broken: 5 }, "these are not packs");
  rmSync(work, { recursive: true });
});

test("a run where nothing works gives up", async () => {
  const slides = Array.from({ length: 1000 }, (_, n) => slide(n));
  let asked = 0;
  const { call } = site(async (_, path) => {
    if (path !== "/health") asked++;
    if (path === "/health") return new Response("ok");
    throw new Error("no network");
  }, bucket());
  const r = await run(slides, { machines: 2, minutes: 1, call, log: () => {} });
  assert.match(r.stopped, /nothing works: no network/);
  assert.ok(asked < 400, `${asked}`);
});

test("the container's program hands over packs and keeps none", async () => {
  const dir = mkdtempSync(join(tmpdir(), "serve-"));
  mkdirSync(join(dir, "bin"));
  mkdirSync(join(dir, "tmp"));
  writeFileSync(
    join(dir, "bin/patina-server"),
    `#!/usr/bin/env python3
import json, os, sys
out = sys.argv[sys.argv.index("--out") + 1]
os.makedirs(out, exist_ok=True)
for line in sys.stdin:
    uri = line.strip()
    if uri.endswith("bad"):
        print(json.dumps({"image": "b", "uri": uri, "error": "no such slide"}), flush=True)
        continue
    f = os.path.join(out, "a.pack")
    open(f, "w").write("the pack")
    print(json.dumps({"image": "a", "uri": uri, "file": f}), flush=True)
`,
    { mode: 0o755 },
  );
  const port = 20000 + Math.floor(Math.random() * 20000);
  const p = spawn(process.execPath, [fileURLToPath(new URL("../warm-containers/serve.mjs", import.meta.url))], {
    env: { PATH: `${dir}/bin:${process.env.PATH}`, TMPDIR: join(dir, "tmp"), PORT: port },
    stdio: "inherit",
  });
  const get = (path) => fetch(`http://127.0.0.1:${port}${path}`);
  try {
    for (let i = 0; ; i++) {
      if (await get("/health").then((r) => r.ok, () => false)) break;
      assert.ok(i < 100, "it did not start");
      await new Promise((r) => setTimeout(r, 50));
    }
    const good = await get("/pack?uri=s3%3A%2F%2Fb%2Fgood");
    assert.equal(good.headers.get("content-length"), "8");
    assert.deepEqual(JSON.parse(good.headers.get("x-report")), { image: "a", uri: "s3://b/good" });
    assert.equal(await good.text(), "the pack");
    const bad = await get("/pack?uri=s3%3A%2F%2Fb%2Fbad");
    assert.equal(bad.status, 422);
    assert.equal((await bad.json()).error, "no such slide");
    assert.equal((await get("/pack?uri=a%0Ab")).status, 400, "one address a request");
    assert.ok((await (await get("/stats")).json()).peak_mb > 0);
    const [folder] = readdirSync(join(dir, "tmp"));
    assert.deepEqual(readdirSync(join(dir, "tmp", folder, "packs")), []);
  } finally {
    p.kill();
    await new Promise((r) => p.on("close", r));
    assert.deepEqual(readdirSync(join(dir, "tmp")), []);
    rmSync(dir, { recursive: true });
  }
});
