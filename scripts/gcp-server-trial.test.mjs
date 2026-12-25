// node --test scripts/gcp-server-trial.test.mjs
// Nothing here reaches Google: a stand-in for `gcloud` answers, and a small
// stand-in for a Patina server runs here.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { mostItCosts } from "./gcp-server-trial.mjs";

const script = fileURLToPath(new URL("gcp-server-trial.mjs", import.meta.url));

/** The server's end of a WebSocket, for short messages of text. */
function socket(req, stream, hear) {
  const accept = createHash("sha1").update(`${req.headers["sec-websocket-key"]}258EAFA5-E914-47DA-95CA-C5AB0DC85B11`).digest("base64");
  stream.write(`HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: ${accept}\r\n\r\n`);
  let left = Buffer.alloc(0);
  stream.on("error", () => {});
  stream.on("data", (d) => {
    left = Buffer.concat([left, d]);
    while (left.length >= 6) {
      const long = (left[1] & 127) === 126;
      const at = long ? 8 : 6;
      if (left.length < at) return;
      const length = long ? left.readUInt16BE(2) : left[1] & 127;
      if (left.length < at + length) return;
      const [mask, data] = [left.subarray(at - 4, at), left.subarray(at, at + length)];
      if ((left[0] & 15) === 8) return void stream.end();
      hear(JSON.parse(data.map((b, i) => b ^ mask[i % 4]).toString()));
      left = left.subarray(at + length);
    }
  });
  return (message) => {
    const data = Buffer.from(JSON.stringify(message));
    stream.write(Buffer.concat([Buffer.from([129, data.length]), data]));
  };
}

/** The few answers the trial needs. `flaw`: what this server does wrong. */
function standIn(flaw) {
  const slides = [];
  let notes = { features: { type: "FeatureCollection", features: [] }, revision: 0 };
  let askedForServer = 0;
  const passes = new Set();
  const windows = [];
  let scan;
  const http = createServer(async (req, res) => {
    const parts = [];
    for await (const part of req) parts.push(part);
    const sent = Buffer.concat(parts);
    const body = req.headers["content-type"] === "application/json" && JSON.parse(sent);
    passes.add(req.headers["x-serverless-authorization"]);
    const say = (value, status = 200) => res.writeHead(status).end(JSON.stringify(value));
    const path = req.url.replace("/api/v1", "");
    const what = `${req.method} ${path}`;
    if (what === "GET /server") {
      askedForServer += 1;
      if (askedForServer === 2 && flaw === "forgets") notes = { ...notes, revision: 0 };
      if (askedForServer === 2 && flaw === "loses a scan") scan = Buffer.alloc(0);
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
      for (const w of windows.slice(flaw === "tells one less" ? 1 : 0)) w.send({ type: "changed", revision: notes.revision });
      return say({ revision: notes.revision });
    }
    if (what === "GET /viewers") return say({ viewers: windows.map((_, i) => ({ id: `v${i}` })) });
    if (what === "POST /viewers/call") {
      const w = windows[Number(body.viewer.slice(1))];
      w.answered = say;
      return w.send({ type: "call", id: 1, tool: body.tool });
    }
    if (what === "POST /projects/p/dicomweb/studies") return (scan = sent), say({});
    if (path.endsWith("/instances")) return say(Array(slicesIn(scan)).fill({}));
    // Every slice at once, which holds the one that was asked for.
    if (path.includes("/instances/")) return res.end(scan);
    if (what === "POST /analysis/models/download") return say({ id: "j", state: "running" });
    if (what === "GET /jobs/j") return say({ id: "j", state: flaw === "no model" ? "failed" : "done" });
    if (what === "GET /analysis/detectors") return say({ detectors: [{ id: "stardist-he" }] });
    if (what === "POST /projects/p/review/copy") {
      slides.push({ id: "copy", uri: "/api/v1/images/copy" });
      return say({ slide: "copy" });
    }
    if (path === "/access-log/verify") return say({ ok: flaw !== "log broken", entries: 9 });
    if (path.endsWith("/annotations")) return say(notes);
    if (path.endsWith("/info")) return say({ tile_size: 256, levels: [{ width: 1000, height: 600 }] });
    if (path.includes("/tiles/")) return flaw === "no tiles" && !path.includes("/copy/") ? say({}, 500) : res.end("a tile");
    return say({});
  });
  http.on("upgrade", (req, stream) => {
    passes.add(req.headers["x-serverless-authorization"]);
    const w = {};
    w.send = socket(req, stream, (m) => {
      if (m.type === "hello") w.send({ type: "welcome", id: `v${windows.push(w) - 1}` });
      if (m.type === "result") w.answered(m.result);
    });
  });
  return new Promise((done) => http.listen(0, "127.0.0.1", () => done({ url: `http://127.0.0.1:${http.address().port}`, passes, close: () => http.close() })));
}

