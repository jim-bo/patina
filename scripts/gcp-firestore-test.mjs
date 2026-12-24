#!/usr/bin/env node
// Does the server's storage work on Firestore itself, and how fast is it?
// (planning/google-cloud.md, step 3d.) The tests of crates/patina-server/
// tests/records.rs that run on MongoDB in CI, run on Google Cloud: in a Cloud
// Run job beside a Firestore database, with large files in a bucket.
//
//   node scripts/gcp-firestore-test.mjs             say what would happen and the
//                                                   most it could cost; touch nothing
//   node scripts/gcp-firestore-test.mjs --run       do it, then remove everything
//   node scripts/gcp-firestore-test.mjs --remove    only remove what a run made
//
// --run COSTS MONEY: ask the owner first. The records are the tests' own, made
// up; no slide and no person's data goes to Google.
//
// Options: --region us-east4  --out FILE.json  --log FILE.txt (all tests' output)
//          --login  use the gcloud sign-in already here (Cloud Shell), not a key
//          --project ID  needed with --login
//
// The Google key is handled as in scripts/gcp-tile-test.mjs. The project needs
// run, storage and firestore (.googleapis.com) switched on, and the key's
// account, which the job runs as too, the role "Cloud Datastore Owner"
// (roles/datastore.owner) beside those of the other scripts.
//
// It builds the tests here, on Linux x86-64, and runs them in Ubuntu 24.04, so
// build on that or something older.
import { execFileSync } from "node:child_process";
import { randomBytes } from "node:crypto";
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { rootCertificates } from "node:tls";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";
import { ROOT, cleanly, say, sleep } from "./gcp.mjs";

const NAME = "patina-firestore-test";
const CPU = 2;
const MEMORY_GB = 4;
/** The job is stopped after this, so nothing can run on unseen. */
const TIMEOUT = 1800;
// List prices, read 2026-12-24: https://cloud.google.com/run/pricing (jobs) and
// https://cloud.google.com/firestore/enterprise/pricing. The free daily
// allowance, 50,000 reads and 40,000 writes, is left out.
const MACHINE_SECOND = CPU * 0.000018 + MEMORY_GB * 0.000002;
const READ = 0.05 / 1e6;
const WRITE = 0.26 / 1e6;
/** Far more than the tests ask for: they make a few thousand changes. */
const UNITS = 1e6;

/** The most a run can cost in dollars. */
export const mostItCosts = () => TIMEOUT * MACHINE_SECOND + UNITS * (READ + WRITE);

/** The database's address, for a server that signs in as its own account. */
export function address({ uid, locationId }, name) {
  if (!uid || !locationId) throw new Error("Firestore did not say where the database is");
  return (
    `mongodb://${uid}.${locationId}.firestore.goog:443/${name}?loadBalanced=true&tls=true&retryWrites=false` +
    "&authMechanism=MONGODB-OIDC&authMechanismProperties=ENVIRONMENT:gcp,TOKEN_RESOURCE:FIRESTORE"
  );
}

/** What the job does. It leaves its output in the bucket, mounted at $WORK. */
export const TASK = `set -u
work=\${WORK:-/work}
here=$(mktemp -d)
cp "$work/tests" "$here/tests"
chmod +x "$here/tests"
export SSL_CERT_FILE=$work/roots.pem
cd "$here"
# First, because it times a server's first start too.
timeout 900 ./tests records::mongodb::how_long_things_take --exact --ignored --nocapture > out.txt 2>&1
echo "== tests" >> out.txt
# Not captured, so that a reason is kept even if another test never ends.
timeout 720 ./tests records::mongodb:: --test-threads=8 --nocapture >> out.txt 2>&1
echo "exit $?" >> out.txt
cp out.txt "$work/out.txt"
`;

