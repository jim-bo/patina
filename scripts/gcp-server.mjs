#!/usr/bin/env node
// A Patina server on Google Cloud, to try it out (docs/google-cloud.md): Cloud
// Run, its records in Firestore, its files in a bucket. It has one login, which
// this script makes, and a project with a few public slides.
//
//   node scripts/gcp-server.mjs              say what would happen and what it
//                                            could cost; touch nothing
//   node scripts/gcp-server.mjs --run        set it up, or bring it up to date
//   node scripts/gcp-server.mjs --stop       take the server away and keep what is
//                                            in it; --run brings it back
//   node scripts/gcp-server.mjs --remove patina-server
//                                            delete the server of that name and
//                                            EVERYTHING in it
//
// --run COSTS MONEY until --remove: ask the project's owner first.
//
// Options:
//   --project ID      without it, the project that gcloud is set to
//   --name patina-server  --region us-east4  --copies 1   the most at once
//   --image patina-server:latest
//   --bundle FOLDER   run this build of the server instead of an image, to try a
//                     branch: a folder with patina-server (built with the feature
//                     firestore, on Ubuntu 24.04 or older) and web/ beside it
//   --account EMAIL   run the server as this service account, which has its roles
//                     already; without it, the script makes one
//   --login           use the gcloud sign-in already here even if the key of
//                     scripts/gcp-tile-test.mjs is, too
//   --settings FILE   people sign in with Google instead, as below. Keep the file
//                     out of the repository
//   --address         only say the server's address, which the Google sign-in has
//                     to know first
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
import { execFileSync, spawnSync } from "node:child_process";
import { createHash, randomBytes } from "node:crypto";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { rootCertificates } from "node:tls";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";
import { LITTLE_MEMORY, keep, places } from "./gcp-accounts.mjs";
import { address } from "./gcp-firestore-test.mjs";
import { messages, runJob } from "./gcp-server-trial.mjs";
import { google, passOn, say, sleep } from "./gcp.mjs";

/** Starts a server from the bucket, on a machine that has only Ubuntu. */
const START = `set -eu
mkdir /tmp/patina
tar -xzf "/bundle/$1" -C /tmp/patina
export SSL_CERT_FILE=/bundle/roots.pem
shift
exec /tmp/patina/patina-server --data /tmp/data "$@"
`;

const REGION = "us-east4";
/** The one account of a server without the Google sign-in. */
const LOGIN = "admin";
/** Public slides with tumour in them, open to anyone (CC0). */
const SLIDES = ["tumor_002", "tumor_031", "tumor_076"].map((s) => `s3://camelyon-dataset/CAMELYON16/images/${s}.tif`);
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

/** The server's settings. TOML's strings and lists are written as JSON's.
 * Without `s`, people sign in with a login and a password. */
export function serverToml(s, { url, database, name, files }) {
  const q = JSON.stringify;
  const server = `[server]
public_url = ${q(url)}

[database]
backend = "firestore"
address = ${q(database)}
name = ${q(name)}
files = ${q(files)}
shared = "/shared"
`;
  if (!s) return `${server}\n[site]\nnotice = "For trying Patina out. Do not add patient data."\n`;
  // Google's `hd` is the Workspace that an account belongs to. An address that
  // ends in the domain is not enough: a private account can have one.
  const who = s.domain
    ? `groups_claim = "hd"\nrequired_groups = ${q([s.domain])}`
    : `allowed_emails = ${q(s.allowed_emails)}\nallowed_emails_help = ${q(s.help ?? "")}`;
  return `${server}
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

/** What the machines run: the published image, or the build in `o.bundle`,
 * put in the bucket under a name of its own. */
function program(gcloud, o, bucket, work) {
  if (!o.bundle) return { image: [`--image=${passOn(gcloud, o.name, o)}`], first: [] };
  say("Uploading this build");
  const file = join(work, "bundle.tar.gz");
  execFileSync("tar", ["-czf", file, "-C", o.bundle, "patina-server", "web"]);
  const as = `${createHash("sha256").update(readFileSync(file)).digest("hex").slice(0, 12)}.tar.gz`;
  writeFileSync(join(work, "roots.pem"), `${rootCertificates.join("\n")}\n`);
  writeFileSync(join(work, "start.sh"), START);
  gcloud.run(["storage", "cp", file, `gs://${bucket}/bundle/${as}`]);
  gcloud.run(["storage", "cp", join(work, "roots.pem"), join(work, "start.sh"), `gs://${bucket}/bundle/`]);
  return {
    image: [
      "--image=docker.io/library/ubuntu:24.04", "--command=bash",
      `--add-volume=name=bundle,type=cloud-storage,bucket=${bucket},readonly=true,mount-options=only-dir=bundle`, "--add-volume-mount=volume=bundle,mount-path=/bundle",
    ],
    first: ["/bundle/start.sh", as],
  };
}

