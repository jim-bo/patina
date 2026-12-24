#!/usr/bin/env node
// A Patina server of your own on Google Cloud, where people sign in with their
// Google accounts (docs/google-cloud.md): Cloud Run, its records in Firestore,
// its files in a bucket. It stays until you remove it.
//
//   node scripts/gcp-server.mjs              say what would happen and what it
//                                            could cost; touch nothing
//   node scripts/gcp-server.mjs --address    only say the server's address, which
//                                            the Google sign-in has to know first
//   node scripts/gcp-server.mjs --run        set it up, or bring it up to date
//   node scripts/gcp-server.mjs --stop       take the server away and keep what is
//                                            in it; --run brings it back
//
// --run COSTS MONEY every month: ask the owner first.
//
// Options:
//   --settings FILE   who signs in, as below. Keep it out of the repository
//   --login --project ID   use the gcloud sign-in already here (Cloud Shell);
//                     without --login, the key as in scripts/gcp-tile-test.mjs
//   --account EMAIL   run the server as this service account, which has its roles
//                     already; without it, the script makes one
//   --name patina-server  --region us-east4  --copies 3   the most at once
//   --image patina-server:latest
//
// The settings, in JSON:
//   { "client_id": "....apps.googleusercontent.com",
//     "domain": "example.org",            a Google Workspace domain, or instead
//     "allowed_emails": ["jo@gmail.com"], single people
//     "admins": ["jo@example.org"],
//     "address": "https://patina.example.org",   if not Cloud Run's own
//     "help": "Write to ... to be let in." }
// The client's secret is in PATINA_OIDC_SECRET, needed the first time and to
// change it. It is not printed.
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";
import { LITTLE_MEMORY, keep, places } from "./gcp-accounts.mjs";
import { address } from "./gcp-firestore-test.mjs";
import { messages, runJob } from "./gcp-server-trial.mjs";
import { google, passOn, say, sleep } from "./gcp.mjs";

const CPU = 2;
const MEMORY_GB = 4;
/** The user that the server's image runs as (deploy/Dockerfile). */
const IMAGE_USER = 10001;
// List prices, read 2026-12-24: https://cloud.google.com/run/pricing
const SECOND = CPU * 0.000024 + MEMORY_GB * 0.0000025;
/** What the server does in the project: read and write its records, and make
 * their indexes. */
const ROLES = ["roles/datastore.user", "roles/datastore.indexAdmin"];
const SERVICES = ["run", "storage", "firestore", "secretmanager", "artifactregistry", "iam"];

/** The most the machines can cost in a month, all busy day and night. */
export const mostAMonth = (copies) => copies * 31 * 86400 * SECOND;

const person = (a) => typeof a === "string" && /^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(a);
const people = (list) => Array.isArray(list) && list.length > 0 && list.every(person);

/** The parts of the settings that are missing or wrong. */
export function check(s) {
  const wrong = [];
  if (typeof s.client_id !== "string" || !s.client_id.endsWith(".apps.googleusercontent.com")) wrong.push("client_id");
  if (!people(s.admins)) wrong.push("admins");
  // One of the two, or everyone with a Google account could come in.
  if (s.domain !== undefined) {
    if (typeof s.domain !== "string" || !/^[a-z0-9-]+(\.[a-z0-9-]+)+$/.test(s.domain)) wrong.push("domain");
    if (s.allowed_emails !== undefined) wrong.push("allowed_emails (leave it out beside domain)");
  } else if (!people(s.allowed_emails)) wrong.push("domain or allowed_emails");
  if (s.address !== undefined && !/^https:\/\/[^/]+$/.test(s.address)) wrong.push("address");
  const known = ["client_id", "domain", "allowed_emails", "admins", "address", "help"];
  wrong.push(...Object.keys(s).filter((k) => !known.includes(k)));
  if (wrong.length) throw new Error(`The settings file needs a right value for: ${wrong.join(", ")}`);
  return s;
}

/** The server's settings. TOML's strings and lists are written as JSON's. */
export function serverToml(s, { url, database, name, files }) {
  const q = JSON.stringify;
  // Google's `hd` is the Workspace that an account belongs to. An address that
  // ends in the domain is not enough: a private account can have one.
  const who = s.domain
    ? `groups_claim = "hd"\nrequired_groups = ${q([s.domain])}`
    : `allowed_emails = ${q(s.allowed_emails)}\nallowed_emails_help = ${q(s.help ?? "")}`;
  return `[server]
public_url = ${q(url)}

[database]
backend = "firestore"
address = ${q(database)}
name = ${q(name)}
files = ${q(files)}
shared = "/shared"

[auth]
disable_passwords = true

[[auth.oidc]]
id = "google"
label = "Sign in with Google"
issuer = "https://accounts.google.com"
client_id = ${q(s.client_id)}
client_secret_file = "/secrets/oidc/value"
username_claim = "email"
admins = ${q(s.admins)}
${who}

[[auth.oidc.map]]
group = "everyone"
create = true
level = "read-annotate"
`;
}