/** A slice starts with 128 empty bytes and "DICM"; its picture may hold those letters too. */
function slicesIn(sent) {
  return sent.toString("latin1").split(`${"\0".repeat(128)}DICM`).length - 1;
}

async function runWith({ failAt, flaw, more = [] } = {}) {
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
    const child = spawn(process.execPath, [script, "--run", "--program", "/dev/null", "--every", "1", "--viewers", "3", "--seconds", "1", ...more], {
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

test("a picture that says DICM is not another slice", () => {
  const slice = Buffer.concat([Buffer.alloc(128), Buffer.from("DICM, and a picture: \x07\x01DICM\x03")]);
  assert.equal(slicesIn(Buffer.concat([slice, slice])), 2);
});

test("a run says how it went and removes everything", async () => {
  assert.ok(mostItCosts({ viewers: 40, seconds: 60 }) < 1);
  const r = await runWith();
  assert.equal(r.status, 0, r.stderr);
  const said = JSON.parse(r.stdout.slice(r.stdout.indexOf("{")));
  assert.ok(said.all_there && said.access_log_entries === 9 && said.looking.tile.done > 0, r.stdout);
  assert.deepEqual([said.set_up_s, said.looking.failed], [300, {}]);
  assert.deepEqual([said.windows.heard_of_a_change.done, said.windows.answered_an_agent.done], [30, 18]);
  for (const when of [said.files, said.files_after]) assert.ok(when.get_slice.p50_ms >= 0 && when.deidentified_slide.open_ms >= 0, r.stdout);
  allGone(r);
  assert.ok(r.calls.some((c) => c.startsWith("firestore databases delete --database=patina-server-trial-")));
  const deploy = r.calls.find((c) => c.startsWith("run deploy"));
  for (const flag of ["--no-allow-unauthenticated", "--max-instances=1", "--service-account=t@example.com", "only-dir=shared", "--slides,/shared"]) assert.ok(deploy.includes(flag), deploy);
  assert.ok(!deploy.includes("PATINA_PASSWORD"), "the server does not need the password");
  assert.ok(r.calls.some((c) => c.includes("--public-access-prevention")), "the bucket is private");
  assert.deepEqual([...r.passes], ["Bearer THE-PASS"]);
  assert.match(r.settings, /backend = "firestore"\naddress = "mongodb:\/\/u-1\.us-east4\..*\nname = "patina-server-trial-\w+"\nfiles = "gs:\/\/test-project-patina-server-trial\/files"\nshared = "\/shared"/);
});

test("a server that loses something fails the run", async () => {
  const flaws = [["overwrites", /two saves at once: 200,200/], ["forgets", /annotations are missing/], ["log broken", /the access log/], ["tells one less", /1 of 6 windows did not hear/], ["loses a scan", /0 slices instead of 40/], ["no model", /downloading a model/]];
  await Promise.all(flaws.map(async ([flaw, why]) => {
    const r = await runWith({ flaw });
    assert.equal(r.status, 1, r.stdout);
    assert.match(r.stderr, why);
    allGone(r);
  }));
});

test("several copies run from the start", async () => {
  const most = (copies) => mostItCosts({ viewers: 40, seconds: 60, copies });
  assert.ok(most(3) > most(1) && most(3) < 1.5);
  const r = await runWith({ more: ["--copies", "3"] });
  assert.equal(r.status, 0, r.stderr);
  const deploy = r.calls.find((c) => c.startsWith("run deploy"));
  for (const flag of ["--min-instances=3", "--max-instances=3"]) assert.ok(deploy.includes(flag), deploy);
  allGone(r);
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
