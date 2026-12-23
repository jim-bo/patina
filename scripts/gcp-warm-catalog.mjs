#!/usr/bin/env node
// A trial of preparing the catalog's slides for patina.bio on Google Cloud
// Run (docs/view-only.md, "On Google Cloud"): how long does a slide take
// there, and so what would all of them cost?
//
//   node scripts/gcp-warm-catalog.mjs             say what would happen and the
//                                                 most it could cost; touch nothing
//   node scripts/gcp-warm-catalog.mjs --run       do it, then remove everything
//   node scripts/gcp-warm-catalog.mjs --remove    only remove what a run made
//
// --run COSTS MONEY: ask the owner first. It reads public slides only, and
// uploads nothing to the live site: the packs are checked and then deleted,
// or left in a folder here with --keep.
//
// Options: --slides 100  --machines 4  --at-once 12 (slides per machine)
//          --region us-east4 (beside the slides' own buckets)
//          --image IMAGE:TAG (of ghcr.io/jim-bo)  --out FILE.json  --keep DIR
//          --login  use the gcloud sign-in already here (Cloud Shell), not a key
//          --project ID  needed with --login
//
// The Google key is handled as in scripts/gcp-tile-test.mjs. The project needs
// run, artifactregistry and storage (.googleapis.com) switched on.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";
import { whole } from "../deploy/cloudflare/scripts/warm-catalog.mjs";
import { ROOT, cleanly, passOn, say, sleep } from "./gcp.mjs";

const NAME = "patina-warm-trial";
const CPU = 4;
const MEMORY_GB = 8;
/** A machine that takes longer is stopped, so nothing can run on unseen. */
const TIMEOUT = 600;
const RETRIES = 1;
/** The user the server's image runs as (deploy/Dockerfile). */
const IMAGE_USER = 10001;
// List prices, read 2026-12-23: https://cloud.google.com/run/pricing (jobs, at
// least a minute per machine) and https://cloud.google.com/storage/pricing.
// The free monthly allowance is left out.
const MACHINE_SECOND = CPU * 0.000018 + MEMORY_GB * 0.000002;
const EGRESS_GB = 0.12;
const WRITE = 0.005 / 1000;
const STORE_GB_MONTH = 0.023;
/** Megabytes of one slide's pack, and the machine seconds it takes: 100 slides
 * on 4 cores in a cloud container, 2026-12-23. */
const GUESS = { mb: 2.7, seconds: 0.3 };

/** What the trial costs in dollars: `[likely, most]`. The most is every
 * machine working until it is stopped, twice. */
export function trialCost({ slides, machines, seconds = GUESS.seconds }) {
  // The packs come back here to be checked.
  const rest = ((slides * GUESS.mb) / 1000) * (EGRESS_GB + STORE_GB_MONTH) + (slides + 100) * WRITE;
  const each = Math.max(60, 30 + (slides / machines) * seconds);
  return [machines * each * MACHINE_SECOND + rest, machines * TIMEOUT * (RETRIES + 1) * MACHINE_SECOND + rest];
}

/** What all slides would take, from machine seconds and megabytes a slide. */
export function wholeCatalog({ slides, secondsPerSlide, mbPerSlide, machines = 50 }) {
  const seconds = slides * secondsPerSlide;
  const gb = (slides * mbPerSlide) / 1000;
  return {
    slides,
    gigabytes: Math.round(gb),
    machine_hours: round(seconds / 3600),
    [`hours_on_${machines}_machines`]: round(seconds / machines / 3600, 2),
    compute_usd: round(seconds * MACHINE_SECOND, 2),
    sending_out_usd: round(gb * EGRESS_GB, 2),
    // A bucket in between, for three days at most.
    bucket_usd: round(slides * WRITE + (gb * STORE_GB_MONTH) / 10, 2),
  };
}

const round = (n, digits = 1) => Number(n.toFixed(digits));
const lines = (f) => readFileSync(f, "utf8").split("\n").filter(Boolean);
const files = (dir, end) =>
  readdirSync(dir, { recursive: true, withFileTypes: true })
    .filter((f) => f.isFile() && f.name.endsWith(end))
    .map((f) => join(f.parentPath, f.name));

/** Add up what the machines left in `dir`. `tasks` are Cloud Run's own records
 * of them, `asked` the slides sent and `all` the catalog's size. */
