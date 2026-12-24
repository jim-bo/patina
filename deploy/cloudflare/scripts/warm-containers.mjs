// Prepare the data catalog's slides for the view-only site on Cloudflare
// Containers (docs/view-only.md, "On Cloudflare"). Run by hand, through the
// workflow "Prepare the catalog's slides", which has the keys and Docker.
//
//   node scripts/warm-containers.mjs              say what a trial would do and
//                                                 cost; touch nothing
//   node scripts/warm-containers.mjs --run        a trial: 100 slides into a
//                                                 bucket of its own, checked
//                                                 and deleted again
//   node scripts/warm-containers.mjs --live       count what the site lacks
//   node scripts/warm-containers.mjs --live --run make those, into the site's
//                                                 bucket
//   node scripts/warm-containers.mjs --remove     only remove what a run put up
//
// --run COSTS MONEY, and with --live CHANGES THE SITE: ask the owner first,
// each time.
//
//   --slides N     at most N (100; with --live all)
//   --machines N   4; with --live 40
//   --redo ID,ID   with --live: make these again though the site has them
//   --out FILE     the results as JSON
//   --url URL      a patina-warm Worker already up, with its TOKEN in the
//                  environment: deploy and remove nothing (the tests)
//
// It puts up the Worker patina-warm (../warm-containers/) for the run alone,
// hands its machines slides until none is left, checks what R2 holds, and
// removes the Worker. Packs are stored as they are made: a run that stops
// loses nothing, and the next goes on from there. Needs r2.mjs's settings,
// CLOUDFLARE_API_TOKEN, CLOUDFLARE_ACCOUNT_ID, Docker and Python 3.11.
import { execFileSync } from "node:child_process";
import { randomBytes } from "node:crypto";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { parseArgs } from "node:util";
import { packKey } from "../src/packs.js";
import { r2 } from "./r2.mjs";
import { whole } from "./warm-catalog.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const folder = join(here, "..", "warm-containers");
const generated = join(folder, "wrangler.generated.json");
const NAME = "patina-warm";
const TRIAL = "patina-warm-trial";
const LIVE = "patina-public";
const PREFIX = "packs/overview/";
const WRANGLER = "wrangler@4.177.0";

/** Requests to one machine at a time, and slides each has under way: a Worker
 * may wait for only six answers in one request. */
const LANES = 3;
const AT_ONCE = 4;
/** Slides in one request. */
const BATCH = 40;
const TRIES = 3;
/** Failures in a row that are not about the slides any more. */
const HOPELESS = 60;
/** Minutes after which no more slides are started. */
const DEADLINE = { trial: 10, live: 60 };
/** Of the 300 GB the clean-up leaves these packs (OVERVIEW_GB). */
const MOST_GB = 290;

// Cloudflare Containers, read 2026-12-23:
// https://developers.cloudflare.com/containers/pricing/. A standard-4 is 4
// processors, 12 GiB and 20 GB of disk; processors are charged by use. The
// plan's included amounts are left out, but for the traffic.
const MACHINE_SECOND = 12 * 0.0000025 + 20 * 0.00000007;
const CPU_SECOND = 0.00002;
/** After the first 1,000 GB a month, which the plan includes. */
const TRAFFIC_GB = 0.025;
const STORE_GB_MONTH = 0.015;
/** Of one slide: megabytes, machine seconds and processor seconds, as measured
 * on Google Cloud Run (planning/google-cloud.md). */
const GUESS = { mb: 2.7, seconds: 0.6, cpu: 2 };

const round = (n, digits = 2) => Number(n.toFixed(digits));
const sleep = (ms) => new Promise((done) => setTimeout(done, ms));
const say = (text) => console.log(`${new Date().toISOString().slice(11, 19)}  ${text}`);

/** Dollars for a run: likely; the most, every machine busy until the end; and
 * the traffic if this month's included amount is used up already. */
