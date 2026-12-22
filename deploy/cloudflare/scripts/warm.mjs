// Fill the view-only site's tile store: make every tile the live snapshot's
// slides can show and that is not stored yet, so no visitor waits for the
// tile server (docs/view-only.md, "Warming up the tiles"). The "Warm up
// view-only tiles" workflow runs it, by hand only.
//
//   node scripts/warm.mjs --bucket NAME [--dry-run]
//
// It reads which slides are live from the bucket, lists the tiles already
// there, asks a local `patina-server tiles-only` (TILE_ORIGIN, default
// http://127.0.0.1:8080) for the rest, and uploads them in batches, so a run
// that stops part way is picked up by the next. It never touches the
// snapshot itself.
//
// Needs the AWS CLI, set up for the bucket: R2_ENDPOINT and AWS_* keys.
import { execFile } from "node:child_process";
import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { pathToFileURL } from "node:url";
import { parseArgs, promisify } from "node:util";

const run = promisify(execFile);
/** Tiles uploaded at once: what a stopped run can lose. */
const BATCH = 2000;
/** Tiles asked for at once. */
const JOBS = 16;
const TRIES = 4;
/** Failed tiles before a run gives up: the source or server is down. */
const MAX_FAILED = 200;

/** Every tile of an image, coarsest level first, as the Worker names it in
 * the bucket (`key`) and as the tile server is asked for it (`path`). */
export function* tiles(image, info) {
  const multi = info.channels?.Multi?.channels;
  const size = info.tile_size;
  for (let level = info.levels.length - 1; level >= 0; level--) {
    const { width, height } = info.levels[level];
    for (let row = 0; row < Math.ceil(height / size); row++) {
      for (let col = 0; col < Math.ceil(width / size); col++) {
        const key = `tiles/${image}/${level}/${col}/${row}`;
        const path = `/api/v1/images/${image}/tiles/${level}/${col}/${row}`;
        if (!multi) yield { key, path };
        // The viewer asks for a multiplex tile one channel at a time.
        else for (let c = 0; c < multi.length; c++) yield { key: `${key}.c${c}.view`, path: `${path}?c=${c}&enc=view` };
      }
    }
  }
}

/** A tile's bytes, trying again when the server or the slide's source fails. */
export async function fetchTile(url, uri, { tries = TRIES, wait = 1000, get = fetch } = {}) {
  for (let i = 1; ; i++) {
    try {
      const r = await get(url, { headers: { "x-patina-uri": uri }, signal: AbortSignal.timeout(120_000) });
      if (!r.ok) throw new Error(`${r.status} ${(await r.text()).slice(0, 200)}`);
      const bytes = new Uint8Array(await r.arrayBuffer());
      if (!bytes.length) throw new Error("an empty tile");
      return bytes;
    } catch (e) {
      if (i >= tries) throw e;
      await new Promise((ok) => setTimeout(ok, wait * 2 ** (i - 1)));
    }
  }
}

/** Make `todo`'s tiles and hand them to `store(batch)`, a batch at a time,
 * uploading one batch while the next is made. Returns the failures; throws
 * when there are more than `maxFailed`, once the tiles made are stored. */
export async function warm(todo, make, store, { jobs = JOBS, batch = BATCH, maxFailed = MAX_FAILED, log = () => {} } = {}) {
  const failed = [];
  let stored = 0;
  let upload = Promise.resolve();
  for (let at = 0; at < todo.length && failed.length <= maxFailed; at += batch) {
    const part = todo.slice(at, at + batch);
    const made = [];
    let next = 0;
    await Promise.all(
      Array.from({ length: jobs }, async () => {
        while (next < part.length && failed.length <= maxFailed) {
          const t = part[next++];
          try {
            made.push({ key: t.key, bytes: await make(t) });
          } catch (e) {
            failed.push(`${t.key}: ${e.message}`);
          }
        }
      }),
    );
    await upload;
    if (!made.length) continue;
    upload = store(made).then(() => log((stored += made.length), failed.length));
    // Awaited above or below; without this a failure while the next batch is
    // being made would end the process before its error is reported.
    upload.catch(() => {});
  }
  await upload;
  if (failed.length > maxFailed) throw new Error(`gave up after ${failed.length} failed tiles, such as ${failed[0]}`);
  return failed;
}

function bucketStore(bucket) {
  const endpoint = process.env.R2_ENDPOINT;
  if (!endpoint) throw new Error("set R2_ENDPOINT");
  const aws = async (...args) =>
    (await run("aws", [...args, "--endpoint-url", endpoint], { maxBuffer: 1 << 30 })).stdout;
  return {
    json: async (key) => JSON.parse(await aws("s3", "cp", `s3://${bucket}/${key}`, "-")),
    list: async (prefix) => {
      const out = await aws("s3api", "list-objects-v2", "--bucket", bucket, "--prefix", prefix, "--query", "Contents[].[Key]", "--output", "text");
      return new Set(out.split("\n").filter((k) => k && k !== "None"));
    },
    put: async (made) => {
      const dir = await mkdtemp(join(tmpdir(), "warm-"));
      try {
        for (const { key, bytes } of made) {
          const file = join(dir, key);
          await mkdir(dirname(file), { recursive: true });
          await writeFile(file, bytes);
        }
        // No content type is known here; the Worker reads it from the bytes.
        await aws("s3", "cp", dir, `s3://${bucket}/`, "--recursive", "--only-show-errors");
      } finally {
        await rm(dir, { recursive: true, force: true });
      }
    },
  };
}

async function main() {
  const { values: opts } = parseArgs({ options: { bucket: { type: "string" }, "dry-run": { type: "boolean", default: false } } });
  if (!opts.bucket) throw new Error("usage: warm.mjs --bucket NAME [--dry-run]");
  const origin = (process.env.TILE_ORIGIN || "http://127.0.0.1:8080").replace(/\/$/, "");
  const store = bucketStore(opts.bucket);
  const manifest = await store.json((await store.json("current.json")).manifest);

  const todo = [];
  for (const image of manifest.images) {
    const uri = manifest.image_uris?.[image];
    if (!uri) {
      console.log(`${image}: no public source, skipped`);
      continue;
    }
    const info = JSON.parse(new TextDecoder().decode(await fetchTile(`${origin}/api/v1/images/${image}/info`, uri)));
    const have = await store.list(`tiles/${image}/`);
    const all = [...tiles(image, info)];
    const missing = all.filter((t) => !have.has(t.key));
    console.log(`${info.name}: ${all.length} tiles, ${all.length - missing.length} stored, ${missing.length} to make`);
    for (const t of missing) todo.push({ ...t, uri });
  }
  if (opts["dry-run"] || !todo.length) {
    console.log(todo.length ? `${todo.length} tiles to make; a dry run makes none` : "every tile is stored");
    return;
  }

  const start = Date.now();
  let bytes = 0;
  const make = async (t) => {
    const b = await fetchTile(origin + t.path, t.uri);
    bytes += b.length;
    return b;
  };
  const failed = await warm(todo, make, store.put, {
    log: (n, bad) => {
      const min = (Date.now() - start) / 60_000;
      console.log(`${n} of ${todo.length} stored, ${bad} failed, ${min.toFixed(1)} min, about ${((min / n) * (todo.length - n)).toFixed(0)} min left`);
    },
  });
  console.log(`${todo.length - failed.length} tiles stored, ${(bytes / 1e9).toFixed(2)} GB`);
  if (failed.length) {
    console.log(`${failed.length} failed; run it again to make only those:\n${failed.slice(0, 20).join("\n")}`);
    process.exitCode = 1;
  }
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? "").href) await main();
