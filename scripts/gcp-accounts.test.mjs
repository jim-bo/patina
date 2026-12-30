// node --test scripts/gcp-accounts.test.mjs
// Nothing here reaches Google: a stand-in for `gcloud` answers, and a small
// stand-in for the server runs here.
import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { aRun, aWholeSlide, check, mostAMonth, mostCellsAMonth, mostWholeSlidesAMonth, serverToml } from "./gcp-accounts.mjs";

const script = fileURLToPath(new URL("gcp-accounts.mjs", import.meta.url));
const SETTINGS = { site: "https://patina.bio", issuer: "https://t.us.auth0.com/", client_id: "abc", allowed_emails: ["@hospital.org"], help: "Write to us." };

async function runWith({ args = ["--run"], open = false, dir, secret = "THE-CLIENT-SECRET", site = SETTINGS.site, more = {} }) {
  const http = createServer((req, res) => res.writeHead(open || req.headers["x-patina-proxy-secret"] === "THE-PROXY-SECRET" ? 200 : 403).end("{}"));
  await new Promise((done) => http.listen(0, "127.0.0.1", done));
  for (const d of ["bin", "tmp", "there"]) mkdirSync(join(dir, d), { recursive: true });
  writeFileSync(join(dir, "settings.json"), JSON.stringify({ ...SETTINGS, site, ...more.settings }));
  writeFileSync(
    join(dir, "bin/gcloud"),
    `#!/bin/bash
echo "$*" >> "${dir}/calls"
there="${dir}/there"
for f in "$@"; do case "$f" in */server.toml) cp "$f" "${dir}/settings" ;; esac; done
case "$*" in
  "firestore databases create"*) touch "$there/database" ;;
  "firestore databases describe"*) [ -f "$there/database" ] || exit 1; echo '{"uid":"u-1","locationId":"us-east4"}' ;;
  "storage buckets create"*) touch "$there/bucket" ;;
  "storage buckets describe"*) [ -f "$there/bucket" ] || exit 1; echo "{}" ;;
  "storage cp"*) echo "$*" | grep -q "models/$" && touch "$there/$(basename "$3")"; true ;;
  "storage objects describe"*) [ -f "$there/$(basename "$4")" ] || exit 1; echo "{}" ;;
  "iam service-accounts create"*) [ -f "${dir}/may-not" ] && exit 1; touch "$there/account" ;;
  "iam service-accounts describe"*) [ -f "${dir}/may-not-ask" ] && { echo "ERROR: PERMISSION_DENIED: Identity and Access Management (IAM) API has not been used in project 1 before or it is disabled." >&2; exit 1; }; [ -f "$there/account" ] || exit 1; echo "{}" ;;
  "projects add-iam-policy-binding"*) [ -f "${dir}/may-not" ] && exit 1; echo "{}" ;;
  "secrets create"*) touch "$there/$3" ;;
  "secrets describe"*) [ -f "$there/$3" ] || exit 1; echo "{}" ;;
  "secrets versions access"*) echo "THE-PROXY-SECRET" ;;
  "run deploy"*) echo '{"status":{"url":"http://127.0.0.1:${http.address().port}"}}' ;;
  "run jobs execute"*) echo '{"metadata":{"name":"x-1"}}' ;;
  "run jobs executions describe"*) echo '{"status":{"startTime":"2026-01-01T00:00:00Z","completionTime":"2026-01-01T00:05:00Z","succeededCount":1}}' ;;
  *) echo "[]" ;;
esac
`,
    { mode: 0o755 },
  );
  rmSync(join(dir, "calls"), { force: true });
  const key = { type: "service_account", project_id: "test-project", client_email: "t@example.com", private_key: "THE-KEY" };
  const env = { PATH: `${dir}/bin:${process.env.PATH}`, TMPDIR: join(dir, "tmp"), GCP_SA_KEY_B64: Buffer.from(JSON.stringify(key)).toString("base64"), ...(secret && { PATINA_OIDC_SECRET: secret }) };
  const r = await new Promise((done) =>
    execFile(process.execPath, [script, ...args, "--settings", join(dir, "settings.json"), "--program", "/dev/null", "--every", "1", ...(more.args ?? [])], { env }, (e, stdout, stderr) => done({ status: e?.code ?? 0, stdout, stderr })),
  );
  http.close();
  const read = (f) => (existsSync(join(dir, f)) ? readFileSync(join(dir, f), "utf8") : "");
  for (const s of ["THE-CLIENT-SECRET", "THE-PROXY-SECRET", "THE-KEY"]) assert.ok(!(r.stdout + r.stderr + read("calls") + read("settings")).includes(s), `${s} was shown`);
  return { ...r, settings: read("settings"), calls: read("calls").trim().split("\n") };
}
const inFolder = (work) => async () => {
  const dir = mkdtempSync(join(tmpdir(), "gcp-accounts-"));
  try {
    await work(dir);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
};

test("it is set up once, then brought up to date", inFolder(async (dir) => {
  const first = await runWith({ dir });
  assert.equal(first.status, 0, first.stderr);
  const deploy = first.calls.find((c) => c.startsWith("run deploy"));
  for (const flag of ["--max-instances=1", "--min-instances=0", "--allow-unauthenticated"]) assert.ok(deploy.includes(flag), deploy);
  // Files count as memory there: a cache of 20 GB would end the server (issue 496).
  assert.match(deploy, /--set-env-vars=\S*PATINA_STREAM_CACHE_GB=0\.25\b/);
  assert.ok(first.calls.some((c) => c.startsWith("firestore databases create") && c.includes("--delete-protection")));
  assert.ok(first.calls.some((c) => c.startsWith("storage buckets create") && c.includes("--public-access-prevention")));
  for (const line of ['trusted_proxy = "worker"', 'allowed_emails = ["@hospital.org"]', "one_account_per_email = true", 'signed_out_url = "https://patina.bio/app/"', "idle_days = 90", "check_on_add = false", "analysis_admins_only = true", '"s3://idc-open-data/"', 'files = "gs://test-project-patina-accounts/files"'])
    assert.ok(first.settings.includes(line), line);
  assert.match(first.stdout, /patina\.bio\/api\/v1\/auth\/oidc\/callback/);

  const again = await runWith({ dir, secret: null });
  assert.equal(again.status, 0, again.stderr);
  assert.ok(!again.calls.some((c) => /databases create|buckets create|secrets create|versions add/.test(c)), "nothing is made twice");
  const stop = await runWith({ dir, args: ["--stop"] });
  assert.ok(stop.calls.some((c) => c.startsWith("run services delete patina-accounts ")));
  for (const r of [first, again, stop]) assert.ok(!r.calls.some((c) => /databases delete|storage rm|secrets delete/.test(c)), "people's projects are never deleted");
}));

test("for the staging copy, it says how to switch on that one", inFolder(async (dir) => {
  const site = "https://main-patina-staging.example.workers.dev";
  const r = await runWith({ dir, site });
  assert.equal(r.status, 0, r.stderr);
  assert.ok(r.settings.includes(`public_url = "${site}"`));
  assert.match(r.stdout, /STAGING_ACCOUNTS_ORIGIN[^]*preview secret put ACCOUNTS_SECRET --name main /);
  assert.doesNotMatch(r.stdout, /wrangler\.jsonc| wrangler secret put/);
}));

test("finding cells gets a machine that is only there for a run", inFolder(async (dir) => {
  const detection = { max_area_mm2: 2, runs_per_day: 10, runs_per_day_everyone: 50 };
  const without = await runWith({ dir });
  assert.ok(!without.calls.some((c) => c.includes("patina-accounts-cells") || c.includes("models/")), "nobody asked for it");
  assert.doesNotMatch(without.settings, /detection|\[jobs/);

  // Weights that are not the published ones never reach the bucket.
  for (const m of ["stardist-he.h5", "stardist-fluo.h5"]) writeFileSync(join(dir, m), "not a model");
  const more = { settings: { detection }, args: ["--models", dir] };
  const wrong = await runWith({ dir, more });
  assert.equal(wrong.status, 1);
  assert.match(wrong.stderr, /stardist-\w+\.h5 is not the file its authors published/);
  assert.ok(!wrong.calls.some((c) => c.includes("models/") && c.startsWith("storage cp")));

  // As if an earlier run had put them there.
  for (const m of ["stardist-he.json", "stardist-fluo.json"]) writeFileSync(join(dir, "there", m), "");
  const r = await runWith({ dir, more });
  assert.equal(r.status, 0, r.stderr);
  const job = r.calls.find((c) => c.startsWith("run jobs deploy patina-accounts-cells "));
  for (const flag of ["--max-retries=0", "--task-timeout=300s", "--tasks=1", "PATINA_SERVER=http://127.0.0.1:", "PATINA_TOKEN=patina-accounts-jobs:latest", "PATINA_PROXY_SECRET=patina-accounts-proxy:latest"]) assert.ok(job?.includes(flag), `${flag}: ${job}`);
  for (const line of ["runs_per_day_everyone = 50", "analysis_admins_only = true", 'token_file = "/secrets/jobs/value"', 'job = "projects/test-project/locations/us-east4/jobs/patina-accounts-cells"']) assert.ok(r.settings.includes(line), line);
  const server = r.calls.find((c) => c.startsWith("run deploy"));
  assert.ok(server.includes("/secrets/jobs/value=patina-accounts-jobs:latest") && server.includes("--models,/work/models"), server);
  const stop = await runWith({ dir, args: ["--stop"] });
  assert.ok(stop.calls.some((c) => c.startsWith("run jobs delete patina-accounts-cells ")));
}));

test("a server that answers anyone fails the run", inFolder(async (dir) => {
  const r = await runWith({ dir, open: true });
  assert.equal(r.status, 1);
  assert.match(r.stderr, /answers 200 without the Worker's secret/);
}));

test("the first time needs the provider's secret", inFolder(async (dir) => {
  const r = await runWith({ dir, secret: null });
  assert.equal(r.status, 1);
  assert.match(r.stderr, /PATINA_OIDC_SECRET/);
}));

test("settings that would let everyone in are refused", () => {
  check(SETTINGS);
  for (const [k, v] of [["allowed_emails", []], ["allowed_emails", undefined], ["allowed_emails", ["hospital.org"]], ["issuer", "http://x.com/"], ["site", ""]])
    assert.throws(() => check({ ...SETTINGS, [k]: v }), new RegExp(k));
  const detection = { max_area_mm2: 2, runs_per_day: 10, runs_per_day_everyone: 50 };
  check({ ...SETTINGS, detection });
  for (const k of Object.keys(detection)) assert.throws(() => check({ ...SETTINGS, detection: { ...detection, [k]: 0 } }), /detection/);
  const whole_slide = { max_tissue_mm2: 100, runs_per_day: 2, runs_per_day_everyone: 3 };
  const whole = { ...SETTINGS, detection: { ...detection, whole_slide } };
  check(whole);
  for (const k of Object.keys(whole_slide)) assert.throws(() => check({ ...SETTINGS, detection: { ...detection, whole_slide: { ...whole_slide, [k]: 0 } } }), /whole_slide/);
  const where = { database: "d", name: "n", files: "f", prefixes: [], cells: "c" };
  assert.match(serverToml(whole, where), /\n\[limits.detection.whole_slide\]\nmax_tissue_mm2 = 100\nruns_per_day = 2\nruns_per_day_everyone = 3\n\n\[jobs\]/);
  assert.doesNotMatch(serverToml({ ...SETTINGS, detection }, where), /whole_slide/);
  assert.ok(aWholeSlide(100) < 2 && aWholeSlide(100, true) < 3 && mostWholeSlidesAMonth(whole_slide, true) < 300);
  assert.ok(mostAMonth() < 100);
  assert.ok(aRun(10) === aRun(60) && aRun(60) < 0.006 && mostCellsAMonth(detection) < 45);
});

test("the server runs as an account of its own, with only what is its", inFolder(async (dir) => {
  // As if an earlier run had put the models there.
  mkdirSync(join(dir, "there"), { recursive: true });
  for (const m of ["stardist-he.json", "stardist-fluo.json"]) writeFileSync(join(dir, "there", m), "");
  const r = await runWith({ dir, more: { settings: { detection: { max_area_mm2: 2, runs_per_day: 10, runs_per_day_everyone: 50 } } } });
  assert.equal(r.status, 0, r.stderr);
  const own = "patina-accounts-run@test-project.iam.gserviceaccount.com";
  const as = `--service-account=${own}`;
  for (const start of ["run deploy patina-accounts ", "run jobs create patina-accounts ", "run jobs deploy patina-accounts-cells "]) {
    const call = r.calls.find((c) => c.startsWith(start));
    assert.ok(call?.includes(as) && !call.includes("t@example.com"), `${start}: ${call}`);
  }
  const given = r.calls.filter((c) => c.includes("add-iam-policy-binding") && c.includes(`--member=serviceAccount:${own}`));
  for (const what of [
    "secrets add-iam-policy-binding patina-accounts-proxy ", "secrets add-iam-policy-binding patina-accounts-oidc ", "secrets add-iam-policy-binding patina-accounts-jobs ",
    "storage buckets add-iam-policy-binding gs://test-project-patina-accounts --member=serviceAccount:" + own + " --role=roles/storage.objectViewer --condition=None",
    'objects/files/"),title=files', 'resource.name=="projects/test-project/databases/patina-accounts"',
    "run jobs add-iam-policy-binding patina-accounts-cells ",
  ]) assert.ok(given.some((c) => c.includes(what)), `${what}: ${given.join("\n")}`);
  // Nothing project-wide but the one database, and no right to write the program.
  for (const c of given) assert.ok(!/roles\/(owner|editor|\w+\.admin)\b/i.test(c), c);
  assert.deepEqual(given.filter((c) => c.startsWith("projects ")).map((c) => /--role=roles\/([\w.]+)/.exec(c)[1]), ["datastore.user", "datastore.indexAdmin"]);
  for (const c of given.filter((c) => c.startsWith("projects "))) assert.ok(c.includes('databases/patina-accounts"'), `held to the one database: ${c}`);
  assert.ok(!given.some((c) => c.includes("storage.objectUser") && !c.includes("--condition=")), "may write only people's files");
}));

test("a key that may not ask about the account goes on, and deploys with it", inFolder(async (dir) => {
  // The owner made the account; with the IAM API off Google won't say so.
  writeFileSync(join(dir, "may-not"), "");
  writeFileSync(join(dir, "may-not-ask"), "");
  const r = await runWith({ dir });
  assert.equal(r.status, 0, r.stderr);
  assert.match(r.stderr, /may not ask whether patina-accounts-run@/);
  assert.ok(r.calls.some((c) => c.startsWith("run deploy") && c.includes("--service-account=patina-accounts-run@")), r.calls.join("\n"));
}));

test("a key that may not make the account says what the owner runs, and starts nothing", inFolder(async (dir) => {
  writeFileSync(join(dir, "may-not"), "");
  const r = await runWith({ dir });
  assert.notEqual(r.status, 0);
  for (const line of ["gcloud iam service-accounts create patina-accounts-run", "--role=roles/iam.serviceAccountUser", "--role=roles/datastore.user", "--role=roles/datastore.indexAdmin"]) assert.ok(r.stderr.includes(line), r.stderr);
  assert.ok(!r.calls.some((c) => c.startsWith("run ")), r.calls.join("\n"));
}));