export function cost({ slides, machines, live }) {
  const minutes = DEADLINE[live ? "live" : "trial"];
  return {
    likely: (slides * GUESS.seconds + machines * 60) * MACHINE_SECOND + slides * GUESS.cpu * CPU_SECOND,
    most: machines * (minutes + 5) * 60 * (MACHINE_SECOND + 4 * CPU_SECOND),
    traffic: ((slides * GUESS.mb) / 1000) * TRAFFIC_GB,
  };
}

/** The slides, `[{ key, uri, image }]`, that `held` (R2's list) lacks, and
 * those in `redo`. */
export function toMake(slides, held, redo = []) {
  const have = new Set(held.map((h) => h.key));
  const again = new Set(redo);
  const out = slides.filter((s) => again.delete(s.image) || !have.has(s.key));
  if (again.size) throw new Error(`not catalog slides this site shows: ${[...again].join(", ")}`);
  return out;
}

/** Hand `slides` to the machines until none is left or time is up. `call(n,
 * what, init)` asks machine `n`. */
export async function run(slides, { machines, minutes, call, log = say, every = 30_000 }) {
  const began = Date.now();
  const time = AbortSignal.timeout(minutes * 60_000);
  const queue = slides.map((s) => ({ ...s, tries: 0 }));
  const made = new Map();
  const failed = new Map();
  const errors = {};
  const used = [];
  let inARow = 0;
  let storing = 0;
  let stopped = null;
  let under = 0;

  const failure = (slide, error) => {
    errors[error.slice(0, 160)] = (errors[error.slice(0, 160)] ?? 0) + 1;
    if (++inARow >= HOPELESS) stopped ??= `nothing works: ${error}`;
    if (++slide.tries < TRIES) queue.push(slide);
    else failed.set(slide.image, { uri: slide.uri, error });
  };
  const over = () => stopped ?? (time.aborted ? "out of time" : null);

  const batch = async (n, some) => {
    const left = new Map(some.map((s) => [s.image, s]));
    let why = "the machine did not say";
    try {
      const r = await call(n, "work", {
        method: "POST",
        body: JSON.stringify({ at_once: AT_ONCE, slides: some.map(({ key, uri }) => ({ key, uri })) }),
        signal: time,
      });
      if (!r.ok) throw new Error(`the Worker answered ${r.status}: ${(await r.text()).slice(0, 200)}`);
      let text = "";
      for await (const part of r.body.pipeThrough(new TextDecoderStream())) {
        text += part;
        const lines = text.split("\n");
        text = lines.pop();
        for (const line of lines) {
          const report = JSON.parse(line);
          const slide = left.get(report.image);
          if (!slide) continue;
          left.delete(report.image);
          if (report.error) failure(slide, report.error);
          else {
            inARow = 0;
            storing += report.storing_ms ?? 0;
            made.set(report.image, report);
          }
        }
      }
    } catch (e) {
      why = String(e?.message ?? e);
    }
    // Lost on the way. It may have been stored; made again it is the same.
    if (left.size && !over()) {
      await sleep(1000);
      for (const s of left.values()) failure(s, why);
    }
  };

  const machine = async (n) => {
    const from = Date.now();
    const lane = async () => {
      while (!over()) {
        // Small at the end, so no machine keeps the others waiting.
        const some = queue.splice(0, Math.max(1, Math.min(BATCH, Math.ceil(queue.length / (machines * LANES)))));
        if (!some.length) {
          // What fails elsewhere comes back to the queue.
          if (!under) return;
          await sleep(200);
          continue;
        }
        under++;
        try {
          await batch(n, some);
        } finally {
          under--;
        }
      }
    };
    await Promise.all(Array.from({ length: LANES }, lane));
    const stats = await call(n, "stats", { signal: AbortSignal.timeout(20_000) }).then((r) => (r.ok ? r.json() : {})).catch(() => ({}));
    await call(n, "stop", { method: "POST", signal: AbortSignal.timeout(20_000) }).catch(() => {});
    used.push({ machine: n, seconds: round((Date.now() - from) / 1000, 1), ...stats });
  };

  const tell = setInterval(() => {
    const min = (Date.now() - began) / 60_000;
    const left = slides.length - made.size - failed.size;
    log(`${made.size} of ${slides.length} made, ${failed.size} given up${made.size ? `, about ${((min / made.size) * left).toFixed(0)} min left` : ""}`);
  }, every);
  await Promise.all(Array.from({ length: machines }, (_, n) => machine(n)));
  clearInterval(tell);

  const sum = (list, f) => list.reduce((n, x) => n + (f(x) ?? 0), 0);
  const machineSeconds = sum(used, (u) => u.seconds);
  const cpu = sum(used, (u) => u.cpu_seconds);
  const reports = [...made.values()];
  return {
    asked: slides.length,
    made: made.size,
    not_made: Object.fromEntries(failed),
    stopped: over() && made.size + failed.size < slides.length ? over() : null,
    errors,
    with_blank_tiles: reports.filter((r) => r.damaged).map((r) => r.image),
    gigabytes: round(sum(reports, (r) => r.size) / 1e9, 3),
    minutes: round((Date.now() - began) / 60_000),
    machine_seconds: round(machineSeconds, 1),
    machine_seconds_per_slide: made.size ? round(machineSeconds / made.size, 3) : null,
    cpu_seconds_per_slide: made.size ? round(cpu / made.size) : null,
    storing_seconds_per_slide: made.size ? round(storing / 1000 / made.size, 3) : null,
    peak_mb: Math.max(0, ...used.map((u) => u.peak_mb ?? 0)),
    usd: round(machineSeconds * MACHINE_SECOND + cpu * CPU_SECOND, 3),
    machines: used.sort((a, b) => a.machine - b.machine),
    sizes: new Map(reports.map((r) => [r.image, r.size])),
  };
}

