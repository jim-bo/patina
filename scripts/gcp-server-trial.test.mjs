// node --test scripts/gcp-server-trial.test.mjs
// Nothing here reaches Google: a stand-in for `gcloud` answers, and a small
// stand-in for a Patina server runs here.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { mostItCosts } from "./gcp-server-trial.mjs";

const script = fileURLToPath(new URL("gcp-server-trial.mjs", import.meta.url));

/** The few answers the trial needs. `flaw`: what this server does wrong. */
function standIn(flaw) {
  const slides = [];
  let notes = { features: { type: "FeatureCollection", features: [] }, revision: 0 };
  let askedForServer = 0;
  const passes = new Set();
  const http = createServer(async (req, res) => {
    let text = "";
    for await (const part of req) text += part;
    const body = text && JSON.parse(text);
    passes.add(req.headers["x-serverless-authorization"]);
    const say = (value, status = 200) => res.writeHead(status).end(JSON.stringify(value));
    const path = req.url.replace("/api/v1", "");
    const what = `${req.method} ${path}`;
    if (what === "GET /server") {
      askedForServer += 1;
      if (askedForServer === 2 && flaw === "forgets") notes = { ...notes, revision: 0 };
      return say({});
    }
    if (what === "POST /auth/login") return say({ token: body.login });
    if (!req.headers.authorization) return say({}, 401);
    if (what === "POST /groups") return say({ id: 1, name: body.name });
    if (what === "POST /projects") return say({ id: "p" });
    if (what === "POST /projects/p/slides") return say({ id: slides.push({ id: `s${slides.length}`, uri: `/api/v1/images/${slides.length}` }) });
    if (what === "GET /projects/p/slides") return say(slides);
    if (what === "PUT /projects/p/slides/s0/annotations") {
      if (body.base_revision !== notes.revision && flaw !== "overwrites") return say({}, 409);
      notes = { features: body.features, revision: notes.revision + 1 };
      return say({ revision: notes.revision });
    }
    if (path === "/access-log/verify") return say({ ok: flaw !== "log broken", entries: 9 });
    if (path.endsWith("/annotations")) return say(notes);
    if (path.endsWith("/info")) return say({ tile_size: 256, levels: [{ width: 1000, height: 600 }] });
    if (path.includes("/tiles/")) return flaw === "no tiles" ? say({}, 500) : res.end("a tile");
    return say({});
  });
  return new Promise((done) => http.listen(0, "127.0.0.1", () => done({ url: `http://127.0.0.1:${http.address().port}`, passes, close: () => http.close() })));
}

async function runWith({ failAt, flaw } = {}) {
  const dir = mkdtempSync(join(tmpdir(), "gcp-server-"));
  const server = await standIn(flaw);
  try {
    for (const d of ["bin", "tmp"]) mkdirSync(join(dir, d));
    writeFileSync(
      join(dir, "bin/gcloud"),
      `#!/bin/bash
echo "$*" >> "${dir}/calls"
case "$*" in ${failAt ? `*"${failAt}"*) echo "refused" >&2; exit 1 ;;` : ""}
  "firestore databases create"*) echo "$*" | sed 's/.*--database=\\([^ ]*\\).*/\\1/' > "${dir}/database" ;;
  "firestore databases delete"*) rm "${dir}/database" ;;
  "firestore databases list"*) [ -f "${dir}/database" ] && echo "[{\\"name\\":\\"projects/p/databases/$(cat "${dir}/database")\\"}]" || echo "[]" ;;
  "firestore databases describe"*) echo '{"uid":"u-1","locationId":"us-east4"}' ;;
  "storage cp "*server.toml*) for f in "$@"; do case "$f" in *server.toml) cp "$f" "${dir}/settings" ;; esac; done ;;
  "auth print-identity-token"*) echo "THE-PASS" ;;
  "run deploy"*) echo '{"status":{"url":"${server.url}"}}' ;;
  "run jobs execute"*) echo '{"metadata":{"name":"x-1"}}' ;;
  "run jobs executions describe"*) echo '{"status":{"startTime":"2026-01-01T00:00:00Z","completionTime":"2026-01-01T00:05:00Z","succeededCount":1}}' ;;
  *) echo "[]" ;;
esac
`,
      { mode: 0o755 },
    );
    const key = { type: "service_account", project_id: "test-project", client_email: "t@example.com", private_key: "THE-SECRET-PART" };
    const child = spawn(process.execPath, [script, "--run", "--program", "/dev/null", "--every", "1", "--viewers", "3", "--seconds", "1"], {
      env: { PATH: `${dir}/bin:${process.env.PATH}`, TMPDIR: join(dir, "tmp"), GCP_SA_KEY_B64: Buffer.from(JSON.stringify(key)).toString("base64") },
    });
    let stdout = "";
    let stderr = "";
    child.stdout.on("data", (d) => (stdout += d));
    child.stderr.on("data", (d) => (stderr += d));
    const status = await new Promise((done) => child.on("close", done));
    const read = (f) => {
      try {
        return readFileSync(join(dir, f), "utf8");
      } catch {
        return "";
      }
    };
    return { status, stdout, stderr, settings: read("settings"), calls: read("calls").trim().split("\n"), passes: server.passes, left: readdirSync(join(dir, "tmp")).filter((f) => f.startsWith("patina-")) };
  } finally {
    server.close();
    rmSync(dir, { recursive: true, force: true });
  }
}