/** What the tests' output says. */
export function results(out) {
  const [first, tests = ""] = out.split("== tests\n");
  // Counted one by one: there is no sum when they are stopped halfway.
  const ended = (how) => [...tests.matchAll(new RegExp(`^test (\\S+) \\.\\.\\. ${how}$`, "gm"))].map((m) => m[1]);
  const failures = ended("FAILED");
  const measured = first.match(/measured (\{.*\})/)?.[1];
  return {
    finished: /^test result: /m.test(tests),
    passed: ended("ok").length,
    failed: failures.length,
    failures,
    measured: measured ? JSON.parse(measured) : null,
  };
}

const bucket = (gcloud) => `gs://${gcloud.project}-${NAME}`;
const last = (x) => (x.metadata?.name ?? x.name ?? "").split("/").at(-1);

function remove(gcloud, o) {
  say("Removing what the test made");
  const left = [];
  const region = `--region=${o.region}`;
  const databases = () =>
    (gcloud.run(["firestore", "databases", "list"], { may_fail: true }) ?? []).map(last).filter((n) => n.startsWith(`${NAME}-`));
  gcloud.run(["run", "jobs", "delete", NAME, region], { may_fail: true });
  gcloud.run(["storage", "rm", "--recursive", bucket(gcloud)], { may_fail: true });
  for (const d of databases()) gcloud.run(["firestore", "databases", "delete", `--database=${d}`], { may_fail: true });
  if ((gcloud.run(["run", "jobs", "list", region]) ?? []).some((x) => last(x) === NAME)) left.push("the Cloud Run job");
  if ((gcloud.run(["storage", "buckets", "list"]) ?? []).some((x) => last(x) === bucket(gcloud).slice(5))) left.push("the bucket");
  left.push(...databases().map((d) => `the database ${d}`));
  if (left.length) throw new Error(`STILL THERE, and may cost money: ${left.join(", ")} (${NAME} in ${gcloud.project}). Run --remove again.`);
  say("Nothing is left");
}

/** Build the tests and return the program. */
function build() {
  say("Building the tests");
  const args = ["test", "-p", "patina-server", "--features", "firestore", "--test", "all", "--no-run", "--message-format=json"];
  const env = { ...process.env, CARGO_PROFILE_DEV_DEBUG: "0" };
  delete env.GCP_SA_KEY_B64;
  const said = execFileSync("cargo", args, { cwd: ROOT, env, encoding: "utf8", maxBuffer: 1e9, stdio: ["ignore", "pipe", "inherit"] });
  const programs = said.split("\n").filter((l) => l.startsWith("{")).map((l) => JSON.parse(l)).filter((m) => m.executable && m.target?.name === "all");
  if (!programs.length) throw new Error("cargo did not say where the tests are");
  return programs.at(-1).executable;
}

