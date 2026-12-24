// node --test scripts/gcp-server.test.mjs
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
import { check, mostAMonth, serverToml } from "./gcp-server.mjs";

const script = fileURLToPath(new URL("gcp-server.mjs", import.meta.url));
const SETTINGS = { client_id: "1-a.apps.googleusercontent.com", domain: "example.org", admins: ["jo@example.org"] };

async function runWith({ args = ["--run"], open = false, dir, secret = "THE-CLIENT-SECRET" }) {
  const http = createServer((req, res) => {
    const shown = req.url === "/api/v1/server" || open;
    res.writeHead(shown ? 200 : 401).end(JSON.stringify({ label: "Sign in with Google" }));
  });
  await new Promise((done) => http.listen(0, "127.0.0.1", done));
  for (const d of ["bin", "tmp", "there"]) mkdirSync(join(dir, d), { recursive: true });
  writeFileSync(join(dir, "settings.json"), JSON.stringify(SETTINGS));
  writeFileSync(
    join(dir, "bin/gcloud"),
    `#!/bin/bash
echo "$*" >> "${dir}/calls"
there="${dir}/there"
made() { [ -f "$there/$1" ] || exit 1; echo "$2"; }
case "$*" in
  "projects describe"*) echo '{"projectNumber":"42"}' ;;
  "firestore databases create"*) touch "$there/database" ;;
  "firestore databases describe"*) made database '{"uid":"u-1","locationId":"us-east4"}' ;;
  "storage buckets create"*) touch "$there/bucket" ;;
  "storage buckets describe"*) made bucket "{}" ;;
  "iam service-accounts create"*) touch "$there/account" ;;
  "iam service-accounts describe"*) made account "{}" ;;
  "projects add-iam-policy-binding"*) [ -f "$there/known" ] || { touch "$there/known"; echo "Service account x does not exist." >&2; exit 1; } ;;
  "artifacts repositories create"*) touch "$there/images" ;;
  "artifacts repositories describe"*) made images "{}" ;;
  "secrets create"*) touch "$there/$3" ;;
  "secrets describe"*) made "$3" "{}" ;;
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
    execFile(process.execPath, [script, ...args, "--settings", join(dir, "settings.json"), "--every", "1"], { env }, (e, stdout, stderr) => done({ status: e?.code ?? 0, stdout, stderr })),
  );
  http.close();
  const calls = existsSync(join(dir, "calls")) ? readFileSync(join(dir, "calls"), "utf8") : "";
  for (const s of ["THE-CLIENT-SECRET", "THE-KEY"]) assert.ok(!(r.stdout + r.stderr + calls).includes(s), `${s} was shown`);
  return { ...r, calls: calls.trim().split("\n") };
}
const inFolder = (work) => async () => {
  const dir = mkdtempSync(join(tmpdir(), "gcp-server-"));
  try {
    await work(dir);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
};

test("it is set up once, then brought up to date", inFolder(async (dir) => {
  const first = await runWith({ dir });
  assert.equal(first.status, 0, first.stderr);
  const deploy = first.calls.find((c) => c.startsWith("run deploy patina-server "));
  for (const flag of ["--max-instances=3", "--min-instances=0", "--no-invoker-iam-check", "--service-account=patina-server@test-project.iam.gserviceaccount.com", "only-dir=shared", "--slides,/shared/slides", "PATINA_STREAM_CACHE_GB=0.25"])
    assert.ok(deploy.includes(flag), deploy);
  assert.ok(first.calls.some((c) => c.startsWith("firestore databases create") && c.includes("--delete-protection")));
  assert.ok(first.calls.some((c) => c.startsWith("storage buckets create") && c.includes("--public-access-prevention")));
  const roles = first.calls.filter((c) => c.includes("add-iam-policy-binding")).map((c) => /--role=(\S+)/.exec(c)[1]);
  assert.deepEqual([...new Set(roles)], ["roles/datastore.user", "roles/datastore.indexAdmin", "roles/storage.objectUser", "roles/secretmanager.secretAccessor"]);
  assert.match(first.stdout, /https:\/\/patina-server-42\.us-east4\.run\.app\/api\/v1\/auth\/oidc\/callback/);

  const again = await runWith({ dir, secret: null });
  assert.equal(again.status, 0, again.stderr);
  assert.ok(!again.calls.some((c) => /databases create|buckets create|secrets create|service-accounts create|repositories create/.test(c)), "nothing is made twice");
  const stop = await runWith({ dir, args: ["--stop"] });
  assert.ok(stop.calls.some((c) => c.startsWith("run services delete patina-server ")));
  for (const r of [first, again, stop]) assert.ok(!r.calls.some((c) => /databases delete|storage rm|secrets delete/.test(c)), "what is in it is never deleted");
}));

test("a server that shows projects to anyone fails the run", inFolder(async (dir) => {
  const r = await runWith({ dir, open: true });
  assert.equal(r.status, 1);
  assert.match(r.stderr, /200 for projects without a sign-in/);
}));

test("the first time needs the client's secret", inFolder(async (dir) => {
  const r = await runWith({ dir, secret: null });
  assert.equal(r.status, 1);
  assert.match(r.stderr, /PATINA_OIDC_SECRET/);
  assert.ok(!r.calls.some((c) => c.includes("databases create")), "nothing was made that costs money");
}));

test("the address is known before anything is made", inFolder(async (dir) => {
  const r = await runWith({ dir, args: ["--address"] });
  assert.match(r.stdout, /come back to: https:\/\/patina-server-42\.us-east4\.run\.app\/api\/v1\/auth\/oidc\/callback/);
  assert.ok(!r.calls.some((c) => /create|deploy|enable/.test(c)), r.calls.join("\n"));
}));

test("settings that would let everyone in are refused", () => {
  check(SETTINGS);
  const { domain, ...rest } = SETTINGS;
  check({ ...rest, allowed_emails: ["jo@gmail.com"] });
  for (const [s, why] of [
    [rest, /domain or allowed_emails/], [{ ...rest, allowed_emails: ["@gmail.com"] }, /allowed_emails/], [{ ...rest, allowed_emails: [] }, /allowed_emails/],
    [{ ...SETTINGS, allowed_emails: ["jo@gmail.com"] }, /allowed_emails/], [{ ...SETTINGS, admins: ["@example.org"] }, /admins/],
    [{ ...SETTINGS, domains: ["x.org"] }, /domains/], [{ ...SETTINGS, address: "http://x.org" }, /address/], [{ ...SETTINGS, domain: "" }, /domain/],
  ])
    assert.throws(() => check(s), why);
  const toml = (s) => serverToml(s, { url: "https://x", database: "d", name: "n", files: "gs://b/files" });
  assert.match(toml(SETTINGS), /groups_claim = "hd"\nrequired_groups = \["example\.org"\]/);
  assert.match(toml({ ...rest, allowed_emails: ["jo@gmail.com"] }), /allowed_emails = \["jo@gmail\.com"\]/);
  assert.ok(mostAMonth(3) < 500);
});