export function results(dir, { tasks, asked, all }) {
  const machineReports = files(join(dir, "reports"), ".json").map((f) => JSON.parse(readFileSync(f, "utf8")));
  const slides = files(join(dir, "reports"), ".jsonl").flatMap((f) => lines(f).map((l) => JSON.parse(l)));
  const packs = files(join(dir, "packs"), ".pack");
  const sum = (list, f) => list.reduce((n, x) => n + (f(x) ?? 0), 0);
  const made = sum(machineReports, (m) => m.made);
  const working = sum(machineReports, (m) => m.seconds);
  const billed = sum(tasks, (t) => {
    const { startTime, completionTime } = t.status ?? {};
    return startTime && completionTime ? Math.max(60, (Date.parse(completionTime) - Date.parse(startTime)) / 1000) : 0;
  });
  const megabytes = sum(slides, (s) => s.bytes) / 1e6;
  return {
    asked,
    whole_packs: packs.filter(whole).length,
    broken_packs: packs.filter((p) => !whole(p)).length,
    errors: slides.filter((s) => s.error).map((s) => ({ image: s.image, error: s.error })),
    with_blank_tiles: slides.filter((s) => s.damaged).length,
    megabytes: Math.round(megabytes),
    received_mb: sum(machineReports, (m) => m.received_mb),
    machine_seconds_working: round(working),
    machine_seconds_billed: Math.round(billed),
    compute_usd: round(billed * MACHINE_SECOND, 3),
    seconds_per_slide: made ? round(working / made, 3) : null,
    cpu_seconds_per_slide: made ? round(sum(machineReports, (m) => m.cpu_seconds) / made, 2) : null,
    peak_mb: Math.max(0, ...machineReports.map((m) => m.peak_mb)),
    machines: machineReports,
    whole_catalog: made ? wholeCatalog({ slides: all, secondsPerSlide: working / made, mbPerSlide: megabytes / made }) : null,
  };
}

const bucket = (gcloud) => `gs://${gcloud.project}-${NAME}`;

function remove(gcloud, o) {
  say("Removing what the trial made");
  const left = [];
  const last = (x) => (x.metadata?.name ?? x.name ?? "").split("/").at(-1);
  const gone = (what, name, del, look) => {
    gcloud.run(del, { may_fail: true });
    if ((gcloud.run(look) ?? []).some((x) => last(x) === name)) left.push(what);
  };
  const region = `--region=${o.region}`;
  const location = `--location=${o.region}`;
  gone("the Cloud Run job", NAME, ["run", "jobs", "delete", NAME, region], ["run", "jobs", "list", region]);
  gone("the image repository", NAME, ["artifacts", "repositories", "delete", NAME, location], ["artifacts", "repositories", "list", location]);
  gone("the bucket", bucket(gcloud).slice(5), ["storage", "rm", "--recursive", bucket(gcloud)], ["storage", "buckets", "list"]);
  if (left.length) throw new Error(`STILL THERE, and may cost money: ${left.join(", ")} (${NAME} in ${gcloud.project}). Run --remove again.`);
  say("Nothing is left");
}

