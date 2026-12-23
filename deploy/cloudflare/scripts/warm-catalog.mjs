// Prepare the data catalog's slides for the view-only site, on your own
// computer (docs/view-only.md, "Preparing the catalog"). Started by hand
// only; nothing starts it for you.
//
//   node scripts/warm-catalog.mjs --bucket NAME [options]
//
//   --popular N     instead of the zoomed-out views: every level of the N
//                   catalog slides opened most in the last 30 days (needs
//                   CLOUDFLARE_ACCOUNT_ID, CLOUDFLARE_API_TOKEN with
//                   Account Analytics: Read)
//   --limit N       at most N slides this time
//   --list FILE     only the slide addresses in FILE, one per line
//   --redo          with --list: make those slides again even if R2 has them
//   --max-gb N      stop when R2 holds this much of what is being made
//                   (default 300, or 100 with --popular)
//   --slides N      slides made at once (default 4)
//   --server PATH   patina-server (default target/release/patina-server)
//   --dry-run       say what is missing and stop
//   --keep DIR      write the packs to DIR and upload nothing
//   --from DIR      make nothing: upload the packs that warm-server/warm.sh
//                   left in DIR and R2 does not have (with --redo, all)
//   --slide-list FILE  make nothing: write the list warm.sh works from
//
// It asks R2 which slides are there, makes the rest with `patina-server
// pack-tiles` and uploads each as it is finished, so it can be stopped at
// any time (Ctrl+C) and started again. It writes only under packs/, never
// the site's own snapshot or tiles. Slides are read from their public
// buckets and never copied. Needs scripts/r2.mjs's settings and Python 3.11.
import { execFileSync, spawn } from "node:child_process";
import { appendFileSync, closeSync, mkdirSync, mkdtempSync, openSync, readdirSync, readFileSync, readSync, rmSync, statSync, writeFileSync } from "node:fs";
import { createHash } from "node:crypto";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { createInterface } from "node:readline";
import { fileURLToPath, pathToFileURL } from "node:url";
import { parseArgs } from "node:util";
import { packKey } from "../src/packs.js";
import { kind, versions } from "../src/renderer.js";
import { MAX_FILE, r2 } from "./r2.mjs";

const here = dirname(fileURLToPath(import.meta.url));
/** As patina-server's image_id. */
export const imageId = (uri) => createHash("sha256").update(uri).digest("hex").slice(0, 20);

/** The renderer version a slide's pack is made at. Whether a slide has
 * channels is not known before it is open, so the newer of the two counts:
 * raising either redoes both, for that file type. */
export const version = (uri, renderer) => Math.max(versions(kind(uri, false), renderer)[0], versions(kind(uri, true), renderer)[0]);

/** The slides whose newest pack is not in `have` (a set of keys). */
export function missing(uris, which, have, renderer) {
  return uris.filter((u) => !have.has(packKey(which, version(u, renderer), imageId(u))));
}

/** Mix the datasets, so a run that is stopped early has some of each large
 * one. The order is the same every time. */
export const spread = (uris) => [...uris].sort((a, b) => (imageId(a) < imageId(b) ? -1 : 1));

/** What of a warm.sh folder's files (paths under it) is to be uploaded:
 * `{ todo: [{ file, key }], old, unknown }`. Only slides the site shows, and
 * only packs of the current renderer. */
export function kept(files, uris, have, renderer) {
  const shown = new Map(uris.map((u) => [imageId(u), u]));
  const out = { todo: [], old: 0, unknown: 0 };
  for (const file of files) {
    const [, v, image] = file.match(/^(\d+)\/([0-9a-f]{20})\.pack$/) ?? [];
    if (!image) continue;
    if (!shown.has(image)) out.unknown++;
    else if (Number(v) !== version(shown.get(image), renderer)) out.old++;
    else {
      const key = packKey("overview", v, image);
      if (!have.has(key)) out.todo.push({ file, key });
    }
  }
  return out;
}

/** Whether a file is a whole pack: its last tile ends where the file does. */
export function whole(path) {
  const f = openSync(path, "r");
  try {
    const at = (offset, length) => {
      const b = Buffer.alloc(length);
      return readSync(f, b, 0, length, offset) === length ? b : null;
    };
    const head = at(0, 8);
    if (head?.toString("latin1", 0, 4) !== "PTP1") return false;
    const n = head.readUInt32LE(4);
    const header = JSON.parse(at(8, n)?.toString() ?? "null");
    if (!header) return false;
    const entries = header.tiles + (header.thumbnail ? 1 : 0);
    const index = at(8 + n, entries * 12);
    if (!index) return false;
    let end = 8 + n + entries * 12;
    for (let i = 0; i < entries; i++) end = Math.max(end, Number(index.readBigUInt64LE(i * 12)) + index.readUInt32LE(i * 12 + 8));
    return end === statSync(path).size;
  } catch {
    return false;
  } finally {
    closeSync(f);
  }
}

