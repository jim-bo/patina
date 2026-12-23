#!/usr/bin/env node
// The first small Google Cloud test (planning/google-cloud.md, step 3): does
// the tiles-only server grow from nothing to many copies on Cloud Run when a
// crowd arrives, and cost nothing again afterwards?
//
//   node scripts/gcp-tile-test.mjs                  say what would happen and the
//                                                   most it could cost; touch nothing
//   node scripts/gcp-tile-test.mjs --run            do it, then remove everything
//   node scripts/gcp-tile-test.mjs --remove         only remove what a run made
//   node scripts/gcp-tile-test.mjs --url URL        send the crowd to a tile server
//                                                   that is already running
//
// --run COSTS MONEY: ask the owner first. Only public slides are used.
//
// Options: --clients 400  --seconds 120  --max-copies 100  --region us-east4
//          --image IMAGE:TAG (of ghcr.io/jim-bo)  --out FILE.json
//          --login  use the gcloud sign-in already here (Cloud Shell), not a key
//          --project ID  needed with --login
//
// The Google key comes from the environment variable GCP_SA_KEY_B64, a
// service account's JSON key in base64. It is written only to a private
// temporary folder outside the checkout, never printed, and deleted at the
// end, also when the run fails or is interrupted.
//
// The project needs these switched on once, by its owner:
// run, artifactregistry, monitoring and logging (.googleapis.com).
import { spawn, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";

const ROOT = resolve(fileURLToPath(new URL("..", import.meta.url)));
const NAME = "patina-tile-test";
const CPU = 2;
const MEMORY_GB = 4;
/** Requests one copy takes at once before Cloud Run starts another. */
const CONCURRENCY = 4;
// List prices, read 2026-12-23: https://cloud.google.com/run/pricing (tier 1,
// billed while a request runs) and $0.12 per GB sent to the internet.
const CPU_SECOND = 0.000024;
const GB_SECOND = 0.0000025;
const EGRESS_GB = 0.12;
const TILE_KB = 39;

export const imageId = (uri) => createHash("sha256").update(uri).digest("hex").slice(0, 20);

/** Public slides (CAMELYON16), spread over the dataset. */
export function publicSlides(count = 8) {
  const lock = readFileSync(join(ROOT, "catalog/locks/camelyon16@2016.1.lock.tsv"), "utf8");
  const all = [...new Set(lock.match(/s3:\/\/\S+\/images\/\S+\.tif/g))];
  return Array.from({ length: count }, (_, i) => all[Math.floor((i * all.length) / count)]);
}

/** The most a run can cost in dollars: every copy busy for all of it. */
export function mostItCosts({ copies, seconds, tilesPerSecond }) {
  const compute = copies * seconds * (CPU * CPU_SECOND + MEMORY_GB * GB_SECOND);
  const traffic = ((tilesPerSecond * seconds * TILE_KB) / 1e6) * EGRESS_GB;
  return compute + traffic;
}

export function percentile(sorted, p) {
  return sorted.length ? sorted[Math.min(sorted.length - 1, Math.floor(sorted.length * p))] : null;
}

const sleep = (ms) => new Promise((done) => setTimeout(done, ms));
const say = (text) => console.log(`${new Date().toISOString().slice(11, 19)}  ${text}`);

// ---- the crowd ----

async function get(server, slide, path) {
  const headers = { "x-patina-uri": slide };
  const token = await server.token();
  if (token) headers.authorization = `Bearer ${token}`;
  const start = performance.now();
  const r = await fetch(`${server.url}/api/v1/images/${imageId(slide)}/${path}`, {
    headers,
    signal: AbortSignal.timeout(60_000),
  });
  const body = Buffer.from(await r.arrayBuffer());
  return { status: r.status, ms: performance.now() - start, body };
}

/** A tile somewhere in the slide, at one of its three most detailed levels. */
function randomTile(info) {
  const l = Math.floor(Math.random() * Math.min(3, info.levels.length));
  const { width, height } = info.levels[l];
  const at = (length) => Math.floor(Math.random() * Math.ceil(length / info.tile_size));
  return `tiles/${l}/${at(width)}/${at(height)}`;
}

async function crowd(server, { clients, seconds }) {
  const slides = publicSlides();
  say("First tile, with nothing running");
  const opened = await get(server, slides[0], "info");
  if (opened.status !== 200) throw new Error(`the first request got ${opened.status}: ${opened.body.toString().slice(0, 300)}`);
  const infos = new Map([[slides[0], JSON.parse(opened.body)]]);
  const tile = await get(server, slides[0], randomTile(infos.get(slides[0])));
  const first = { open_ms: Math.round(opened.ms), tile_ms: Math.round(tile.ms), status: tile.status };
  say(`Opening took ${first.open_ms} ms, then the first tile ${first.tile_ms} ms`);
  for (const s of slides.slice(1)) infos.set(s, JSON.parse((await get(server, s, "info")).body));

  say(`${clients} visitors for ${seconds} s`);
  const results = [];
  const began = performance.now();
  const end = began + seconds * 1000;
  await Promise.all(
    Array.from({ length: clients }, async () => {
      while (performance.now() < end) {
        const slide = slides[Math.floor(Math.random() * slides.length)];
        const at = (performance.now() - began) / 1000;
        try {
          const r = await get(server, slide, randomTile(infos.get(slide)));
          results.push({ at, ms: r.ms, status: r.status, bytes: r.body.length });
        } catch (e) {
          results.push({ at, ms: null, status: e.name, bytes: 0 });
          await sleep(500);
        }
      }
    }),
  );
  return { first, ...summary(results, seconds) };
}

export function summary(results, seconds) {
  const ok = results.filter((r) => r.status === 200);
  const statuses = {};
  for (const r of results) statuses[r.status] = (statuses[r.status] ?? 0) + 1;
  const times = (list) => {
    const ms = list.map((r) => r.ms).sort((a, b) => a - b);
    return { p50_ms: Math.round(percentile(ms, 0.5)), p95_ms: Math.round(percentile(ms, 0.95)) };
  };
  return {
    tiles: ok.length,
    failed: results.length - ok.length,
    statuses,
    tiles_per_second: Math.round(ok.length / seconds),
    megabytes: Math.round(ok.reduce((sum, r) => sum + r.bytes, 0) / 1e6),
    whole_run: times(ok),
    // Once the copies have started.
    second_half: times(ok.filter((r) => r.at > seconds / 2)),
  };
}

// ---- Google Cloud ----

/** gcloud with its own private settings folder, holding the key if any. */
function google(options) {
  const env = { ...process.env, CLOUDSDK_CORE_DISABLE_PROMPTS: "1" };
  // A cloud session's placeholder would be used in place of the key.
  delete env.CLOUDSDK_AUTH_ACCESS_TOKEN;
  for (const name of ["GCP_SA_KEY_B64", "GCP_SA_KEY_JSON"]) delete env[name];
  let folder;
  const forget = () => folder && rmSync(folder, { recursive: true, force: true });
  const run = (args, { may_fail = false } = {}) => {
    const r = spawnSync("gcloud", [...args, "--format=json"], { env, encoding: "utf8", maxBuffer: 1e8 });
    if (r.error) throw r.error;
    if (r.status !== 0) {
      if (may_fail) return null;
      throw new Error(`gcloud ${args.slice(0, 3).join(" ")}: ${r.stderr.trim().slice(-1500)}`);
    }
    return r.stdout.trim() ? JSON.parse(r.stdout) : null;
  };
  const text = (args) => {
    const r = spawnSync("gcloud", args, { env, encoding: "utf8" });
    // Its output is a token: say only that it failed.
    if (r.status !== 0) throw new Error(`gcloud ${args.slice(0, 2).join(" ")} failed`);
    return r.stdout.trim();
  };

  if (options.login) {
    if (!options.project) throw new Error("--login needs --project ID");
    env.CLOUDSDK_CORE_PROJECT = options.project;
    return { run, text, forget, project: options.project, account: null };
  }

  const encoded = process.env.GCP_SA_KEY_B64;
  if (!encoded) throw new Error("GCP_SA_KEY_B64 is not set here (a session started before it was saved does not see it)");
  let key;
  try {
    key = JSON.parse(Buffer.from(encoded, "base64").toString("utf8"));
    if (key.type !== "service_account" || !key.private_key) throw new Error();
  } catch {
    // Not the parser's message: it quotes what it read.
    throw new Error("GCP_SA_KEY_B64 is not a service account's JSON key in base64");
  }
  folder = mkdtempSync(join(tmpdir(), "patina-gcp-")); // readable only by us
  if (!relative(ROOT, folder).startsWith("..")) {
    forget();
    throw new Error("the temporary folder is inside the checkout; set TMPDIR to somewhere else");
  }
  try {
    env.CLOUDSDK_CONFIG = folder;
    env.CLOUDSDK_CORE_PROJECT = options.project ?? key.project_id;
    const file = join(folder, "key.json");
    writeFileSync(file, JSON.stringify(key), { mode: 0o600 });
    run(["auth", "activate-service-account", `--key-file=${file}`]);
    rmSync(file);
  } catch (e) {
    forget();
    throw e;
  }
  return { run, text, forget, project: env.CLOUDSDK_CORE_PROJECT, account: key.client_email };
}

function deploy(gcloud, o) {
  say(`Setting up in project ${gcloud.project}, ${o.region}`);
  // Cloud Run does not pull from ghcr.io itself; this passes it on.
  gcloud.run([
    "artifacts", "repositories", "create", NAME, `--location=${o.region}`,
    "--repository-format=docker", "--mode=remote-repository", "--remote-docker-repo=https://ghcr.io",
  ], { may_fail: !!gcloud.run(["artifacts", "repositories", "describe", NAME, `--location=${o.region}`], { may_fail: true }) });
  const service = gcloud.run([
    "run", "deploy", NAME, `--region=${o.region}`,
    `--image=${o.region}-docker.pkg.dev/${gcloud.project}/${NAME}/jim-bo/${o.image}`,
    // Only callers with this project's permission: nobody else can run up the bill.
    "--no-allow-unauthenticated",
    "--args=tiles-only,--addr,0.0.0.0:8080", "--port=8080",
    `--cpu=${CPU}`, `--memory=${MEMORY_GB}Gi`, `--concurrency=${CONCURRENCY}`,
    "--min-instances=0", `--max-instances=${o.maxCopies}`, "--timeout=60", "--cpu-boost",
  ]);
  return service.status.url;
}

function remove(gcloud, o) {
  say("Removing what the test made");
  const where = `--region=${o.region}`;
  const left = [];
  const gone = (what, del, look) => {
    gcloud.run(del, { may_fail: true });
    if (look().some((x) => (x.metadata?.name ?? x.name ?? "").split("/").at(-1) === NAME)) left.push(what);
  };
  gone("the Cloud Run service", ["run", "services", "delete", NAME, where], () => gcloud.run(["run", "services", "list", where]) ?? []);
  gone("the image repository", ["artifacts", "repositories", "delete", NAME, `--location=${o.region}`], () => gcloud.run(["artifacts", "repositories", "list", `--location=${o.region}`]) ?? []);
  if (left.length) throw new Error(`STILL THERE, and may cost money: ${left.join(", ")} (${NAME} in ${gcloud.project}). Run --remove again.`);
  say("Nothing is left");
}

/** Copies over time from Cloud Monitoring: `[{at, active, idle}]`. */
async function copies(gcloud, since) {
  const url = new URL(`https://monitoring.googleapis.com/v3/projects/${gcloud.project}/timeSeries`);
  url.searchParams.set("filter", `metric.type="run.googleapis.com/container/instance_count" AND resource.labels.service_name="${NAME}"`);
  url.searchParams.set("interval.startTime", since);
  url.searchParams.set("interval.endTime", new Date().toISOString());
  const r = await fetch(url, { headers: { authorization: `Bearer ${gcloud.text(["auth", "print-access-token"])}` } });
  if (!r.ok) throw new Error(`Cloud Monitoring answered ${r.status}`);
  return countCopies((await r.json()).timeSeries ?? []);
}

export function countCopies(series) {
  const minutes = new Map();
  for (const s of series) {
    for (const p of s.points) {
      const at = p.interval.endTime.slice(0, 16);
      const m = minutes.get(at) ?? { at, active: 0, idle: 0 };
      m[s.metric.labels.state === "active" ? "active" : "idle"] += Number(p.value.int64Value ?? p.value.doubleValue ?? 0);
      minutes.set(at, m);
    }
  }
  return [...minutes.values()].sort((a, b) => a.at.localeCompare(b.at));
}

/** Wait for the copies to go away. Google keeps idle ones up to 15 minutes. */
async function untilEmpty(gcloud, since) {
  say("Waiting for the copies to stop (up to 25 minutes; idle ones are not billed)");
  const deadline = Date.now() + 25 * 60_000;
  let seen = [];
  while (Date.now() < deadline) {
    await sleep(60_000);
    seen = await copies(gcloud, since);
    const last = seen.at(-1);
    if (last) say(`${last.at.slice(11)}  ${last.active} busy, ${last.idle} idle`);
    // No copy at all is reported either as zeros or as silence.
    const silent = last && Date.now() - Date.parse(`${last.at}:00Z`) > 6 * 60_000;
    if (last && (silent || last.active + last.idle === 0)) return { seen, emptied: true };
  }
  return { seen, emptied: false };
}

async function onCloudRun(o) {
  const gcloud = google(o);
  let stopping = false;
  const stop = () => {
    // A second Ctrl-C must not cut the removal short.
    if (stopping) return;
    stopping = true;
    try {
      remove(gcloud, o);
    } catch (e) {
      console.error(e.message);
    }
    gcloud.forget();
    process.exit(130);
  };
  process.on("SIGINT", stop);
  process.on("SIGTERM", stop);
  process.on("exit", gcloud.forget);
  try {
    if (o.remove) return remove(gcloud, o);
    const since = new Date().toISOString();
    try {
      const url = deploy(gcloud, o);
      // Deploying starts a copy to check it. Let it go, so the first tile is
      // drawn from nothing.
      const before = await untilEmpty(gcloud, since);
      let token = { value: null, until: 0 };
      const server = {
        url,
        token: () => {
          if (Date.now() > token.until) {
            const args = ["auth", "print-identity-token"];
            if (gcloud.account) args.push(`--audiences=${url}`);
            token = { value: gcloud.text(args), until: Date.now() + 45 * 60_000 };
          }
          return token.value;
        },
      };
      const measured = await crowd(server, o);
      const after = await untilEmpty(gcloud, since);
      const most = Math.max(0, ...after.seen.map((m) => m.active + m.idle));
      return { ...measured, started_from_nothing: before.emptied, most_copies: most, back_to_none: after.emptied, copies: after.seen };
    } finally {
      remove(gcloud, o);
    }
  } finally {
    gcloud.forget();
  }
}

// ---- command line ----

async function main() {
  const { values: v } = parseArgs({
    options: {
      run: { type: "boolean" }, remove: { type: "boolean" }, login: { type: "boolean" },
      url: { type: "string" }, project: { type: "string" }, out: { type: "string" },
      region: { type: "string", default: "us-east4" },
      image: { type: "string", default: "patina-server:latest" },
      clients: { type: "string", default: "400" },
      seconds: { type: "string", default: "120" },
      "max-copies": { type: "string", default: "100" },
    },
  });
  const o = { ...v, clients: Number(v.clients), seconds: Number(v.seconds), maxCopies: Number(v["max-copies"]) };
  for (const n of ["clients", "seconds", "maxCopies"]) {
    if (!Number.isInteger(o[n]) || o[n] < 1) throw new Error(`${n} must be a whole number above 0`);
  }

  let result;
  if (o.url) result = await crowd({ url: o.url.replace(/\/$/, ""), token: () => null }, o);
  else if (o.run || o.remove) result = await onCloudRun(o);
  else {
    // A visitor waits for each tile, so 5 a second each is generous.
    const cost = mostItCosts({ copies: o.maxCopies, seconds: o.seconds, tilesPerSecond: o.clients * 5 });
    console.log(`This would, in ${o.region}:
  1. set up ${o.image} as a private tile server on Cloud Run, at most ${o.maxCopies} copies;
  2. wait until no copy runs, then time the first tile of a public slide;
  3. send ${o.clients} visitors for ${o.seconds} seconds;
  4. watch the copies go back to none;
  5. remove everything it made.
It takes about 45 minutes, most of it waiting, and costs at most about $${cost.toFixed(2)} at list prices.
Nothing was done. Add --run to do it, with the owner's OK.`);
    return;
  }
  if (!result) return;
  const text = JSON.stringify(result, null, 2);
  if (o.out) writeFileSync(o.out, `${text}\n`);
  console.log(text);
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  if (process.env.HTTPS_PROXY && !process.env.NODE_USE_ENV_PROXY) {
    // Node's fetch uses the proxy only if told so before it starts.
    const child = spawn(process.execPath, process.argv.slice(1), {
      stdio: "inherit",
      env: { ...process.env, NODE_USE_ENV_PROXY: "1" },
    });
    for (const s of ["SIGINT", "SIGTERM"]) process.on(s, () => child.kill(s));
    child.on("exit", (code) => process.exit(code ?? 1));
  } else {
    main().catch((e) => {
      console.error(e.message);
      process.exitCode = 1;
    });
  }
}