/** What R2 holds of the packs just made: how many of the right size, and
 * whether some of them, read back, are whole. */
export async function check(store, slides, sizes, work, count = 25) {
  const held = new Map((await store.list(PREFIX)).map((h) => [h.key, h.size]));
  const good = slides.filter((s) => sizes.has(s.image) && held.get(s.key) === sizes.get(s.image));
  const n = Math.min(count, good.length);
  let broken = 0;
  for (let i = 0; i < n; i++) {
    const file = join(work, "sample.pack");
    writeFileSync(file, await store.get(good[Math.floor((i * good.length) / n)].key));
    if (!whole(file)) broken++;
  }
  return { stored: good.length, read_back: n, broken };
}

const wrangler = (args, options = {}) =>
  execFileSync("npx", ["--yes", WRANGLER, ...args], { stdio: ["ignore", "inherit", "inherit"], encoding: "utf8", ...options });
const quietly = (f) => {
  try {
    return f();
  } catch {
    return null;
  }
};

/** Put the Worker up; `call` for `run`. */
async function putUp(bucket, work) {
  const config = JSON.parse(readFileSync(join(folder, "wrangler.jsonc"), "utf8").replace(/^\s*\/\/.*$/gm, ""));
  config.r2_buckets[0].bucket_name = bucket;
  writeFileSync(generated, JSON.stringify(config));
  const token = randomBytes(32).toString("hex");
  const secrets = join(work, "secrets.json");
  writeFileSync(secrets, JSON.stringify({ TOKEN: token }), { mode: 0o600 });
  const told = join(work, "wrangler.ndjson");
  wrangler(["deploy", "--config", generated, "--secrets-file", secrets], { env: { ...process.env, WRANGLER_OUTPUT_FILE_PATH: told } });
  const url = readFileSync(told, "utf8").split("\n").filter(Boolean).map((l) => JSON.parse(l)).find((l) => l.type === "deploy")?.targets?.find((t) => t.includes("workers.dev"));
  if (!url) throw new Error("Wrangler did not say where the Worker is");
  return caller(url.startsWith("http") ? url : `https://${url}`, token);
}

