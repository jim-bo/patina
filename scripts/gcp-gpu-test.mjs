#!/usr/bin/env node
// Does Patina work on an NVIDIA GPU? Rents one for a few minutes on Google
// Cloud Run, runs scripts/gpu-test.sh there, and removes everything.
//
//   node scripts/gcp-gpu-test.mjs                 say what would happen and the
//                                                 most it could cost; touch nothing
//   node scripts/gcp-gpu-test.mjs --run --programs DIR --out DIR
//                                                 do it, then remove everything
//     --networks-only                             the same without the training
//     --openmidnight DIR                          instead, the published training
//                                                 recipe, on a larger GPU: DIR is
//                                                 a copy of its code
//   node scripts/gcp-gpu-test.mjs --remove        only remove what a run made
//
// --run COSTS MONEY: ask the owner first. Only the public slides in
// guides/slides are used.
//
// DIR of --programs holds patina-server and device_check, and the tests of
// patina-analysis as analysis_tests, built with
//   CUDA_COMPUTE_CAP=80 cargo build --release -p patina-server \
//     --features cuda --bin patina-server --example device_check
//   CUDA_COMPUTE_CAP=80 cargo test --release -p patina-analysis --lib \
//     --features cuda --no-run
// With --openmidnight it holds patina-server and embed_image (an example of
// patina-analysis), built the same way.
//
// Options: --region  --minutes 40 (it is stopped after that)
//          --login --project ID  as in scripts/gcp-tile-test.mjs, which also
//          says how the key is kept
import { spawnSync } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { parseArgs } from "node:util";
import { ROOT, cleanly, say, sleep } from "./gcp.mjs";

const NAME = "patina-gpu-test";
// List prices a second, read 2026-12-25: https://cloud.google.com/run/pricing
// (jobs, tier 1; GPUs without zonal redundancy).
const COMPUTERS = {
  small: { name: "an NVIDIA L4", gpu: "nvidia-l4", price: 0.0001867, cpu: 8, memory: 32, region: "us-east4" },
  // Files are kept in memory there (4 GB for each processor, at most), and the state of a ViT-g takes 20 GB.
  large: { name: "an NVIDIA RTX PRO 6000", gpu: "nvidia-rtx-pro-6000", price: 0.00036522, cpu: 30, memory: 120, region: "us-central1" },
};
const second = (c) => c.price + c.cpu * 0.000018 + c.memory * 0.000002;

const SLIDES = [
  ["demo-slide-1.svs", "artery-1", "GTEX-1HBPI", "artery", "no"],
  ["artery-he.ome.tif", "artery-2", "GTEX-1MJK2", "artery", "yes"],
  ["pancreas-he.ome.tif", "pancreas-1", "D2025", "pancreas", "no"],
  ["other-patient-he.ome.tif", "pancreas-2", "GTEX-1445S", "pancreas", "yes"],
  ["demo-slide-3.svs", "nerve-1", "GTEX-15D79", "nerve", "no"],
];

const bucket = (gcloud) => `gs://${gcloud.project}-${NAME}`;

function remove(gcloud, o) {
  say("Removing what the test made");
  const where = `--region=${o.region}`;
  const list = ["run", "jobs", "executions", "list", `--job=${NAME}`, where];
  for (const e of gcloud.run(list, { may_fail: true }) ?? []) {
    if (e.status?.completionTime) continue;
    gcloud.run(["run", "jobs", "executions", "cancel", e.metadata.name, where], { may_fail: true });
  }
  gcloud.run(["run", "jobs", "delete", NAME, where], { may_fail: true });
  gcloud.run(["storage", "rm", "--recursive", bucket(gcloud)], { may_fail: true });
  const left = [];
  const jobs = gcloud.run(["run", "jobs", "list", where]) ?? [];
  if (jobs.some((j) => j.metadata.name === NAME)) left.push("the job");
  const buckets = gcloud.run(["storage", "buckets", "list"]) ?? [];
  if (buckets.some((b) => `gs://${b.name}` === bucket(gcloud))) left.push("the bucket");
  if (left.length) {
    throw new Error(`STILL THERE, and may cost money: ${left.join(", ")} (${NAME} in ${gcloud.project}). Run --remove again.`);
  }
  say("Nothing is left");
}