async function upload(o, uris, cap) {
  const root = join(resolve(o.from), "overview");
  const store = r2(o.bucket);
  const held = await store.list("packs/overview/");
  let bytes = held.reduce((n, h) => n + h.size, 0);
  const files = readdirSync(root, { recursive: true }).map((f) => f.replaceAll("\\", "/"));
  let { todo, old, unknown } = kept(files, uris, new Set(o.redo ? [] : held.map((h) => h.key)));
  if (old) console.log(`${old} packs are of an older renderer; left out`);
  if (unknown) console.log(`${unknown} packs are not of catalog slides this site shows; left out`);
  console.log(`${todo.length} packs to upload; R2 holds ${(bytes / 1e9).toFixed(1)} GB of these, limit ${cap / 1e9} GB`);
  if (o.limit) todo = todo.slice(0, Number(o.limit));
  if (o["dry-run"]) return;
  const log = join(process.cwd(), "warm-catalog-failed.log");
  const start = Date.now();
  let next = 0;
  let done = 0;
  let failed = 0;
  let sent = 0;
  let refused = 0;
  let stop = null;
  const one = async () => {
    while (!stop && next < todo.length) {
      const { file, key } = todo[next++];
      const path = join(root, file);
      const { size } = statSync(path);
      if (bytes + size > cap) return void (stop ??= `R2 holds the limit of ${cap / 1e9} GB`);
      bytes += size;
      try {
        if (!whole(path)) throw new Error("not a whole pack; delete it and run warm.sh again");
        await store.put(key, path);
        sent += size;
        refused = 0;
      } catch (e) {
        failed++;
        bytes -= size;
        appendFileSync(log, `${key}\tupload: ${e.message}\n`);
        if (++refused >= 20) stop ??= `uploads keep failing: ${e.message}`;
      }
      if (++done % 500 === 0) {
        const min = (Date.now() - start) / 60_000;
        console.log(`${done} of ${todo.length}, ${failed} failed, ${(sent / 1e9).toFixed(2)} GB, about ${(((min / done) * (todo.length - done)) / 60).toFixed(1)} h left`);
      }
    }
  };
  await Promise.all(Array.from({ length: 16 }, one));
  console.log(`${done - failed} packs uploaded, ${failed} failed${failed ? ` (see ${log})` : ""}, ${(sent / 1e9).toFixed(2)} GB in ${((Date.now() - start) / 60_000).toFixed(1)} min`);
  if (stop) console.log(`stopped early: ${stop}`);
  if (failed) process.exitCode = 1;
}

async function popular(n) {
  const { CLOUDFLARE_ACCOUNT_ID: account, CLOUDFLARE_API_TOKEN: token } = process.env;
  if (!account || !token) throw new Error("--popular needs CLOUDFLARE_ACCOUNT_ID and CLOUDFLARE_API_TOKEN");
  const res = await fetch(`https://api.cloudflare.com/client/v4/accounts/${account}/analytics_engine/sql`, {
    method: "POST",
    headers: { authorization: `Bearer ${token}` },
    body: `SELECT blob3 AS slide, SUM(_sample_interval) AS n FROM patina_usage WHERE blob1 = 'viewer_open' AND blob2 LIKE 'catalog.%' AND timestamp > NOW() - INTERVAL '30' DAY GROUP BY slide ORDER BY n DESC LIMIT ${n} FORMAT JSON`,
  });
  if (!res.ok) throw new Error(`the usage counts could not be read: ${res.status} ${(await res.text()).slice(0, 300)}`);
  return (await res.json()).data.map((r) => r.slide);
}