const caller = (url, token) => (n, what, init = {}) =>
  fetch(`${url}/machine/${n}/${what}`, { ...init, headers: { authorization: `Bearer ${token}` } });

async function awake(call) {
  say("Waiting for the first machine (the image takes some minutes to spread)");
  const until = Date.now() + 12 * 60_000;
  for (;;) {
    let why;
    try {
      const r = await call(0, "health", { signal: AbortSignal.timeout(120_000) });
      if (r.ok) return;
      why = `${r.status} ${(await r.text()).slice(0, 200)}`;
    } catch (e) {
      why = e.message;
    }
    if (Date.now() > until) throw new Error(`no machine started: ${why}`);
    say(`not yet: ${why}`);
    await sleep(10_000);
  }
}

/** Remove the Worker, its containers and the trial's bucket, and make sure. */
async function takeDown() {
  say("Removing what the run put up");
  const { CLOUDFLARE_ACCOUNT_ID: account, CLOUDFLARE_API_TOKEN: token } = process.env;
  const api = async (method, path) => {
    const r = await fetch(`https://api.cloudflare.com/client/v4/accounts/${account}/${path}`, { method, headers: { authorization: `Bearer ${token}` } });
    if (r.status === 404) return null;
    if (!r.ok) throw new Error(`${method} ${path}: ${r.status} ${(await r.text()).slice(0, 300)}`);
    return (await r.json()).result;
  };
  const containers = async () => ((await api("GET", "containers/applications")) ?? []).filter((a) => a.name === NAME || a.name.startsWith(`${NAME}-`));
  const buckets = async () => ((await api("GET", "r2/buckets"))?.buckets ?? []).some((b) => b.name === TRIAL);
  const errors = [];
  const step = (f) => f().catch((e) => errors.push(e.message));
  await step(() => api("DELETE", `workers/scripts/${NAME}?force=true`));
  await step(async () => {
    for (const a of await containers()) await api("DELETE", `containers/applications/${a.id}`);
  });
  await step(async () => {
    if (!(await buckets())) return;
    const store = r2(TRIAL);
    const keys = (await store.list("")).map((h) => h.key);
    await Promise.all(Array.from({ length: 16 }, async () => {
      while (keys.length) await store.remove(keys.pop());
    }));
    await api("DELETE", `r2/buckets/${TRIAL}`);
  });
  const images = () =>
    JSON.parse(wrangler(["containers", "images", "list", "--filter", `^${NAME}`, "--json"], { stdio: ["ignore", "pipe", "inherit"] }))
      .filter((i) => i.name === NAME || i.name.startsWith(`${NAME}-`))
      .flatMap((i) => i.tags.map((t) => `${i.name}:${t}`));
  await step(async () => {
    for (const i of images()) wrangler(["containers", "images", "delete", i]);
  });
  // Cloudflare removes containers in its own time.
  let left;
  for (let i = 0; i < 20; i++) {
    await sleep(3000);
    left = [];
    if (await api("GET", `workers/scripts/${NAME}/settings`)) left.push("the Worker");
    if ((await containers()).length) left.push("its containers");
    if (await buckets()) left.push("the trial's bucket");
    if (!left.length) break;
  }
  if (quietly(images)?.length !== 0) left.push("its image");
  rmSync(generated, { force: true });
  if (left.length) throw new Error(`STILL THERE: ${left.join(", ")}. Run --remove again. ${errors.join("; ")}`);
  say("Nothing is left");
}

