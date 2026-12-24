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
import { check, mostAMonth } from "./gcp-accounts.mjs";

const script = fileURLToPath(new URL("gcp-accounts.mjs", import.meta.url));
const SETTINGS = { site: "https://patina.bio", issuer: "https://t.us.auth0.com/", client_id: "abc", allowed_emails: ["@hospital.org"], help: "Write to us." };

async function runWith({ args = ["--run"], open = false, dir, secret = "THE-CLIENT-SECRET", site = SETTINGS.site }) {
  const http = createServer((req, res) => res.writeHead(open || req.headers["x-patina-proxy-secret"] === "THE-PROXY-SECRET" ? 200 : 403).end("{}"));
  await new Promise((done) => http.listen(0, "127.0.0.1", done));
  for (const d of ["bin", "tmp", "there"]) mkdirSync(join(dir, d), { recursive: true });
  writeFileSync(join(dir, "settings.json"), JSON.stringify({ ...SETTINGS, site }));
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
    execFile(process.execPath, [script, ...args, "--settings", join(dir, "settings.json"), "--program", "/dev/null", "--every", "1"], { env }, (e, stdout, stderr) => done({ status: e?.code ?? 0, stdout, stderr })),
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
  for (const line of ['trusted_proxy = "worker"', 'allowed_emails = ["@hospital.org"]', "one_account_per_email = true", 'signed_out_url = "https://patina.bio/app/"', "idle_days = 90", '"s3://idc-open-data/"', 'files = "gs://test-project-patina-accounts/files"'])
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
  assert.ok(mostAMonth() < 100);
});