async function main() {
  const { values: o } = parseArgs({
    options: {
      bucket: { type: "string" },
      popular: { type: "string" },
      limit: { type: "string" },
      list: { type: "string" },
      redo: { type: "boolean", default: false },
      "max-gb": { type: "string" },
      slides: { type: "string", default: "4" },
      server: { type: "string", default: resolve(here, "../../../target/release/patina-server") },
      "dry-run": { type: "boolean", default: false },
      keep: { type: "string" },
      from: { type: "string" },
      "slide-list": { type: "string" },
    },
  });
  if (!o.bucket && !o.keep && !o["slide-list"]) throw new Error("usage: warm-catalog.mjs --bucket NAME [--popular N] [--limit N] [--dry-run]");
  if (o.redo && !o.list) throw new Error("--redo needs --list");
  const which = o.popular ? "full" : "overview";
  const cap = Number(o["max-gb"] ?? (o.popular ? 100 : 300)) * 1e9;
  const work = mkdtempSync(join(tmpdir(), "warm-catalog-"));
  process.on("exit", () => rmSync(work, { recursive: true, force: true }));
  process.on("SIGINT", () => process.exit(130));

  execFileSync("python3", [join(here, "catalog.py"), join(work, "lists"), "--uris", join(work, "uris")], { stdio: "inherit" });
  const lines = (f) => readFileSync(f, "utf8").split("\n").map((l) => l.trim()).filter(Boolean);
  let uris = lines(join(work, "uris"));
  if (o["slide-list"]) {
    // What warm.sh, with nothing but a shell, cannot work out.
    writeFileSync(o["slide-list"], spread(uris).map((u) => `${version(u)}\t${imageId(u)}\t${u}\n`).join(""));
    return;
  }
  if (o.from) return upload(o, uris, cap);
  const shown = new Set(uris);
  if (o.list) {
    // Only what the site may show, whatever the list says.
    const asked = lines(o.list);
    uris = asked.filter((u) => shown.has(u));
    if (uris.length < asked.length) console.log(`${asked.length - uris.length} addresses are not catalog slides this site shows; left out`);
  } else if (o.popular) {
    const byId = new Map(uris.map((u) => [imageId(u), u]));
    uris = (await popular(Number(o.popular))).map((i) => byId.get(i)).filter(Boolean);
  } else {
    uris = spread(uris);
  }

  const store = o.keep ? null : r2(o.bucket);
  const held = store ? await store.list(`packs/${which}/`) : [];
  let bytes = held.reduce((n, h) => n + h.size, 0);
  let todo = missing(uris, which, new Set(o.redo ? [] : held.map((h) => h.key)));
  console.log(`${uris.length} slides, ${todo.length} to prepare; R2 holds ${(bytes / 1e9).toFixed(1)} GB of these packs, limit ${cap / 1e9} GB`);
  if (o.limit) todo = todo.slice(0, Number(o.limit));
  if (o["dry-run"] || !todo.length) return;

  const out = o.keep ? resolve(o.keep) : join(work, "packs");
  mkdirSync(out, { recursive: true });
  const args = ["pack-tiles", "--out", out, "--slides", o.slides, ...(o.popular ? ["--all"] : [])];
  // The block cache would only fill the disk: each slide is read once.
  const packer = spawn(o.server, args, { stdio: ["pipe", "pipe", "inherit"], env: { ...process.env, PATINA_STREAM_CACHE: "off" } });
  process.on("exit", () => packer.kill());
  packer.on("error", (e) => {
    console.error(`${o.server} did not start: ${e.message}`);
    process.exit(1);
  });
  // Only a few ahead, so stopping at the limit leaves little made for
  // nothing.
  let next = 0;
  let stop = null;
  const feed = () => {
    if (!stop && next < todo.length) packer.stdin.write(`${todo[next++]}\n`);
    else if (packer.stdin.writable) packer.stdin.end();
  };
  packer.stdin.on("error", () => {});
  for (let i = 0; i < Number(o.slides) + 2; i++) feed();

  const start = Date.now();
  let done = 0;
  let made = 0;
  let failed = 0;
  let damaged = 0;
  let refused = 0;
  const uploads = new Set();
  const log = join(o.keep ? out : process.cwd(), "warm-catalog-failed.log");
  for await (const line of createInterface({ input: packer.stdout })) {
    const r = JSON.parse(line);
    done++;
    if (r.error) {
      failed++;
      appendFileSync(log, `${r.uri}\t${r.error}\n`);
      feed();
    } else {
      made += r.bytes;
      // Shown with those tiles blank.
      if (r.damaged) {
        damaged++;
        appendFileSync(log, `${r.uri}\t${r.damaged} of ${r.tiles} tiles could not be read and are blank\n`);
      }
      const finish = async () => {
        if (!store) return;
        if (r.bytes > MAX_FILE) throw new Error(`${(r.bytes / 1e9).toFixed(1)} GB is over one upload's limit`);
        await store.put(packKey(which, version(r.uri), r.image), r.file);
        bytes += statSync(r.file).size;
        rmSync(r.file);
        refused = 0;
      };
      const up = finish()
        .catch((e) => {
          failed++;
          appendFileSync(log, `${r.uri}\tupload: ${e.message}\n`);
          rmSync(r.file, { force: true });
          // R2 refusing one after the other is not about the slides.
          if (++refused >= 5) stop ??= `uploads keep failing: ${e.message}`;
        })
        .finally(() => {
          uploads.delete(up);
          if (bytes >= cap) stop ??= `R2 holds the limit of ${cap / 1e9} GB`;
          feed();
        });
      uploads.add(up);
    }
    if (done % 25 === 0 || done === todo.length) {
      const min = (Date.now() - start) / 60_000;
      console.log(`${done} of ${todo.length}, ${failed} failed, ${(made / 1e9).toFixed(2)} GB made, ${min.toFixed(1)} min, about ${(((min / done) * (todo.length - done)) / 60).toFixed(1)} h left`);
    }
  }
  await Promise.all(uploads);
  console.log(`${done - failed} slides prepared, ${failed} failed, ${damaged} with blank tiles${failed || damaged ? ` (see ${log})` : ""}, ${(made / 1e9).toFixed(2)} GB in ${((Date.now() - start) / 60_000).toFixed(1)} min`);
  if (stop) console.log(`stopped early: ${stop}`);
  if (stop && failed) process.exitCode = 1;
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? "").href) {
  await main().catch((e) => {
    console.error(e.message);
    process.exitCode = 1;
  });
}