function allGone(r) {
  assert.deepEqual(r.left, []);
  const said = r.stdout + r.stderr;
  const password = /PATINA_PASSWORD=(\S+)/.exec(r.calls.join("\n"))?.[1] ?? "THE-PASS";
  for (const secret of ["THE-SECRET-PART", "THE-PASS", password]) assert.ok(!said.includes(secret), "a secret was printed");
  for (const c of ["run services delete patina-server-trial", "run jobs delete patina-server-trial", "storage rm --recursive gs://test-project-patina-server-trial"]) {
    assert.ok(r.calls.some((x) => x.startsWith(c)), c);
  }
}

test("a run says how it went and removes everything", async () => {
  assert.ok(mostItCosts({ viewers: 40, seconds: 60 }) < 1);
  const r = await runWith();
  assert.equal(r.status, 0, r.stderr);
  const said = JSON.parse(r.stdout.slice(r.stdout.indexOf("{")));
  assert.ok(said.all_there && said.access_log_entries === 9 && said.looking.tile.done > 0, r.stdout);
  assert.deepEqual([said.set_up_s, said.looking.failed], [300, {}]);
  allGone(r);
  assert.ok(r.calls.some((c) => c.startsWith("firestore databases delete --database=patina-server-trial-")));
  const deploy = r.calls.find((c) => c.startsWith("run deploy"));
  for (const flag of ["--no-allow-unauthenticated", "--max-instances=1", "--service-account=t@example.com"]) assert.ok(deploy.includes(flag), deploy);
  assert.ok(!deploy.includes("PATINA_PASSWORD"), "the server does not need the password");
  assert.ok(r.calls.some((c) => c.includes("--public-access-prevention")), "the bucket is private");
  assert.deepEqual([...r.passes], ["Bearer THE-PASS"]);
  assert.match(r.settings, /backend = "firestore"\naddress = "mongodb:\/\/u-1\.us-east4\..*\nname = "patina-server-trial-\w+"\nfiles = "gs:\/\/test-project-patina-server-trial\/files"/);
});

test("a server that loses something fails the run", async () => {
  for (const [flaw, why] of [["overwrites", /two saves at once: 200,200/], ["forgets", /annotations are missing/], ["log broken", /the access log/]]) {
    const r = await runWith({ flaw });
    assert.equal(r.status, 1, r.stdout);
    assert.match(r.stderr, why);
    allGone(r);
  }
});

test("tiles that fail are counted", async () => {
  const r = await runWith({ flaw: "no tiles" });
  const said = JSON.parse(r.stdout.slice(r.stdout.indexOf("{")));
  assert.ok(said.looking.failed["tile: 500"] > 0 && said.looking.tile.done === 0, r.stdout);
});

test("a run that is refused halfway removes what it made", async () => {
  for (const failAt of ["storage buckets create", "run jobs create", "run deploy"]) {
    const r = await runWith({ failAt });
    assert.equal(r.status, 1, r.stdout);
    allGone(r);
    assert.ok(r.calls.some((c) => c.startsWith("firestore databases delete")), failAt);
  }
});
