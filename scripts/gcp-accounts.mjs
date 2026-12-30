#!/usr/bin/env node
// The accounts server behind patina.bio (docs/view-only.md, "Accounts"): a
// Patina server on Cloud Run that keeps signed-in people's projects, its
// records in Firestore and its files in a bucket. Unlike the trials it stays.
//
//   node scripts/gcp-accounts.mjs            say what would happen and what it
//                                            could cost; touch nothing
//   node scripts/gcp-accounts.mjs --run      set it up, or bring it up to date
//   node scripts/gcp-accounts.mjs --stop     take the server away and keep the
//                                            projects; --run brings it back
//
// --run COSTS MONEY every month: ask the owner first.
//
// Options for --run:
//   --settings FILE   who signs in and where, as below. Keep it out of the
//                     repository, which is public: it names institutions
//   --name patina-accounts   give a copy for staging another name
//   --region us-east4  --login  --project ID   as in gcp-server-trial.mjs
//   --models DIR      detection models that are here already
//
// The settings, in JSON:
//   { "site": "https://patina.bio",
//     "issuer": "https://TENANT.us.auth0.com/", "client_id": "...",
//     "allowed_emails": ["@hospital.org", "jo@example.com"],
//     "help": "To add your institution, write to ...",
//     "detection": { "max_area_mm2": 2, "runs_per_day": 10, "runs_per_day_everyone": 50,
//       "whole_slide": { "max_tissue_mm2": 100, "runs_per_day": 2, "runs_per_day_everyone": 3 } } }
// "detection" lets people find cells in their own projects: each run gets a
// machine of its own for a minute or so, and with "whole_slide", which may be
// left out, a whole slide gets up to 19 of them for ten minutes or so. Without
// "detection" nobody can, and it costs nothing.
// The provider's client secret is in PATINA_OIDC_SECRET, needed the first time
// and to change it. The secret shared with the Worker is made here. Neither is
// printed.
//
// The project needs run, storage, firestore, secretmanager and iam
// (.googleapis.com) switched on; the key's account needs, beside the roles of
// gcp-firestore-test.mjs, "Secret Manager Admin" and "Cloud Run Admin".
//
// The server does not run as that account but as one of its own, NAME-run,
// which is given its own secrets, bucket, database and cells job and nothing
// else in the project. Making it, and giving it the database, takes rights a
// key for setting up seldom has: the script then prints the three commands
// for the project's owner, who runs them once.
import { execFileSync } from "node:child_process";
import { createHash, randomBytes } from "node:crypto";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { rootCertificates } from "node:tls";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";
import { address } from "./gcp-firestore-test.mjs";
import { build, messages, runJob } from "./gcp-server-trial.mjs";
import { ROOT, google, say } from "./gcp.mjs";

const CPU = 1;
const MEMORY_GB = 2;
/** The sign-in provider's id, the Worker's ACCOUNTS_PROVIDER. */
const PROVIDER = "auth0";
// List prices, read 2026-12-24: https://cloud.google.com/run/pricing
const SECOND = CPU * 0.000024 + MEMORY_GB * 0.0000025;

/** The most the one copy can cost in a month, busy day and night. */
export const mostAMonth = () => 31 * 86400 * SECOND;

/** The machine that finds the cells of one run. Four CPUs do 2 mm² in about
 * 160 seconds on H&E and 75 on 19 channels, in 1.3 GB, and Google charges for a
 * minute at least. A share of a whole slide with 36 channels takes 3 GB, its
 * cache included, and for moments over 4 (issue 543). */
const CELLS = { cpu: 4, memory_gb: 8, most_seconds: 300 };
const MODELS = ["stardist-he", "stardist-fluo"];
// The same page's prices for jobs, read 2026-12-25.
const CELLS_SECOND = CELLS.cpu * 0.000018 + CELLS.memory_gb * 0.000002;