async function trial(gcloud, o, work) {
  const list = join(work, "all.tsv");
  execFileSync(process.execPath, [join(ROOT, "deploy/cloudflare/scripts/warm-catalog.mjs"), "--slide-list", list], { stdio: "inherit" });
  const all = lines(list);
  // The list is in a mixed order, so its start is a fair sample.
  const some = all.slice(0, o.slides);
  writeFileSync(join(work, "slides.tsv"), some.map((l) => `${l}\n`).join(""));

  say(`Setting up in ${o.region}`);
  const to = bucket(gcloud);
  gcloud.run([
    "storage", "buckets", "create", to, `--location=${o.region}`,
    "--uniform-bucket-level-access", "--public-access-prevention", "--soft-delete-duration=0",
  ]);
  gcloud.run(["storage", "cp", join(work, "slides.tsv"), join(ROOT, "deploy/cloudflare/warm-cloud-run/task.sh"), `${to}/`]);
  gcloud.run([
    "run", "jobs", "create", NAME, `--region=${o.region}`, `--image=${passOn(gcloud, NAME, o)}`,
    "--command=bash", "--args=/work/task.sh", `--set-env-vars=WORK=/work,SLIDES=${o.atOnce}`,
    `--tasks=${o.machines}`, `--parallelism=${o.machines}`, `--max-retries=${RETRIES}`, `--task-timeout=${TIMEOUT}s`,
    `--cpu=${CPU}`, `--memory=${MEMORY_GB}Gi`,
    `--add-volume=name=work,type=cloud-storage,bucket=${to.slice(5)},mount-options=uid=${IMAGE_USER};gid=${IMAGE_USER}`,
    "--add-volume-mount=volume=work,mount-path=/work",
  ]);

  say(`${some.length} slides on ${o.machines} machines`);
  const execution = gcloud.run(["run", "jobs", "execute", NAME, `--region=${o.region}`, "--async"]).metadata.name;
  const began = Date.now();
  let state;
  // Asked now and then instead of `--wait`, so that Ctrl-C is heard.
  for (;;) {
    await sleep(10_000);
    state = gcloud.run(["run", "jobs", "executions", "describe", execution, `--region=${o.region}`]).status ?? {};
    say(`${state.runningCount ?? 0} running, ${state.succeededCount ?? 0} done, ${state.failedCount ?? 0} failed`);
    if (state.completionTime) break;
    if (Date.now() - began > (TIMEOUT * (RETRIES + 1) + 300) * 1000) throw new Error("the job did not end in time");
  }
  const tasks = gcloud.run(["run", "jobs", "executions", "tasks", "list", `--execution=${execution}`, `--region=${o.region}`]) ?? [];

  say("Fetching the packs to check them");
  const dir = o.keep ? resolve(o.keep) : join(work, "made");
  for (const part of ["reports", "packs"]) {
    mkdirSync(join(dir, part), { recursive: true });
    // A machine that failed at once leaves nothing to copy.
    gcloud.run(["storage", "cp", "--recursive", `${to}/${part}`, dir], { may_fail: true });
  }
  const seconds = (Date.parse(state.completionTime) - Date.parse(state.startTime)) / 1000;
  const failed = state.failedCount ?? 0;
  if (failed) {
    // The messages, while the job is still there.
    const log = gcloud.run(["logging", "read", `resource.type="cloud_run_job" AND resource.labels.job_name="${NAME}"`, "--limit=40"], { may_fail: true }) ?? [];
    for (const l of log.reverse()) if (l.textPayload) console.error(l.textPayload);
  }
  return { machines_failed: failed, seconds_from_start_to_end: Math.round(seconds), ...results(dir, { tasks, asked: some.length, all: all.length }) };
}

async function main() {
  const { values: v } = parseArgs({
    options: {
      run: { type: "boolean" }, remove: { type: "boolean" }, login: { type: "boolean" },
      project: { type: "string" }, out: { type: "string" }, keep: { type: "string" },
      region: { type: "string", default: "us-east4" },
      image: { type: "string", default: "patina-server:latest" },
      slides: { type: "string", default: "100" },
      machines: { type: "string", default: "4" },
      "at-once": { type: "string", default: "12" },
    },
  });
  const o = { ...v, slides: Number(v.slides), machines: Number(v.machines), atOnce: Number(v["at-once"]) };
  for (const n of ["slides", "machines", "atOnce"]) {
    if (!Number.isInteger(o[n]) || o[n] < 1) throw new Error(`${n} must be a whole number above 0`);
  }
  if (!o.run && !o.remove) {
    const [likely, most] = trialCost(o);
    console.log(`This would, in ${o.region}:
  1. make a private bucket and a Cloud Run job from ${o.image};
  2. prepare ${o.slides} public slides on ${o.machines} machines of ${CPU} CPUs and ${MEMORY_GB} GB;
  3. fetch the packs here and check that each is whole;
  4. remove everything it made. Nothing goes to the live site.
It costs about $${likely.toFixed(2)}, and at most $${most.toFixed(2)}, at list prices.
Nothing was done. Add --run to do it, with the owner's OK.`);
    return;
  }
  const work = mkdtempSync(join(tmpdir(), "patina-warm-"));
  process.on("exit", () => rmSync(work, { recursive: true, force: true }));
  const result = await cleanly(o, remove, (gcloud) => trial(gcloud, o, work));
  if (!result) return;
  const text = JSON.stringify(result, null, 2);
  if (o.out) writeFileSync(o.out, `${text}\n`);
  console.log(text);
  if (result.whole_packs < result.asked) process.exitCode = 1;
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main().catch((e) => {
    console.error(e.message);
    process.exitCode = 1;
  });
}