/** The project that is there to look at: public slides, read where they are. */
export async function firstProject(ask, slides) {
  const group = await ask("/groups", { name: "everyone", level: "read-annotate" });
  const project = await ask("/projects", { name: "Lymph nodes (CAMELYON16)", group: group.name });
  for (const uri of slides) await ask(`/projects/${project.id}/slides`, { name: uri.split("/").at(-1), uri });
}

/** Delete all that --run made. The secrets go last: they are how a second try
 * knows that the rest is this script's. */
function remove(gcloud, o) {
  const { name } = o;
  const region = `--region=${o.region}`;
  const bucket = `gs://${gcloud.project}-${name}`;
  const account = `${name}@${gcloud.project}.iam.gserviceaccount.com`;
  const has = (secret) => gcloud.run(["secrets", "describe", `${name}-${secret}`], { may_fail: true });
  if (!has("settings") && !has("password")) throw new Error(`${gcloud.project} has no server ${name} that this script made. Nothing was deleted.`);
  const gone = (what, look, ...steps) => {
    if (!gcloud.run(look, { may_fail: true })) return;
    say(`Deleting ${what}`);
    for (const step of steps) gcloud.run(step);
  };
  gone("the server", ["run", "services", "describe", name, region], ["run", "services", "delete", name, region]);
  gone("its job", ["run", "jobs", "describe", name, region], ["run", "jobs", "delete", name, region]);
  gone("the records", ["firestore", "databases", "describe", `--database=${name}`],
    ["firestore", "databases", "update", `--database=${name}`, "--no-delete-protection"],
    ["firestore", "databases", "delete", `--database=${name}`]);
  gone("the files", ["storage", "buckets", "describe", bucket], ["storage", "rm", "--recursive", bucket]);
  gone("the image", ["artifacts", "repositories", "describe", name, `--location=${o.region}`],
    ["artifacts", "repositories", "delete", name, `--location=${o.region}`]);
  gone("its service account", ["iam", "service-accounts", "describe", account],
    ...ROLES.map((role) => ["projects", "remove-iam-policy-binding", gcloud.project, `--member=serviceAccount:${account}`, `--role=${role}`, "--condition=None"]),
    ["iam", "service-accounts", "delete", account]);
  for (const s of ["oidc", "password", "settings"]) if (has(s)) gcloud.run(["secrets", "delete", `${name}-${s}`]);
  say(`${name} is gone, with everything in it`);
}

