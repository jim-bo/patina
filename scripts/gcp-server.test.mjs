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

/** `google`: with settings for the Google sign-in and its client's secret. */
async function runWith({ args = ["--run"], open = false, dir, google = true, secret = google && "THE-CLIENT-SECRET", key = true, fill = true }) {
  const posts = [];
  const http = createServer(async (req, res) => {
    const path = req.url.replace("/api/v1", "");
    const answer = (status, body) => res.writeHead(status).end(JSON.stringify(body));
    if (req.method === "GET") return answer(path === "/server" || open ? 200 : 401, { label: "Sign in with Google" });
    let text = "";
    for await (const part of req) text += part;
    const body = JSON.parse(text);
    if (path === "/auth/login") return body.login === "admin" && body.password === "THE-PASSWORD" ? answer(200, { token: "T" }) : answer(401, {});
    if (req.headers.authorization !== "Bearer T") return answer(401, {});
    if (path.endsWith("/slides") && !fill) return answer(502, { error: "no such slide" });
    posts.push([path, body]);
    answer(200, { id: "p-1", name: body.name });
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
  "config get-value project"*) echo "project-here" ;;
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
  "secrets describe"*) [ -f "$there/$3-added" ] && echo '{"labels":{"added":"yes"}}' || made "$3" "{}" ;;
  "secrets update"*) touch "$there/$3-added" ;;
  "secrets delete"*) rm -f "$there/$3" "$there/$3-added" ;;
  "secrets versions access"*) echo "THE-PASSWORD" ;;
  "run services describe"*) made server "{}" ;;
  "run services delete"*) rm "$there/server" ;;
  "run deploy"*) touch "$there/server"; echo '{"status":{"url":"http://127.0.0.1:${http.address().port}"}}' ;;
  "run jobs execute"*) echo '{"metadata":{"name":"x-1"}}' ;;
  "run jobs executions describe"*) echo '{"status":{"startTime":"2026-01-01T00:00:00Z","completionTime":"2026-01-01T00:05:00Z","succeededCount":1}}' ;;
  *) echo "[]" ;;