/** Where people reach the server: Cloud Run's address is known beforehand. */
function whereItIs(gcloud, o, settings) {
  if (settings?.address) return settings.address;
  const { projectNumber } = gcloud.run(["projects", "describe", gcloud.project]);
  return `https://${o.name}-${projectNumber}.${o.region}.run.app`;
}

/** The service account that the server runs as, with what it may do. */
async function itsAccount(gcloud, o, bucket, secrets) {
  if (o.account) return o.account;
  const account = `${o.name}@${gcloud.project}.iam.gserviceaccount.com`;
  if (!gcloud.run(["iam", "service-accounts", "describe", account], { may_fail: true })) {
    gcloud.run(["iam", "service-accounts", "create", o.name, "--display-name=Patina server"]);
  }
  const may = (what, role) => [...what, `--member=serviceAccount:${account}`, `--role=${role}`];
  // An account that was just made is not known everywhere at once.
  const allow = async (args) => {
    for (let left = 6; ; left--) {
      try {
        return gcloud.run(args);
      } catch (e) {
        if (!left || !/does not exist/.test(e.message)) throw e;
        await sleep(o.every);
      }
    }
  };
  for (const role of ROLES) await allow([...may(["projects", "add-iam-policy-binding", gcloud.project], role), "--condition=None"]);
  await allow(may(["storage", "buckets", "add-iam-policy-binding", `gs://${bucket}`], "roles/storage.objectUser"));
  for (const s of secrets) await allow(may(["secrets", "add-iam-policy-binding", s], "roles/secretmanager.secretAccessor"));
  return account;
}

async function run(gcloud, o, settings, work) {
  const { name } = o;
  const region = `--region=${o.region}`;
  const bucket = `${gcloud.project}-${name}`;
  const url = whereItIs(gcloud, o, settings);
  const secrets = { oidc: `${name}-oidc`, settings: `${name}-settings` };

  say(`Records, files and secrets in ${gcloud.project}, ${o.region}`);
  gcloud.run(["services", "enable", ...SERVICES.map((s) => `${s}.googleapis.com`)]);
  if (process.env.PATINA_OIDC_SECRET) keep(gcloud, work, secrets.oidc, process.env.PATINA_OIDC_SECRET);
  else if (!gcloud.run(["secrets", "describe", secrets.oidc], { may_fail: true })) {
    throw new Error("The first time, the Google client's secret has to be in PATINA_OIDC_SECRET");
  }
  const database = places(gcloud, o, bucket);
  keep(gcloud, work, secrets.settings, serverToml(settings, { url, database: address(database, name), name, files: `gs://${bucket}/files` }));
  // A folder has to be there before it is mounted.
  writeFileSync(join(work, "README.txt"), "Slides for the Patina server go in this folder.\n");
  gcloud.run(["storage", "cp", join(work, "README.txt"), `gs://${bucket}/shared/slides/README.txt`]);
  const account = await itsAccount(gcloud, o, bucket, Object.values(secrets));

  const machine = [
    region, `--image=${passOn(gcloud, name, o)}`, `--cpu=${CPU}`, `--memory=${MEMORY_GB}Gi`, `--service-account=${account}`,
    LITTLE_MEMORY,
    `--add-volume=name=shared,type=cloud-storage,bucket=${bucket},mount-options=only-dir=shared;uid=${IMAGE_USER};gid=${IMAGE_USER}`,
    "--add-volume-mount=volume=shared,mount-path=/shared",
    `--set-secrets=/secrets/oidc/value=${secrets.oidc}:latest,/secrets/settings/server.toml=${secrets.settings}:latest`,
  ];
  const settingsFile = ["--config", "/secrets/settings/server.toml"];

  say("Making the indexes (about five minutes the first time)");
  gcloud.run(["run", "jobs", "delete", name, region], { may_fail: true });
  gcloud.run(["run", "jobs", "create", name, ...machine, "--tasks=1", "--max-retries=0", "--task-timeout=1200s"]);
  await runJob(gcloud, o, [...settingsFile, "user", "list"]);
  gcloud.run(["run", "jobs", "delete", name, region]);

  say("Starting the server");
  const service = gcloud.run([
    "run", "deploy", name, ...machine,
    // Google lets everyone reach the sign-in page. This way also works where an
    // organization forbids services that are open to "allUsers".
    "--no-invoker-iam-check", "--port=8080",
    `--args=${[...settingsFile, "--addr", "0.0.0.0:8080", "--https-proxy", "--slides", "/shared/slides"].join(",")}`,
    // An hour: a window that hears of changes keeps one request open.
    "--min-instances=0", `--max-instances=${o.copies}`, "--concurrency=200", "--timeout=3600", "--cpu-boost",
  ]);
  const ask = async (path, token) => {
    const r = await fetch(`${service.status.url}/api/v1${path}`, { headers: token ? { authorization: `Bearer ${token}` } : {}, signal: AbortSignal.timeout(120_000) });
    return { status: r.status, body: await r.json().catch(() => ({})) };
  };
  const [server, projects] = [await ask("/server"), await ask("/projects")];
  if (server.status !== 200 || projects.status !== 401 || !JSON.stringify(server.body).includes("Sign in with Google")) {
    messages(gcloud, "service", name);
    throw new Error(`The server is not right: ${server.status} for its sign-in page, ${projects.status} for projects without a sign-in (200 and 401 expected)`);
  }
  say("It answers, offers the Google sign-in, and shows nothing without one");
  console.log(`
Open ${url}
The Google client has to list this address to come back to: ${url}/api/v1/auth/oidc/callback
Slides go in with: gcloud storage cp SLIDE gs://${bucket}/shared/slides/
and are added to a project as /shared/slides/SLIDE.`);
}