async function run(gcloud, o, settings, work) {
  const { name } = o;
  const region = `--region=${o.region}`;
  const bucket = `${gcloud.project}-${name}`;
  const url = whereItIs(gcloud, o, settings);
  // How people sign in: with Google, or with the one login made here.
  const secrets = { [settings ? "oidc" : "password"]: `${name}-${settings ? "oidc" : "password"}`, settings: `${name}-settings` };
  const secret = (which) => gcloud.run(["secrets", "describe", `${name}-${which}`], { may_fail: true });

  say(`Records, files and secrets in ${gcloud.project}, ${o.region}`);
  gcloud.run(["services", "enable", ...SERVICES.map((s) => `${s}.googleapis.com`)]);
  let fresh = false;
  if (!settings) {
    if (secret("oidc")) throw new Error("People sign in to this server with Google: give its --settings");
    const there = secret("password");
    if (!there) keep(gcloud, work, secrets.password, randomBytes(18).toString("base64url"));
    fresh = !there?.labels?.added;
  } else if (process.env.PATINA_OIDC_SECRET) keep(gcloud, work, secrets.oidc, process.env.PATINA_OIDC_SECRET);
  else if (!secret("oidc")) {
    throw new Error("The first time, the Google client's secret has to be in PATINA_OIDC_SECRET");
  }
  const database = places(gcloud, o, bucket);
  keep(gcloud, work, secrets.settings, serverToml(settings, { url, database: address(database, name), name, files: `gs://${bucket}/files` }));
  // A folder has to be there before it is mounted.
  writeFileSync(join(work, "README.txt"), "Slides for the Patina server go in this folder.\n");
  gcloud.run(["storage", "cp", join(work, "README.txt"), `gs://${bucket}/shared/slides/README.txt`]);
  const account = await itsAccount(gcloud, o, bucket, Object.values(secrets));

  const { image, first } = program(gcloud, o, bucket, work);
  const machine = [
    region, ...image, `--cpu=${CPU}`, `--memory=${MEMORY_GB}Gi`, `--service-account=${account}`,
    LITTLE_MEMORY,
    `--add-volume=name=shared,type=cloud-storage,bucket=${bucket},mount-options=only-dir=shared;uid=${IMAGE_USER};gid=${IMAGE_USER}`,
    "--add-volume-mount=volume=shared,mount-path=/shared",
  ];
  const reads = `--set-secrets=/secrets/settings/server.toml=${secrets.settings}:latest`;
  const withGoogle = settings ? `,/secrets/oidc/value=${secrets.oidc}:latest` : "";
  const settingsFile = [...first, "--config", "/secrets/settings/server.toml"];

  say("Making the indexes (about five minutes the first time)");
  gcloud.run(["run", "jobs", "delete", name, region], { may_fail: true });
  gcloud.run(["run", "jobs", "create", name, ...machine, `${reads}${withGoogle || `,PATINA_PASSWORD=${secrets.password}:latest`}`, "--tasks=1", "--max-retries=0", "--task-timeout=1200s"]);
  await runJob(gcloud, o, [...settingsFile, "user", ...(fresh ? ["add", LOGIN, "--admin"] : ["list"])]);
  if (fresh) gcloud.run(["secrets", "update", secrets.password, "--update-labels=added=yes"]);
  gcloud.run(["run", "jobs", "delete", name, region]);

  say("Starting the server");
  const service = gcloud.run([
    "run", "deploy", name, ...machine, `${reads}${withGoogle}`,
    // Google lets everyone reach the sign-in page. This way also works where an
    // organization forbids services that are open to "allUsers".
    "--no-invoker-iam-check", "--port=8080",
    `--args=${[...settingsFile, "--addr", "0.0.0.0:8080", "--https-proxy", "--slides", "/shared/slides"].join(",")}`,
    // An hour: a window that hears of changes keeps one request open.
    "--min-instances=0", `--max-instances=${o.copies}`, "--concurrency=200", "--timeout=3600", "--cpu-boost",
    // PHI checks and slide QC go on between requests; without this they stand
    // still until the next one.
    "--no-cpu-throttling",
  ]);
  const ask = async (path, { token, body } = {}) => {
    const r = await fetch(`${service.status.url}/api/v1${path}`, {
      method: body ? "POST" : "GET",
      headers: { ...(token && { authorization: `Bearer ${token}` }), ...(body && { "content-type": "application/json" }) },
      body: body && JSON.stringify(body),
      signal: AbortSignal.timeout(120_000),
    });
    return { status: r.status, body: await r.json().catch(() => ({})) };
  };
  const [server, projects] = [await ask("/server"), await ask("/projects")];
  if (server.status !== 200 || projects.status !== 401 || (settings && !JSON.stringify(server.body).includes("Sign in with Google"))) {
    messages(gcloud, "service", name);
    throw new Error(`The server is not right: ${server.status} for its sign-in page, ${projects.status} for projects without a sign-in (200 and 401 expected)`);
  }
  say("It answers, and shows nothing without a sign-in");

  const secretIs = ["secrets", "versions", "access", "latest", `--secret=${secrets.password}`];
  if (fresh) {
    const password = gcloud.text(secretIs);
    const { status, body } = await ask("/auth/login", { body: { login: LOGIN, password, client: "setup" } });
    if (status !== 200) throw new Error(`Signing in as ${LOGIN} got ${status}`);
    say("Adding a project with public slides");
    try {
      await firstProject(async (path, what) => {
        const r = await ask(path, { token: body.token, body: what });
        if (r.status >= 300) throw new Error(`${path}: ${r.status} ${JSON.stringify(r.body).slice(0, 300)}`);
        return r.body;
      }, SLIDES);
    } catch (e) {
      // The server is fine without it.
      console.error(`The project could not be filled: ${e.message}`);
    }
  }
  const how = settings
    ? `The Google client has to list this address to come back to: ${url}/api/v1/auth/oidc/callback`
    : `Sign in as ${LOGIN}. ${
        // Not into a log.
        process.stdout.isTTY ? `The password is ${gcloud.text(secretIs)}\nTo see it again:` : "The password:"
      } gcloud ${secretIs.join(" ")} --project=${gcloud.project}`;
  console.log(`
Open ${url}
${how}

Your own slides go in with: gcloud storage cp SLIDE gs://${bucket}/shared/slides/
and are added to a project as /shared/slides/SLIDE.
When you are done: node scripts/gcp-server.mjs --remove ${name}${o.region === REGION ? "" : ` --region ${o.region}`} --project ${gcloud.project}`);
}