async function rent(gcloud, o) {
  const b = bucket(gcloud);
  const where = `--region=${o.region}`;
  mkdirSync(o.out, { recursive: true });
  const list = SLIDES.map(([file, id, patient, group, held]) => [file, id, patient, group, "public", held].join(","));
  writeFileSync(join(o.out, "list.csv"), `uri,id,patient,group,data,held_out\n${list.join("\n")}\n`);

  say(`Copying to a private bucket in ${o.region}`);
  gcloud.run(["storage", "buckets", "create", b, `--location=${o.region}`, "--uniform-bucket-level-access", "--public-access-prevention"]);
  const slides = SLIDES.map(([file]) => join(ROOT, "guides/slides", file));
  gcloud.run(["storage", "cp", join(o.out, "list.csv"), ...slides, `${b}/in/slides/`]);
  const training = ["patina_tiles.py", ...(o.openmidnight ? ["train_openmidnight.py", "published.py", "plain_xformers.py"] : ["train_dino.py"])];
  gcloud.run(["storage", "cp", ...training.map((f) => join(ROOT, "training", f)), `${b}/in/training/`]);
  const script = o.openmidnight ? "openmidnight-gpu-test.sh" : "gpu-test.sh";
  const programs = (o.openmidnight ? ["patina-server", "embed_image"] : ["patina-server", "device_check", "analysis_tests"])
    .map((p) => join(o.programs, p));
  if (o.openmidnight) {
    const tar = join(o.out, "openmidnight.tar");
    const r = spawnSync("git", ["-C", o.openmidnight, "archive", "-o", tar, "HEAD", "dinov2"], { encoding: "utf8" });
    if (r.status !== 0) throw new Error(`git archive: ${r.stderr}`);
    programs.push(tar, join(ROOT, "scripts/openmidnight-gpu-test.txt"));
  }
  gcloud.run(["storage", "cp", ...programs, join(ROOT, "scripts", script), `${b}/in/`]);

  gcloud.run([
    "run", "jobs", "create", NAME, where, "--image=docker.io/library/ubuntu:24.04",
    "--command=bash",
    `--args=-c,mkdir -p /work/out && bash /work/in/${script}${o["networks-only"] ? " networks" : ""}`,
    "--gpu=1", `--gpu-type=${o.computer.gpu}`, "--no-gpu-zonal-redundancy",
    `--cpu=${o.computer.cpu}`, `--memory=${o.computer.memory}Gi`,
    "--tasks=1", "--max-retries=0", `--task-timeout=${o.minutes}m`,
    `--add-volume=name=work,type=cloud-storage,bucket=${b.slice("gs://".length)}`,
    "--add-volume-mount=volume=work,mount-path=/work",
    ...(gcloud.account ? [`--service-account=${gcloud.account}`] : []),
  ]);
  const execution = gcloud.run(["run", "jobs", "execute", NAME, where, "--async"]).metadata.name;
  say("Started");
  const until = Date.now() + (o.minutes + 15) * 60_000;
  let status = {};
  while (!status.completionTime && Date.now() < until) {
    await sleep(20_000);
    const e = gcloud.run(["run", "jobs", "executions", "describe", execution, where], { may_fail: true });
    status = e?.status ?? status;
  }
  gcloud.run(["storage", "cp", "--recursive", `${b}/out/*`, `${o.out}/`], { may_fail: true });
  const at = (time) => (time ? Date.parse(time) : Date.now());
  const seconds = Math.round((at(status.completionTime) - at(status.startTime)) / 1000);
  return {
    succeeded: status.succeededCount === 1,
    why: status.conditions?.find((c) => c.type === "Completed")?.message,
    seconds,
    list_price: Number((seconds * second(o.computer)).toFixed(2)),
  };
}

const { values: v } = parseArgs({
  options: {
    run: { type: "boolean" }, remove: { type: "boolean" }, login: { type: "boolean" },
    project: { type: "string" }, programs: { type: "string" }, out: { type: "string" },
    region: { type: "string" }, openmidnight: { type: "string" },
    minutes: { type: "string", default: "40" },
    "networks-only": { type: "boolean" },
  },
});
const computer = v.openmidnight ? COMPUTERS.large : COMPUTERS.small;
const o = { region: computer.region, ...v, computer, minutes: Number(v.minutes) };
try {
  if (!Number.isInteger(o.minutes) || o.minutes < 1 || o.minutes > 60) throw new Error("--minutes is a whole number from 1 to 60");
  if (o.run && !(o.programs && o.out)) throw new Error("--run needs --programs and --out");
  if (o.run || o.remove) {
    if (o.run) Object.assign(o, { programs: resolve(o.programs), out: resolve(o.out) });
    const result = await cleanly(o, remove, (gcloud) => rent(gcloud, o));
    if (result) console.log(JSON.stringify(result, null, 2));
  } else {
    console.log(`This would, in ${o.region}:
  1. copy Patina, five small public slides and the training program to a private bucket;
  2. run ${o.openmidnight ? "a few hundred steps of the OpenMidnight recipe" : `cell detection${o["networks-only"] ? " and embedding" : ", embedding and a short training"}`} on ${o.computer.name};
  3. fetch the results and remove everything it made.
It is stopped after ${o.minutes} minutes and costs at most about $${(o.minutes * 60 * second(o.computer)).toFixed(2)} at list prices.
Nothing was done. Add --run to do it, with the owner's OK.`);
  }
} catch (e) {
  console.error(e.message);
  process.exitCode = 1;
}