/** What a run costs that takes `seconds`. */
export const aRun = (seconds) => Math.max(60, seconds) * CELLS_SECOND;
/** The most that finding cells can cost in a month: every run of every day
 * used, and each stopped for taking too long. */
export const mostCellsAMonth = (d) => 31 * d.runs_per_day_everyone * aRun(CELLS.most_seconds);

/** Whole slides are shared by machines like that one, each with about this
 * many tiles, and stopped after twice the time they should take
 * (crates/patina-server/src/cloud_run.rs). The tiles are those of H&E, at
 * 0.25 µm per pixel; a fluorescence slide has a quarter as many. */
const SHARE = { tiles: 600, most: 40, least_seconds: 1200, tile_mm2: 0.0092 };

/** What a whole slide costs with so much tissue: a second a tile at most, and
 * a machine's start; or, for the worst, each machine stopped for taking too
 * long. */
export function aWholeSlide(mm2, worst = false) {
  const tiles = mm2 / SHARE.tile_mm2;
  const machines = Math.min(SHARE.most, Math.ceil(tiles / SHARE.tiles));
  return machines * aRun(worst ? Math.max(SHARE.least_seconds, 2 * tiles / machines) : 40 + tiles / machines);
}
/** The most that whole slides can cost in a month, on top. */
export const mostWholeSlidesAMonth = (w, worst = false) => 31 * w.runs_per_day_everyone * aWholeSlide(w.max_tissue_mm2, worst);
const LARGEST = { max_tissue_mm2: 100, runs_per_day_everyone: 3 };

/** The parts of the settings that are missing or wrong. */
export function check(s) {
  const wrong = ["site", "issuer", "client_id"].filter((k) => typeof s[k] !== "string" || !s[k]);
  for (const k of ["site", "issuer"]) if (!wrong.includes(k) && !/^https:\/\/[^/]+\/?$/.test(s[k])) wrong.push(k);
  // An empty list would let everyone in.
  if (!Array.isArray(s.allowed_emails) || !s.allowed_emails.length || !s.allowed_emails.every((a) => /^[^\s@]*@[^\s@]+\.[^\s@]+$/.test(a))) wrong.push("allowed_emails");
  // Each has to be there: without a limit the bill has none.
  if (s.detection && !["max_area_mm2", "runs_per_day", "runs_per_day_everyone"].every((k) => s.detection[k] > 0)) wrong.push("detection");
  const whole = s.detection?.whole_slide;
  if (whole && !["max_tissue_mm2", "runs_per_day", "runs_per_day_everyone"].every((k) => whole[k] > 0)) wrong.push("detection.whole_slide");
  if (wrong.length) throw new Error(`The settings file needs a right value for: ${wrong.join(", ")}`);
  return s;
}

/** The server's settings. TOML's strings and lists are written as JSON's. */
export function serverToml(s, { database, name, files, prefixes, cells }) {
  const d = s.detection;
  const q = JSON.stringify;
  return `[server]
public_url = ${q(s.site.replace(/\/$/, ""))}
trusted_proxy = "worker"
proxy_secret_file = "/secrets/proxy/value"

[database]
backend = "firestore"
address = ${q(database)}
name = ${q(name)}
files = ${q(files)}

[slides]
sources = "catalog"
allowed_prefixes = ${q(prefixes)}

[phi]
# Slides come from the public catalog; keep in-process background checks off
# so CPU throttling between requests can never stall a server job.
check_on_add = false

[limits]
max_request_mb = ${d ? 32 : 8}
max_features_per_slide = 20000
max_vertices_per_feature = 5000
max_annotation_mb_per_user = 50
max_projects_per_user = 5
max_revisions_per_slide = 50
personal_groups = true
# Projects nobody opened for this long are deleted, when the server next starts.
idle_days = 90
analysis_admins_only = true

[limits.rate]
api_per_sec = 20
api_burst = 60

[[auth.oidc]]
id = "${PROVIDER}"
issuer = ${q(s.issuer)}
client_id = ${q(s.client_id)}
client_secret_file = "/secrets/oidc/value"
username_claim = "email"
one_account_per_email = true
signed_out_url = ${q(new URL("/app/", s.site).href)}
allowed_emails = ${q(s.allowed_emails)}
allowed_emails_help = ${q(s.help ?? "")}
${
  d
    ? `
[limits.detection]
max_area_mm2 = ${d.max_area_mm2}
runs_per_day = ${d.runs_per_day}
runs_per_day_everyone = ${d.runs_per_day_everyone}
${
  d.whole_slide
    ? `
[limits.detection.whole_slide]
max_tissue_mm2 = ${d.whole_slide.max_tissue_mm2}
runs_per_day = ${d.whole_slide.runs_per_day}
runs_per_day_everyone = ${d.whole_slide.runs_per_day_everyone}
`
    : ""
}
[jobs]
token_file = "/secrets/jobs/value"

[jobs.cloud_run]
job = ${q(cells)}
`
    : ""
}`;
}