/** The project that gcloud is set to, as in Cloud Shell. */
function projectHere() {
  const r = spawnSync("gcloud", ["config", "get-value", "project"], { encoding: "utf8" });
  const id = r.status === 0 ? r.stdout.trim() : "";
  if (!id || id === "(unset)") throw new Error("Which project? Add --project ID");
  return id;
}

async function main() {
  const { values: o } = parseArgs({
    options: {
      run: { type: "boolean" }, stop: { type: "boolean" }, remove: { type: "string" }, address: { type: "boolean" }, login: { type: "boolean" },
      settings: { type: "string" }, project: { type: "string" }, account: { type: "string" },
      name: { type: "string", default: "patina-server" }, region: { type: "string", default: REGION },
      copies: { type: "string", default: "1" }, image: { type: "string", default: "patina-server:latest" }, bundle: { type: "string" },
      // For the script's own test.
      every: { type: "string", default: "10000" },
    },
  });
  // The name is typed out, so that nothing is deleted by a slip.
  if (o.remove !== undefined) o.name = o.remove;
  // Also a service account's name: 6 to 30 characters.
  if (!/^[a-z][a-z0-9-]{4,28}[a-z0-9]$/.test(o.name)) throw new Error("--name takes 6 to 30 small letters, digits and -");
  if (!/^[1-9]\d?$/.test(o.copies)) throw new Error("--copies takes a whole number from 1 to 99");
  if ([o.run, o.stop, o.address, o.remove].filter(Boolean).length > 1) throw new Error("One of --run, --stop, --remove and --address at a time");
  if (!o.run && !o.stop && !o.address && !o.remove) {
    console.log(`This would, in ${o.region}, under the name ${o.name}:
  1. make a Firestore database, a private bucket, two secrets, a store for the
     server's image and a service account for the server, if they are not there;
  2. start the server on Cloud Run: ${CPU} CPUs and ${MEMORY_GB} GB a copy, none when nobody uses
     it and ${o.copies} at most;
  3. make one login, "${LOGIN}", and a project with three public slides. Anyone can
     reach the sign-in page, and only that login gets further.
It takes about seven minutes and stays until you remove it. Unused it costs a few
dollars a month at most, for what is stored. Busy day and night, its machines
could cost up to $${mostAMonth(Number(o.copies)).toFixed(0)} a month; reads, writes and traffic come on top.
Nothing was done. Add --run to do it, with the OK of the project's owner.`);
    return;
  }
  const settings = o.settings ? check(JSON.parse(readFileSync(o.settings, "utf8"))) : null;
  o.login ||= !process.env.GCP_SA_KEY_B64;
  if (o.login) o.project ??= projectHere();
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
  } else if (o.remove) {
    remove(gcloud, o);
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