async function main() {
  const { values: o } = parseArgs({
    options: {
      run: { type: "boolean", default: false }, live: { type: "boolean", default: false }, remove: { type: "boolean", default: false },
      slides: { type: "string" }, machines: { type: "string" }, redo: { type: "string" }, out: { type: "string" }, url: { type: "string" },
    },
  });
  if (o.remove) return takeDown();
  if (o.redo && !o.live) throw new Error("--redo needs --live");
  const most = o.slides ? Number(o.slides) : o.live ? Infinity : 100;
  const machines = Number(o.machines || (o.live ? 40 : 4));
  if (!(most >= 1) || !Number.isInteger(machines) || machines < 1 || machines > 200) throw new Error("--slides and --machines are whole numbers above 0");
  const work = mkdtempSync(join(tmpdir(), "warm-containers-"));
  process.on("exit", () => rmSync(work, { recursive: true, force: true }));

  const list = join(work, "slides.tsv");
  execFileSync(process.execPath, [join(here, "warm-catalog.mjs"), "--slide-list", list], { stdio: "inherit" });
  const all = readFileSync(list, "utf8").split("\n").filter(Boolean).map((l) => l.split("\t")).map(([v, image, uri]) => ({ image, uri, key: packKey("overview", v, image) }));
  let slides = all;
  if (o.live) {
    const held = await r2(LIVE).list(PREFIX);
    slides = toMake(all, held, o.redo?.split(",").filter(Boolean));
    const gb = held.reduce((n, h) => n + h.size, 0) / 1e9;
    console.log(`The site has ${held.length} packs, ${gb.toFixed(1)} GB; ${slides.length} of ${all.length} slides to make.`);
    const after = gb + (Math.min(slides.length, most) * GUESS.mb) / 1000;
    if (after > MOST_GB) throw new Error(`with these it would hold ${after.toFixed(0)} GB, more than ${MOST_GB}`);
  }
  slides = slides.slice(0, most);
  if (!slides.length) return console.log("Nothing to make.");
  const money = cost({ slides: slides.length, machines, live: o.live });
  console.log(`${slides.length} slides on ${machines} machines, into ${o.live ? `${LIVE}, WHERE THE SITE READS THEM` : `${TRIAL}, deleted afterwards`}.
At list prices about $${money.likely.toFixed(2)}, at most $${money.most.toFixed(2)}, and $${money.traffic.toFixed(2)} for traffic if this month's included 1,000 GB is used up.${o.live ? `\nKeeping them costs about $${(((slides.length * GUESS.mb) / 1000) * STORE_GB_MONTH).toFixed(2)} a month.` : ""}`);
  if (!o.run) return console.log("Nothing was done. Add --run to do it, with the owner's OK.");

  const bucket = o.live ? LIVE : TRIAL;
  let result;
  try {
    let call;
    if (o.url) call = caller(o.url, process.env.TOKEN);
    else {
      if (!o.live) quietly(() => wrangler(["r2", "bucket", "create", TRIAL]));
      call = await putUp(bucket, work);
    }
    await awake(call);
    say("Making the packs");
    const { sizes, ...r } = await run(slides, { machines, minutes: DEADLINE[o.live ? "live" : "trial"], call });
    say("Checking what is stored");
    result = { ...(await check(r2(bucket), slides, sizes, work)), ...r };
  } finally {
    // The workflow removes again, and fails if that does not work either: the
    // results must not be lost for it.
    if (!o.url) await takeDown().catch((e) => console.error(e.message));
  }
  const each = (k) => (result[k] ?? 0) * all.length;
  result.whole_catalog = {
    slides: all.length,
    gigabytes: Math.round((result.gigabytes / result.made) * all.length),
    machine_hours: round(each("machine_seconds_per_slide") / 3600, 1),
    usd: round(each("machine_seconds_per_slide") * MACHINE_SECOND + each("cpu_seconds_per_slide") * CPU_SECOND),
  };
  const text = JSON.stringify(result, null, 2);
  if (o.out) writeFileSync(o.out, `${text}\n`);
  console.log(text);
  // Slides that cannot be made are named in the results; some files are damaged
  // or have no zoomed-out level.
  if (result.stopped || result.broken || !result.stored || result.stored < result.made) process.exitCode = 1;
}

if (import.meta.url === pathToFileURL(process.argv[1] ? resolve(process.argv[1]) : "").href) {
  await main().catch((e) => {
    console.error(e.message);
    process.exitCode = 1;
  });
}
