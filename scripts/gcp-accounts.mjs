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
//
// The settings, in JSON:
//   { "site": "https://patina.bio",
//     "issuer": "https://TENANT.us.auth0.com/", "client_id": "...",
//     "allowed_emails": ["@hospital.org", "jo@example.com"],
//     "help": "To add your institution, write to ..." }
// The provider's client secret is in PATINA_OIDC_SECRET, needed the first time
// and to change it. The secret shared with the Worker is made here. Neither is
// printed.
//
// The project needs run, storage, firestore and secretmanager
// (.googleapis.com) switched on; the key's account needs, beside the roles of
// gcp-firestore-test.mjs, "Secret Manager Admin" and "Cloud Run Admin".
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

/** The parts of the settings that are missing or wrong. */
export function check(s) {
  const wrong = ["site", "issuer", "client_id"].filter((k) => typeof s[k] !== "string" || !s[k]);
  for (const k of ["site", "issuer"]) if (!wrong.includes(k) && !/^https:\/\/[^/]+\/?$/.test(s[k])) wrong.push(k);
  // An empty list would let everyone in.
  if (!Array.isArray(s.allowed_emails) || !s.allowed_emails.length || !s.allowed_emails.every((a) => /^[^\s@]*@[^\s@]+\.[^\s@]+$/.test(a))) wrong.push("allowed_emails");
  if (wrong.length) throw new Error(`The settings file needs a right value for: ${wrong.join(", ")}`);
  return s;
}

/** The server's settings. TOML's strings and lists are written as JSON's. */
export function serverToml(s, { database, name, files, prefixes }) {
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

[limits]
max_request_mb = 8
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
`;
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
  const has = (secret) => gcloud.run(["secrets", "describe", secret], { may_fail: true });
  if (process.env.PATINA_OIDC_SECRET) keep(gcloud, work, `${name}-oidc`, process.env.PATINA_OIDC_SECRET);
  else if (!has(`${name}-oidc`)) throw new Error("The first time, the provider's client secret has to be in PATINA_OIDC_SECRET");
  if (!has(`${name}-proxy`)) keep(gcloud, work, `${name}-proxy`, randomBytes(32).toString("base64url"));

  // Under names of their own, so a copy of the version before still finds its.
  const toml = serverToml(settings, { database: address(database, name), name, files: `gs://${bucket}/files`, prefixes });
  const mark = (data) => createHash("sha256").update(data).digest("hex").slice(0, 12);
  const at = { program: `programs/${mark(readFileSync(program))}`, settings: `settings/${mark(toml)}.toml` };
  writeFileSync(join(work, "server.toml"), toml);
  writeFileSync(join(work, "roots.pem"), `${rootCertificates.join("\n")}\n`);
  writeFileSync(join(work, "start.sh"), START);
  gcloud.run(["storage", "cp", program, `gs://${bucket}/${at.program}`]);
  gcloud.run(["storage", "cp", join(work, "server.toml"), `gs://${bucket}/${at.settings}`]);
  gcloud.run(["storage", "cp", join(work, "roots.pem"), join(work, "start.sh"), `gs://${bucket}/`]);
  const machine = [
    region, "--image=docker.io/library/ubuntu:24.04", "--command=bash", `--cpu=${CPU}`, `--memory=${MEMORY_GB}Gi`,
    LITTLE_MEMORY,
    ...(gcloud.account ? [`--service-account=${gcloud.account}`] : []),
    `--add-volume=name=work,type=cloud-storage,bucket=${bucket},readonly=true`, "--add-volume-mount=volume=work,mount-path=/work",
    `--set-secrets=/secrets/proxy/value=${name}-proxy:latest,/secrets/oidc/value=${name}-oidc:latest`,
  ];
  const start = ["/work/start.sh", at.program, at.settings];

  say("Making the indexes (about five minutes the first time)");
  gcloud.run(["run", "jobs", "delete", name, region], { may_fail: true });
  gcloud.run(["run", "jobs", "create", name, ...machine, "--tasks=1", "--max-retries=0", "--task-timeout=1200s"]);
  await runJob(gcloud, { ...o, name }, [...start, "user", "list"]);
  gcloud.run(["run", "jobs", "delete", name, region]);

  say("Starting the server");
  const service = gcloud.run([
    "run", "deploy", name, ...machine,
    // Google lets every caller through: the server answers only those with
    // the Worker's secret.
    "--allow-unauthenticated", "--port=8080",
    `--args=${[...start, "--addr", "0.0.0.0:8080", "--https-proxy", "--name", "Patina"].join(",")}`,
    // One copy: several can't share the queue of jobs and the locks yet. It
    // also bounds the bill.
    "--min-instances=0", "--max-instances=1", "--concurrency=200", "--timeout=60", "--cpu-boost",
  ]);
  const { url } = service.status;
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
      program: { type: "string" }, every: { type: "string", default: "10000" },
    },
  });
  if (!/^[a-z][a-z0-9-]{3,40}$/.test(o.name)) throw new Error("--name takes small letters, digits and -");
  if (!o.run && !o.stop) {
    console.log(`This would, in ${o.region}, under the name ${o.name}:
  1. build the server here;
  2. make a Firestore database that can't be deleted by accident, a private
     bucket and two secrets, if they are not there yet;
  3. start one copy of the server on Cloud Run (${CPU} CPU, ${MEMORY_GB} GB), which stops when
     nobody uses it and answers only patina.bio's Worker.
It stays. Unused it costs about $2 a month. If someone kept it busy day and night,
the machine could cost up to $${mostAMonth().toFixed(0)} a month, and reads and writes come on top.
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