async function main() {
  const { values: o } = parseArgs({
    options: {
      run: { type: "boolean" }, stop: { type: "boolean" }, address: { type: "boolean" }, login: { type: "boolean" },
      settings: { type: "string" }, project: { type: "string" }, account: { type: "string" },
      name: { type: "string", default: "patina-server" }, region: { type: "string", default: "us-east4" },
      copies: { type: "string", default: "3" }, image: { type: "string", default: "patina-server:latest" },
      // For the script's own test.
      every: { type: "string", default: "10000" },
    },
  });
  // Also a service account's name: 6 to 30 characters.
  if (!/^[a-z][a-z0-9-]{4,28}[a-z0-9]$/.test(o.name)) throw new Error("--name takes 6 to 30 small letters, digits and -");
  if (!/^[1-9]\d?$/.test(o.copies)) throw new Error("--copies takes a whole number from 1 to 99");
  if (!o.run && !o.stop && !o.address) {
    console.log(`This would, in ${o.region}, under the name ${o.name}:
  1. make a Firestore database that can't be deleted by accident, a private
     bucket, two secrets, a store for the server's image and a service account
     for the server, if they are not there yet;
  2. start the server on Cloud Run: ${CPU} CPUs and ${MEMORY_GB} GB a copy, none when nobody
     uses it and ${o.copies} at most. Anyone can reach its sign-in page, and only the
     people in the settings get further.
It stays. Unused it costs a few dollars a month at most, for what is stored.
Machines busy day and night could cost up to $${mostAMonth(Number(o.copies)).toFixed(0)} a month; reads, writes and
traffic come on top. Set a budget alert in the project.
Nothing was done. Add --run --settings FILE to do it, with the owner's OK.`);
    return;
  }
  const settings = o.run || o.settings ? check(JSON.parse(readFileSync(o.settings ?? "", "utf8"))) : null;
  const work = mkdtempSync(join(tmpdir(), "patina-server-"));
  const gcloud = google(o);
  process.on("exit", () => {
    rmSync(work, { recursive: true, force: true });
    gcloud.forget();
  });
  for (const s of ["SIGINT", "SIGTERM"]) process.on(s, () => process.exit(130));
  if (o.address) {
    const url = whereItIs(gcloud, o, settings);
    console.log(`The server's address: ${url}\nThe address to come back to: ${url}/api/v1/auth/oidc/callback`);
  } else if (o.stop) {
    gcloud.run(["run", "services", "delete", o.name, `--region=${o.region}`]);
    say("The server is gone. What was in it is kept in Firestore and the bucket.");
  } else {
    await run(gcloud, { ...o, every: Number(o.every) }, settings, work);
  }
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main().catch((e) => {
    console.error(e.message);
    process.exitCode = 1;
  });
}