/** The public buckets that the site's catalog is in. */
function catalogBuckets(work) {
  const uris = join(work, "uris");
  execFileSync("python3", [join(ROOT, "deploy/cloudflare/scripts/catalog.py"), join(work, "catalog"), "--uris", uris]);
  return [...new Set(readFileSync(uris, "utf8").trim().split("\n").map((u) => /^s3:\/\/[^/]+\//.exec(u)?.[0]))].filter(Boolean).sort();
}

/** On Cloud Run the files a server writes count as its memory, so the slides
 * it streams keep little on disk. Fewer pools let memory go back sooner. */
export const LITTLE_MEMORY = "--set-env-vars=PATINA_STREAM_CACHE_GB=0.25,MALLOC_ARENA_MAX=2";

const START = `set -eu
cp "/work/$1" /tmp/patina-server
chmod +x /tmp/patina-server
export SSL_CERT_FILE=/work/roots.pem
settings="/work/$2"
shift 2
exec /tmp/patina-server --data /tmp/data --config "$settings" "$@"
`;

/** Runs on the machine that finds the cells of one run. */
const FIND_CELLS = `set -eu
cp "/work/$1" /tmp/patina-server
chmod +x /tmp/patina-server
export SSL_CERT_FILE=/work/roots.pem
exec /tmp/patina-server worker exec
`;

/** Put the detection models in the bucket, from `folder` or where their
 * authors publish them, with the checks of the server's own download. */
async function models(gcloud, work, bucket, folder) {
  const { models: all } = JSON.parse(readFileSync(join(ROOT, "crates/patina-analysis/src/catalogue.json"), "utf8"));
  for (const m of all.filter((m) => MODELS.includes(m.name))) {
    const [file] = m.files;
    const card = join(work, `${m.name}.json`);
    // The card goes last, so that it is there only with its weights.
    if (gcloud.run(["storage", "objects", "describe", `gs://${bucket}/models/${m.name}.json`], { may_fail: true })) continue;
    say(`Fetching the model ${m.name}`);
    const bytes = folder ? readFileSync(join(folder, file.name)) : Buffer.from(await (await fetch(file.url)).arrayBuffer());
    if (createHash("sha256").update(bytes).digest("hex") !== file.sha256) throw new Error(`${file.name} is not the file its authors published`);
    writeFileSync(join(work, file.name), bytes);
    writeFileSync(card, JSON.stringify(m.card));
    for (const f of [join(work, file.name), card]) gcloud.run(["storage", "cp", f, `gs://${bucket}/models/`]);
  }
}

/** The database and the private bucket of server `name`, made if they are not
 * there yet. Returns the database's description. */
export function places(gcloud, { name, region }, bucket) {
  const database = () => gcloud.run(["firestore", "databases", "describe", `--database=${name}`], { may_fail: true });
  if (!database()) {
    gcloud.run([
      "firestore", "databases", "create", `--database=${name}`, `--location=${region}`,
      "--edition=enterprise", "--enable-mongodb-compatible-data-access", "--delete-protection",
    ]);
  }
  if (!gcloud.run(["storage", "buckets", "describe", `gs://${bucket}`], { may_fail: true })) {
    gcloud.run(["storage", "buckets", "create", `gs://${bucket}`, `--location=${region}`, "--uniform-bucket-level-access", "--public-access-prevention"]);
  }
  return database();
}

/** The account server `name` runs as, and the cells job with it: its own, so
 * that what the server may do in the project is what is given here and by
 * `give`, whoever set it up. */
export const identity = (project, name) => `${name}-run@${project}.iam.gserviceaccount.com`;

/** What the project's owner runs once when the key may not: make the account,
 * let the key's account deploy with it, and give it the one database. */
export function ownersSteps(gcloud, name) {
  const account = identity(gcloud.project, name);
  const project = `--project=${gcloud.project}`;
  const steps = [`gcloud iam service-accounts create ${name}-run ${project} --display-name="${name}: what the server runs as"`];
  if (gcloud.account) steps.push(`gcloud iam service-accounts add-iam-policy-binding ${account} ${project} --member=serviceAccount:${gcloud.account} --role=roles/iam.serviceAccountUser`);
  for (const [role, condition] of databaseRoles(gcloud.project, name)) steps.push(`gcloud projects add-iam-policy-binding ${gcloud.project} --member=serviceAccount:${account} --role=${role} --condition='${condition}'`);
  return steps.map((s) => `  ${s}`).join("\n");
}

/** What the server needs of its database, each role held to that database:
 * its records, and its indexes, which it makes when it starts. An index's
 * name starts with the database's. */
export function databaseRoles(project, name) {
  const database = `projects/${project}/databases/${name}`;
  return [
    ["roles/datastore.user", `expression=resource.name=="${database}",title=${name}-database`],
    ["roles/datastore.indexAdmin", `expression=resource.name=="${database}" || resource.name.startsWith("${database}/"),title=${name}-indexes`],
  ];
}

/** The server's account, made if it is not there and this sign-in may. The
 * second answer is whether it could be given the database here. */
export function ownAccount(gcloud, name) {
  const account = identity(gcloud.project, name);
  // "there", "missing", or "unknown" where this sign-in may not ask: with the
  // IAM API off, Google refuses the question for an account that exists.
  const state = () => {
    try {
      gcloud.run(["iam", "service-accounts", "describe", account]);
      return "there";
    } catch (e) {
      return /PERMISSION_DENIED|has not been used|is disabled/.test(e.message) && !/NOT_FOUND/.test(e.message) ? "unknown" : "missing";
    }
  };
  if (state() !== "there") {
    gcloud.run(["iam", "service-accounts", "create", `${name}-run`, `--display-name=${name}: what the server runs as`], { may_fail: true });
    const now = state();
    if (now === "missing") {
      throw new Error(`The server runs as an account of its own, ${account}, which is not there, and this sign-in may not make it.
The project's owner runs these once, then run this again:
${ownersSteps(gcloud, name)}`);
    }
    if (now === "unknown") console.error(`This sign-in may not ask whether ${account} is there. Going on: the deploy fails if it is not.`);
  }
  const member = `--member=serviceAccount:${account}`;
  const use = "--role=roles/iam.serviceAccountUser";
  // To deploy with it, and for the server to start its cells job, which runs
  // as the same account. Both may have been given already, project-wide.
  if (gcloud.account) gcloud.run(["iam", "service-accounts", "add-iam-policy-binding", account, `--member=serviceAccount:${gcloud.account}`, use], { may_fail: true });
  gcloud.run(["iam", "service-accounts", "add-iam-policy-binding", account, member, use], { may_fail: true });
  const given = databaseRoles(gcloud.project, name).map(([role, condition]) =>
    gcloud.run(["projects", "add-iam-policy-binding", gcloud.project, member, `--role=${role}`, `--condition=${condition}`], { may_fail: true }),
  );
  return [account, given.every(Boolean)];
}

/** Give `account` what the server reads and writes, and no more: its secrets,
 * its program and models, and the folder of people's files. */
export function give(gcloud, account, bucket, secrets) {
  const member = `--member=serviceAccount:${account}`;
  for (const s of secrets) gcloud.run(["secrets", "add-iam-policy-binding", s, member, "--role=roles/secretmanager.secretAccessor", "--condition=None"]);
  const to = ["storage", "buckets", "add-iam-policy-binding", `gs://${bucket}`, member];
  // Said outright: a policy that holds a condition takes no grant without one.
  gcloud.run([...to, "--role=roles/storage.objectViewer", "--condition=None"]);
  // The program and the settings are in the same bucket: not to be written.
  gcloud.run([...to, "--role=roles/storage.objectUser", `--condition=expression=resource.name.startsWith("projects/_/buckets/${bucket}/objects/files/"),title=files`]);
}

/** Keep `value` as the newest version of secret `name`. */
export function keep(gcloud, work, name, value) {
  const file = join(work, "secret");
  writeFileSync(file, value, { mode: 0o600 });
  try {
    const there = gcloud.run(["secrets", "describe", name], { may_fail: true });
    gcloud.run(there ? ["secrets", "versions", "add", name, `--data-file=${file}`] : ["secrets", "create", name, "--replication-policy=automatic", `--data-file=${file}`]);
  } finally {
    rmSync(file);
  }
}

async function run(gcloud, o, settings, work) {
  const { name } = o;
  const region = `--region=${o.region}`;
  const bucket = `${gcloud.project}-${name}`;
  const program = o.program ?? build();
  const prefixes = catalogBuckets(work);

  say(`Records, files and secrets in ${gcloud.project}, ${o.region}`);
  const database = places(gcloud, o, bucket);
  const cells = settings.detection && `${name}-cells`;
  const has = (secret) => gcloud.run(["secrets", "describe", secret], { may_fail: true });
  if (process.env.PATINA_OIDC_SECRET) keep(gcloud, work, `${name}-oidc`, process.env.PATINA_OIDC_SECRET);
  else if (!has(`${name}-oidc`)) throw new Error("The first time, the provider's client secret has to be in PATINA_OIDC_SECRET");
  if (!has(`${name}-proxy`)) keep(gcloud, work, `${name}-proxy`, randomBytes(32).toString("base64url"));

  if (cells) {
    if (!has(`${name}-jobs`)) keep(gcloud, work, `${name}-jobs`, randomBytes(32).toString("base64url"));
    await models(gcloud, work, bucket, o.models);
  }
  const [account, hasDatabase] = ownAccount(gcloud, name);
  give(gcloud, account, bucket, [`${name}-proxy`, `${name}-oidc`, ...(cells ? [`${name}-jobs`] : [])]);

  // Under names of their own, so a copy of the version before still finds its.
  const toml = serverToml(settings, { database: address(database, name), name, files: `gs://${bucket}/files`, prefixes, cells: `projects/${gcloud.project}/locations/${o.region}/jobs/${cells}` });
  const mark = (data) => createHash("sha256").update(data).digest("hex").slice(0, 12);
  const at = { program: `programs/${mark(readFileSync(program))}`, settings: `settings/${mark(toml)}.toml` };
  writeFileSync(join(work, "server.toml"), toml);
  writeFileSync(join(work, "roots.pem"), `${rootCertificates.join("\n")}\n`);
  writeFileSync(join(work, "start.sh"), START);
  writeFileSync(join(work, "find-cells.sh"), FIND_CELLS);
  gcloud.run(["storage", "cp", program, `gs://${bucket}/${at.program}`]);
  gcloud.run(["storage", "cp", join(work, "server.toml"), `gs://${bucket}/${at.settings}`]);
  gcloud.run(["storage", "cp", join(work, "roots.pem"), join(work, "start.sh"), join(work, "find-cells.sh"), `gs://${bucket}/`]);
  const anyMachine = [
    region, "--image=docker.io/library/ubuntu:24.04", "--command=bash",
    `--service-account=${account}`,
    `--add-volume=name=work,type=cloud-storage,bucket=${bucket},readonly=true`, "--add-volume-mount=volume=work,mount-path=/work",
  ];
  const machine = [
    ...anyMachine, `--cpu=${CPU}`, `--memory=${MEMORY_GB}Gi`, LITTLE_MEMORY,
    `--set-secrets=/secrets/proxy/value=${name}-proxy:latest,/secrets/oidc/value=${name}-oidc:latest${cells ? `,/secrets/jobs/value=${name}-jobs:latest` : ""}`,
  ];
  const start = ["/work/start.sh", at.program, at.settings];

  say("Making the indexes (about five minutes the first time)");
  gcloud.run(["run", "jobs", "delete", name, region], { may_fail: true });
  gcloud.run(["run", "jobs", "create", name, ...machine, "--tasks=1", "--max-retries=0", "--task-timeout=1200s"]);
  try {
    await runJob(gcloud, { ...o, name }, [...start, "user", "list"]);
  } catch (e) {
    if (hasDatabase) throw e;
    throw new Error(`${e.message}
This sign-in could not give ${account} the database. If that is why, the project's owner runs the last two of these once:
${ownersSteps(gcloud, name)}`);
  }
  gcloud.run(["run", "jobs", "delete", name, region]);

  say("Starting the server");
  const service = gcloud.run([
    "run", "deploy", name, ...machine,
    // Google lets every caller through: the server answers only those with
    // the Worker's secret.
    "--allow-unauthenticated", "--port=8080",
    `--args=${[...start, "--addr", "0.0.0.0:8080", "--https-proxy", "--name", "Patina", ...(cells ? ["--models", "/work/models"] : [])].join(",")}`,
    // One copy: several can't share the queue of jobs and the locks yet. It
    // also bounds the bill.
    "--min-instances=0", "--max-instances=1", "--concurrency=200", "--timeout=300", "--cpu-boost",
  ]);
  const { url } = service.status;
  if (cells) {
    // Never tried again: the server tells the person, and each try costs.
    gcloud.run([
      "run", "jobs", "deploy", cells, ...anyMachine, `--cpu=${CELLS.cpu}`, `--memory=${CELLS.memory_gb}Gi`,
      "--tasks=1", "--max-retries=0", `--task-timeout=${CELLS.most_seconds}s`, `--args=/work/find-cells.sh,${at.program}`,
      `--set-env-vars=PATINA_SERVER=${url},PATINA_WORKER_NAME=detect,PATINA_MODELS=/work/models,PATINA_STREAM_CACHE_GB=1`,
      `--set-secrets=PATINA_TOKEN=${name}-jobs:latest,PATINA_PROXY_SECRET=${name}-proxy:latest`,
    ]);
    // The server starts runs of this job and of no other.
    gcloud.run(["run", "jobs", "add-iam-policy-binding", cells, region, `--member=serviceAccount:${account}`, "--role=roles/run.jobsExecutorWithOverrides"]);
  }
  const answers = async (headers) => (await fetch(`${url}/api/v1/server`, { headers, signal: AbortSignal.timeout(120_000) })).status;
  const secret = gcloud.text(["secrets", "versions", "access", "latest", `--secret=${name}-proxy`]);
  const got = [await answers({}), await answers({ "x-patina-proxy-secret": secret, "x-patina-visitor": "192.0.2.1" })];
  if (got.join() !== "403,200") {
    messages(gcloud, "service", name);
    throw new Error(`The server answers ${got[0]} without the Worker's secret and ${got[1]} with it, not 403 and 200`);
  }
  say("It answers, and only to the Worker's secret");
  const given = `gcloud secrets versions access latest --secret=${name}-proxy | npx wrangler`;
  // A site under workers.dev is main's staging copy.
  const steps = new URL(settings.site).hostname.endsWith(".workers.dev")
    ? `on main's staging copy:
  1. set the repository's GitHub variable STAGING_ACCOUNTS_ORIGIN to ${url};
  2. in deploy/cloudflare: ${given} preview secret put ACCOUNTS_SECRET --name main --worker-name patina-staging;
  3. run the Staging workflow on main.`
    : `in deploy/cloudflare:
  1. set ACCOUNTS_ORIGIN to ${url} in wrangler.jsonc;
  2. ${given} secret put ACCOUNTS_SECRET;
  3. deploy the site.`;
  console.log(`
To switch accounts on, ${steps}
At the provider, the address to come back to is ${settings.site.replace(/\/$/, "")}/api/v1/auth/oidc/callback
after signing in, and ${new URL("/app/", settings.site).href} after signing out.`);
}

async function main() {
  const { values: o } = parseArgs({
    options: {
      run: { type: "boolean" }, stop: { type: "boolean" }, login: { type: "boolean" },
      settings: { type: "string" }, project: { type: "string" },
      name: { type: "string", default: "patina-accounts" }, region: { type: "string", default: "us-east4" },
      // For the script's own test.
      models: { type: "string" }, program: { type: "string" }, every: { type: "string", default: "10000" },
    },
  });
  // With "-run" it names an account, and Google takes 30 characters there.
  if (!/^[a-z][a-z0-9-]{3,25}$/.test(o.name)) throw new Error("--name takes 4 to 26 small letters, digits and -");
  if (!o.run && !o.stop) {
    console.log(`This would, in ${o.region}, under the name ${o.name}:
  1. build the server here;
  2. make a Firestore database that can't be deleted by accident, a private
     bucket and two secrets, if they are not there yet;
  3. make the account ${o.name}-run, which can reach those and nothing else;
  4. start one copy of the server on Cloud Run (${CPU} CPU, ${MEMORY_GB} GB) as that account,
     which stops when nobody uses it and answers only patina.bio's Worker.
It stays. Unused it costs about $2 a month. If someone kept it busy day and night,
the machine could cost up to $${mostAMonth().toFixed(0)} a month, and reads and writes come on top.
With "detection" in the settings, finding cells costs $${aRun(60).toFixed(3)} to $${aRun(160).toFixed(3)} a run, and at 50 runs
a day at most $${mostCellsAMonth({ runs_per_day_everyone: 50 }).toFixed(0)} a month on top.
With "whole_slide" as well, a slide with 100 mm² of tissue costs about $${aWholeSlide(100).toFixed(2)}, and one with 400
mm² $${aWholeSlide(400).toFixed(2)}. With 3 of the largest every day that is $${mostWholeSlidesAMonth(LARGEST).toFixed(0)} a month on top, or $${mostWholeSlidesAMonth(LARGEST, true).toFixed(0)} if every
machine were to hang until it is stopped.
Nothing was done. Add --run --settings FILE to do it, with the owner's OK.`);
    return;
  }
  const settings = o.run ? check(JSON.parse(readFileSync(o.settings ?? "", "utf8"))) : null;
  const work = mkdtempSync(join(tmpdir(), "patina-accounts-"));
  const gcloud = google(o);
  process.on("exit", () => {
    rmSync(work, { recursive: true, force: true });
    gcloud.forget();
  });
  for (const s of ["SIGINT", "SIGTERM"]) process.on(s, () => process.exit(130));
  if (o.stop) {
    gcloud.run(["run", "services", "delete", o.name, `--region=${o.region}`]);
    gcloud.run(["run", "jobs", "delete", `${o.name}-cells`, `--region=${o.region}`], { may_fail: true });
    say("The server is gone. The projects are kept in Firestore and the bucket, for about $2 a month.");
    return;
  }
  await run(gcloud, { ...o, every: Number(o.every) }, settings, work);
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main().catch((e) => {
    console.error(e.message);
    process.exitCode = 1;
  });
}