async function test(gcloud, o, work, program) {
  say(`Setting up in ${o.region}`);
  const to = bucket(gcloud);
  // A deleted database's name can't be used again at once.
  const name = `${NAME}-${randomBytes(3).toString("hex")}`;
  gcloud.run([
    "firestore", "databases", "create", `--database=${name}`, `--location=${o.region}`,
    "--edition=enterprise", "--enable-mongodb-compatible-data-access",
  ]);
  const database = gcloud.run(["firestore", "databases", "describe", `--database=${name}`]);
  gcloud.run([
    "storage", "buckets", "create", to, `--location=${o.region}`,
    "--uniform-bucket-level-access", "--public-access-prevention", "--soft-delete-duration=0",
  ]);
  // Google's certificates are signed by one of these; the bare image has none.
  writeFileSync(join(work, "roots.pem"), `${rootCertificates.join("\n")}\n`);
  writeFileSync(join(work, "task.sh"), TASK);
  gcloud.run(["storage", "cp", program, `${to}/tests`]);
  gcloud.run(["storage", "cp", join(work, "roots.pem"), join(work, "task.sh"), `${to}/`]);
  // The address has commas, so another sign separates the variables.
  const env = { PATINA_TEST_MONGODB: address(database, name), PATINA_TEST_DATABASE: name, PATINA_TEST_FILES: `${to}/files` };
  gcloud.run([
    "run", "jobs", "create", NAME, `--region=${o.region}`, "--image=docker.io/library/ubuntu:24.04",
    "--command=bash", "--args=/work/task.sh",
    `--set-env-vars=^;^${Object.entries(env).map(([k, v]) => `${k}=${v}`).join(";")}`,
    "--tasks=1", "--max-retries=0", `--task-timeout=${TIMEOUT}s`, `--cpu=${CPU}`, `--memory=${MEMORY_GB}Gi`,
    ...(gcloud.account ? [`--service-account=${gcloud.account}`] : []),
    `--add-volume=name=work,type=cloud-storage,bucket=${to.slice(5)}`, "--add-volume-mount=volume=work,mount-path=/work",
  ]);

  say("Running the tests");
  const execution = gcloud.run(["run", "jobs", "execute", NAME, `--region=${o.region}`, "--async"]).metadata.name;
  const began = Date.now();
  let state;
  // Asked now and then instead of `--wait`, so that Ctrl-C is heard.
  for (;;) {
    await sleep(o.every);
    state = gcloud.run(["run", "jobs", "executions", "describe", execution, `--region=${o.region}`]).status ?? {};
    if (state.completionTime) break;
    if (Date.now() - began > (TIMEOUT + 300) * 1000) throw new Error("the job did not end in time");
  }
  const seconds = Math.round((Date.parse(state.completionTime) - Date.parse(state.startTime)) / 1000);
  const file = join(work, "out.txt");
  gcloud.run(["storage", "cp", `${to}/out.txt`, file], { may_fail: true });
  if (!existsSync(file)) {
    // The messages, while the job is still there.
    const log = gcloud.run(["logging", "read", `resource.type="cloud_run_job" AND resource.labels.job_name="${NAME}"`, "--limit=40"], { may_fail: true }) ?? [];
    for (const l of log.reverse()) if (l.textPayload) console.error(l.textPayload);
    throw new Error("the job left no results");
  }
  const out = readFileSync(file, "utf8");
  if (o.log) writeFileSync(o.log, out);
  const r = results(out);
  // Without a file to look in, what went wrong would be gone with the bucket.
  if ((r.failed || !r.finished) && !o.log) console.error(out);
  return { region: o.region, job_seconds: seconds, ...r };
}

async function main() {
  const { values: v } = parseArgs({
    options: {
      run: { type: "boolean" }, remove: { type: "boolean" }, login: { type: "boolean" },
      project: { type: "string" }, out: { type: "string" }, log: { type: "string" },
      region: { type: "string", default: "us-east4" },
      // For the script's own test.
      program: { type: "string" }, every: { type: "string", default: "10000" },
    },
  });
  const o = { ...v, every: Number(v.every) };
  if (!o.run && !o.remove) {
    console.log(`This would, in ${o.region}:
  1. build the server's storage tests here;
  2. make a Firestore database, a private bucket and a Cloud Run job;
  3. run the tests on them, with made-up records, and time a few things;
  4. remove everything it made.
It takes about 15 minutes, stops the job after ${TIMEOUT / 60}, and costs at most about $${mostItCosts().toFixed(2)} at list prices.
Nothing was done. Add --run to do it, with the owner's OK.`);
    return;
  }
  const work = mkdtempSync(join(tmpdir(), "patina-firestore-"));
  process.on("exit", () => rmSync(work, { recursive: true, force: true }));
  // Before anything is made that costs money.
  const program = o.remove ? null : (o.program ?? build());
  const result = await cleanly(o, remove, (gcloud) => test(gcloud, o, work, program));
  if (!result) return;
  const text = JSON.stringify(result, null, 2);
  if (o.out) writeFileSync(o.out, `${text}\n`);
  console.log(text);
  if (!result.finished || result.failed) process.exitCode = 1;
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main().catch((e) => {
    console.error(e.message);
    process.exitCode = 1;
  });
}