esac
`,
    { mode: 0o755 },
  );
  rmSync(join(dir, "calls"), { force: true });
  const keyFile = { type: "service_account", project_id: "test-project", client_email: "t@example.com", private_key: "THE-KEY" };
  const env = { PATH: `${dir}/bin:${process.env.PATH}`, TMPDIR: join(dir, "tmp"), ...(key && { GCP_SA_KEY_B64: Buffer.from(JSON.stringify(keyFile)).toString("base64") }), ...(secret && { PATINA_OIDC_SECRET: secret }) };
  const r = await new Promise((done) =>
    execFile(process.execPath, [script, ...args, ...(google ? ["--settings", join(dir, "settings.json")] : []), "--every", "1"], { env }, (e, stdout, stderr) => done({ status: e?.code ?? 0, stdout, stderr })),
  );
  http.close();
  const calls = existsSync(join(dir, "calls")) ? readFileSync(join(dir, "calls"), "utf8") : "";
  for (const s of ["THE-CLIENT-SECRET", "THE-KEY", "THE-PASSWORD"]) assert.ok(!(r.stdout + r.stderr + calls).includes(s), `${s} was shown`);
  return { ...r, posts, calls: calls.trim().split("\n") };
}
const inFolder = (work) => async () => {
  const dir = mkdtempSync(join(tmpdir(), "gcp-server-"));
  try {
    await work(dir);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
};

test("one line starts a server to try, with a login and slides", inFolder(async (dir) => {
  // As in Cloud Shell: no key, and gcloud knows the project.
  const o = { dir, google: false, key: false };
  const first = await runWith(o);
  assert.equal(first.status, 0, first.stderr);
  assert.ok(first.calls.some((c) => c.startsWith("storage buckets create gs://project-here-patina-server ")));
  assert.ok(first.calls.some((c) => c.startsWith("run jobs execute") && c.includes("user;add;admin;--admin")));
  const [job, deploy] = ["run jobs create", "run deploy"].map((what) => first.calls.find((c) => c.startsWith(what)));
  assert.match(job, /PATINA_PASSWORD=patina-server-password:latest/);
  assert.doesNotMatch(deploy, /password|oidc/);
  assert.match(deploy, /--max-instances=1 /);
  assert.deepEqual(first.posts.map(([path]) => path), ["/groups", "/projects", ...Array(3).fill("/projects/p-1/slides")]);
  assert.match(first.stdout, /Open https:\/\/patina-server-42\.us-east4\.run\.app\nSign in as admin/);
  assert.match(first.stdout, /gcloud secrets versions access latest --secret=patina-server-password --project=project-here/);

  const again = await runWith(o);
  assert.equal(again.status, 0, again.stderr);
  assert.ok(again.calls.some((c) => c.startsWith("run jobs execute") && c.includes("user;list")));
  assert.deepEqual(again.posts, [], "the login and the project are made once");
}));

test("a build of one's own runs from the bucket, without an image", inFolder(async (dir) => {
  const bundle = join(dir, "bundle");
  mkdirSync(join(bundle, "web"), { recursive: true });
  writeFileSync(join(bundle, "patina-server"), "");
  const r = await runWith({ dir, google: false, args: ["--run", "--bundle", bundle] });
  assert.equal(r.status, 0, r.stderr);
  assert.ok(r.calls.some((c) => /^storage cp \S+ gs:\/\/test-project-patina-server\/bundle\/[0-9a-f]{12}\.tar\.gz/.test(c)));
  assert.match(r.calls.find((c) => c.startsWith("run deploy")), /--image=docker\.io\/library\/ubuntu:24\.04 .*--args=\/bundle\/start\.sh,[0-9a-f]{12}\.tar\.gz,--config,/);
  assert.ok(!r.calls.some((c) => c.startsWith("artifacts repositories create")));
}));

test("a server without its slides is still a server", inFolder(async (dir) => {
  const r = await runWith({ dir, google: false, fill: false });
  assert.equal(r.status, 0, r.stderr);
  assert.match(r.stderr, /could not be filled/);
  assert.match(r.stdout, /Sign in as admin/);
}));

test("--remove deletes everything of the server it names, and nothing else", inFolder(async (dir) => {
  const other = await runWith({ dir, google: false, args: ["--remove", "someone-elses"] });
  assert.equal(other.status, 1);
  assert.match(other.stderr, /Nothing was deleted/);
  assert.ok(!other.calls.some((c) => /delete|storage rm/.test(c)));

  await runWith({ dir, google: false });
  const r = await runWith({ dir, google: false, args: ["--remove", "patina-server"] });
  assert.equal(r.status, 0, r.stderr);
  for (const what of ["run services delete patina-server ", "firestore databases update --database=patina-server --no-delete-protection", "firestore databases delete --database=patina-server ",
    "storage rm --recursive gs://test-project-patina-server ", "artifacts repositories delete patina-server ", "projects remove-iam-policy-binding test-project ",
    "iam service-accounts delete patina-server@test-project.iam.gserviceaccount.com ", "secrets delete patina-server-password ", "secrets delete patina-server-settings "])
    assert.ok(r.calls.some((c) => c.startsWith(what)), what);
  assert.match(r.calls.findLast((c) => c.includes(" delete ")), /secrets delete/, "the secrets go last");
}));

test("a server with the Google sign-in does not turn into one with a password", inFolder(async (dir) => {
  await runWith({ dir });
  const r = await runWith({ dir, google: false });
  assert.equal(r.status, 1);
  assert.match(r.stderr, /give its --settings/);
  assert.ok(!r.calls.some((c) => c.startsWith("run deploy")));
}));

test("with the Google sign-in it is set up once, then brought up to date", inFolder(async (dir) => {
  const first = await runWith({ dir });
  assert.equal(first.status, 0, first.stderr);
  const deploy = first.calls.find((c) => c.startsWith("run deploy patina-server "));
  for (const flag of ["--max-instances=1", "--min-instances=0", "--no-cpu-throttling", "--no-invoker-iam-check", "--service-account=patina-server@test-project.iam.gserviceaccount.com", "only-dir=shared", "--slides,/shared/slides", "PATINA_STREAM_CACHE_GB=0.25"])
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
  assert.doesNotMatch(toml(null), /auth/);
  assert.match(toml(SETTINGS), /groups_claim = "hd"\nrequired_groups = \["example\.org"\]/);
  assert.match(toml({ ...rest, allowed_emails: ["jo@gmail.com"] }), /allowed_emails = \["jo@gmail\.com"\]/);
  assert.ok(mostAMonth(3) < 500);
});
