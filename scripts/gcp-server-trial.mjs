#!/usr/bin/env node
// A whole Patina server on Google Cloud (planning/google-cloud.md, the database):
// one copy on Cloud Run or several, its records in Firestore and its files in a bucket.
// Does it work for people, does it lose anything when the copy is replaced,
// and how fast is it?
//
//   node scripts/gcp-server-trial.mjs               say what would happen and the
//                                                   most it could cost; touch nothing
//   node scripts/gcp-server-trial.mjs --run         do it, then remove everything
//   node scripts/gcp-server-trial.mjs --remove      only remove what a run made
//   node scripts/gcp-server-trial.mjs --url URL     only use a server that runs already,
//                                                   whose administrator `admin` has the
//                                                   password in PATINA_PASSWORD; it leaves
//                                                   people and a project behind
//
// --run COSTS MONEY: ask the owner first. Only public slides are used, and the
// people are made up. Nobody without the Google project's permission can reach
// the server.
//
// Options: --copies 1  how many copies of the server share the work
//          --viewers 40  --seconds 60  --region us-east4  --out FILE.json
//          --shared DIR  with --url: a folder that this computer and the server
//                        both see, to try scans, a model and a de-identified copy
//          --login  use the gcloud sign-in already here (Cloud Shell), not a key
//          --project ID  needed with --login
//
// The Google key, what has to be switched on and the machine to build on are
// as in scripts/gcp-firestore-test.mjs.
import { execFileSync } from "node:child_process";
import { randomBytes } from "node:crypto";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { rootCertificates } from "node:tls";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";
import { address } from "./gcp-firestore-test.mjs";
import { percentile, publicSlides } from "./gcp-tile-test.mjs";
import { ROOT, cleanly, say, sleep } from "./gcp.mjs";
import { filesThere, noiseScan, noiseSlide, shareFiles } from "./server-trial-files.mjs";

const NAME = "patina-server-trial";
const CPU = 2;
const MEMORY_GB = 4;
/** The job is stopped after this; it waits for Firestore's indexes. */
const TIMEOUT = 1200;
/** Made here: a slide of 48 MB and a scan of 21 MB (Cloud Run takes 32 MB at once). */
const SLIDE = "noise.tif";
const SLIDE_WIDTH = 4096;
const SLICES = 40;
// List prices, read 2026-12-24, as in the two scripts above.
const SECOND = CPU * 0.000024 + MEMORY_GB * 0.0000025;
const READ = 0.05 / 1e6;
const WRITE = 0.26 / 1e6;
const EGRESS_GB = 0.12;

/** The most a run can cost in dollars: the job until it is stopped, the
 * servers busy for half an hour, and far more records and tiles than it can
 * handle. */
export function mostItCosts({ viewers, seconds, copies = 1 }) {
  const gigabytes = (viewers * 10 * seconds * 40) / 1e6;
  return (TIMEOUT + 1800 * copies) * SECOND + 1e6 * (READ + WRITE) + gigabytes * EGRESS_GB;
}

// ---- people using a server ----

class Person {
  constructor(server, login, token) {
    Object.assign(this, { server, login, token });
  }
  async raw(method, path, body, type = "application/json") {
    const pass = await this.server.pass();
    const start = performance.now();
    const r = await fetch(`${this.server.url}${path}`, {
      method,
      headers: {
        ...(body && { "content-type": type }),
        ...(this.token && { authorization: `Bearer ${this.token}` }),
        // Cloud Run's own check, beside Patina's.
        ...(pass && { "x-serverless-authorization": `Bearer ${pass}` }),
      },
      body: Buffer.isBuffer(body) ? body : body && JSON.stringify(body),
      signal: AbortSignal.timeout(120_000),
    });
    const bytes = Buffer.from(await r.arrayBuffer());
    return { status: r.status, bytes, ms: performance.now() - start };
  }
  async ask(method, path, body) {
    const r = await this.raw(method, `/api/v1${path}`, body);
    if (r.status >= 300) throw new Error(`${this.login}: ${method} ${path}: ${r.status} ${r.bytes.toString().slice(0, 300)}`);
    return r.bytes.length ? JSON.parse(r.bytes) : null;
  }
  static async signIn(server, login, password) {
    const { token } = await new Person(server, login).ask("POST", "/auth/login", { login, password, client: "trial" });
    return new Person(server, login, token);
  }
}

const point = (id, x) => ({
  type: "Feature", id, geometry: { type: "Point", coordinates: [x, 10] },
  properties: { objectType: "annotation", name: id },
});
const features = (list) => ({ type: "FeatureCollection", features: list });
const names = (set) => set.features.features.map((f) => f.id).sort().join();
const must = (ok, what) => {
  if (!ok) throw new Error(`WRONG: ${what}`);
};

/** People, a group, a project with slides, and annotations by two at once. */
export async function setTheScene(server, password, slides) {
  const tag = randomBytes(3).toString("hex");
  const [a, b] = [`alice-${tag}`, `bob-${tag}`];
  const admin = await Person.signIn(server, "admin", password);
  for (const login of [a, b]) await admin.ask("POST", "/users", { login, password });
  const group = await admin.ask("POST", "/groups", { name: `lab-${tag}`, level: "read-annotate" });
  for (const login of [a, b]) await admin.ask("PUT", `/groups/${group.id}/members/${login}`, { role: "member" });
  const alice = await Person.signIn(server, a, password);
  const bob = await Person.signIn(server, b, password);
  const project = (await alice.ask("POST", "/projects", { name: "Trial", group: group.name })).id;
  const at = `/projects/${project}/slides`;
  const added = [];
  for (const uri of slides) {
    const start = performance.now();
    await admin.ask("POST", at, { name: uri.split("/").at(-1), uri });
    added.push(performance.now() - start);
  }
  const all = await bob.ask("GET", at);
  must(all.length === slides.length, `${all.length} slides instead of ${slides.length}`);

  const notes = `${at}/${all[0].id}/annotations`;
  await alice.ask("PUT", notes, { features: features([point("a1", 1)]), base_revision: 0 });
  const seen = await bob.ask("GET", notes);
  must(names(seen) === "a1", "bob does not see alice's annotation");
  // Both start from the same revision: one is told to look again.
  const both = await Promise.all(
    [alice, bob].map((p, i) =>
      p.raw("PUT", `/api/v1${notes}`, { features: features([...seen.features.features, point(`both${i}`, 2)]), base_revision: seen.revision }),
    ),
  );
  must(both.map((r) => r.status).sort().join() === "200,409", `two saves at once: ${both.map((r) => r.status)}`);
  const now = await bob.ask("GET", notes);
  must(now.revision === seen.revision + 1, "not one save more");
  return { admin, alice, bob, project, at, slides: all, notes, expect: { names: names(now), revision: now.revision }, add_slide_ms: Math.round(percentile(added.sort((x, y) => x - y), 0.5)) };
}

/** What was there is there, for someone who does not sign in again. */
export async function allThere(scene) {
  const all = await scene.alice.ask("GET", scene.at);
  must(all.length === scene.slides.length, "slides are missing");
  const now = await scene.bob.ask("GET", scene.notes);
  must(names(now) === scene.expect.names && now.revision === scene.expect.revision, "annotations are missing");
  // Who looked at the slides is known, and no entry was lost or changed.
  const log = await scene.admin.ask("GET", "/access-log/verify");
  must(log.ok && log.entries >= scene.slides.length, `the access log: ${JSON.stringify(log)}`);
  scene.logged = log.entries;
}

/** Many people, each going from slide to slide and looking around. */
export async function manyLook(scene, { viewers, seconds }) {
  const people = [scene.alice, scene.bob];
  const times = { open: [], tile: [], annotations: [] };
  const failed = {};
  let megabytes = 0;
  const end = performance.now() + seconds * 1000;
  await Promise.all(
    Array.from({ length: viewers }, async (_, i) => {
      const who = people[i % 2];
      const ask = async (kind, path) => {
        let status;
        try {
          const r = await who.raw("GET", path);
          megabytes += r.bytes.length / 1e6;
          if (r.status === 200) {
            times[kind].push(r.ms);
            return r.bytes;
          }
          status = r.status;
        } catch (e) {
          status = e.name;
        }
        const what = `${kind}: ${status}`;
        failed[what] = (failed[what] ?? 0) + 1;
        await sleep(500);
        return null;
      };
      for (let n = i; performance.now() < end; n++) {
        const slide = scene.slides[n % scene.slides.length];
        const info = await ask("open", `${slide.uri}/info`);
        await ask("annotations", `/api/v1${scene.at}/${slide.id}/annotations`);
        if (!info) continue;
        const { levels, tile_size } = JSON.parse(info);
        for (let t = 0; t < 20 && performance.now() < end; t++) {
          const l = Math.floor(Math.random() * Math.min(3, levels.length));
          const some = (length) => Math.floor(Math.random() * Math.ceil(length / tile_size));
          await ask("tile", `${slide.uri}/tiles/${l}/${some(levels[l].width)}/${some(levels[l].height)}`);
        }
      }
    }),
  );
  const out = { viewers, seconds, megabytes: Math.round(megabytes), failed };
  for (const [kind, ms] of Object.entries(times)) {
    ms.sort((a, b) => a - b);
    out[kind] = { done: ms.length, p50_ms: Math.round(percentile(ms, 0.5)), p95_ms: Math.round(percentile(ms, 0.95)) };
  }
  return out;
}

/** Alice has `count` windows open, each at whichever copy answers. Each
 * hears of every change that is saved, and an agent of hers can use each.
 * With several copies some of that goes from one copy to another, and
 * takes longer. */
export async function windowsHear(scene, count) {
  const { alice, bob } = scene;
  const pass = await alice.server.pass();
  const headers = { authorization: `Bearer ${alice.token}`, ...(pass && { "x-serverless-authorization": `Bearer ${pass}` }) };
  const windows = await Promise.all(
    Array.from({ length: count }, (_, n) => new Promise((ready, fail) => {
      const socket = new WebSocket(`${alice.server.url.replace(/^http/, "ws")}/api/v1/viewers/connect`, { headers });
      const heard = new Map();
      const w = { socket, heard };
      socket.onopen = () => socket.send(JSON.stringify({ type: "hello", name: `window ${n}`, kind: "desktop", tools: [{ name: "look" }] }));
      socket.onerror = () => fail(new Error(`WRONG: window ${n} could not connect`));
      socket.onmessage = ({ data }) => {
        const m = JSON.parse(data);
        if (m.type === "welcome") ready(Object.assign(w, { id: m.id }));
        if (m.type === "changed") heard.set(m.revision, performance.now());
        if (m.type === "call") socket.send(JSON.stringify({ type: "result", id: m.id, result: { content: [{ type: "text", text: `window ${n}` }] } }));
      };
    })),
  );
  const sorted = (ms) => ms.sort((a, b) => a - b);
  const said = (ms) => ({ done: ms.length, p50_ms: Math.round(percentile(ms, 0.5)), p95_ms: Math.round(percentile(ms, 0.95)) });
  try {
    const listed = await alice.ask("GET", "/viewers");
    must(windows.every((w) => listed.viewers.some((v) => v.id === w.id)), `${listed.viewers.length} windows listed instead of ${count}`);

    const heard = [];
    for (let i = 0; i < 5; i++) {
      const now = await bob.ask("GET", scene.notes);
      const { revision } = await bob.ask("PUT", scene.notes, { features: features([...now.features.features, point(`w${i}`, 3)]), base_revision: now.revision });
      const saved = performance.now();
      scene.expect = { names: names({ features: features([...now.features.features, point(`w${i}`, 3)]) }), revision };
      while (!windows.every((w) => w.heard.has(revision))) {
        must(performance.now() - saved < 15_000, `${windows.filter((w) => !w.heard.has(revision)).length} of ${count} windows did not hear of a change`);
        await sleep(20);
      }
      for (const w of windows) heard.push(Math.max(0, w.heard.get(revision) - saved));
    }

    const answered = [];
    for (const [n, w] of windows.entries()) {
      for (let i = 0; i < 3; i++) {
        const start = performance.now();
        const answer = await alice.ask("POST", "/viewers/call", { viewer: w.id, tool: "look" });
        must(answer.content[0].text === `window ${n}`, "another window answered");
        answered.push(performance.now() - start);
      }
    }
    return { windows: count, heard_of_a_change: said(sorted(heard)), answered_an_agent: said(sorted(answered)) };
  } finally {
    for (const w of windows) w.socket.close();
  }
}

/** The first answer of a copy that has just started. */
async function firstAnswer(server) {
  const r = await new Person(server, "nobody").raw("GET", "/api/v1/server");
  must(r.status === 200, `the server answers ${r.status}: ${r.bytes.toString().slice(0, 300)}`);
  return Math.round(r.ms);
}

// ---- Google Cloud ----

const TASK = `set -eu
cp /work/patina-server /tmp/patina-server
chmod +x /tmp/patina-server
export SSL_CERT_FILE=/work/roots.pem
exec /tmp/patina-server --data /tmp/data --config /work/server.toml "$@"
`;

const bucket = (gcloud) => `gs://${gcloud.project}-${NAME}`;
const last = (x) => (x.metadata?.name ?? x.name ?? "").split("/").at(-1);

function remove(gcloud, o) {
  say("Removing what the trial made");
  const left = [];
  const region = `--region=${o.region}`;
  const databases = () =>
    (gcloud.run(["firestore", "databases", "list"], { may_fail: true }) ?? []).map(last).filter((n) => n.startsWith(`${NAME}-`));
  gcloud.run(["run", "services", "delete", NAME, region], { may_fail: true });
  gcloud.run(["run", "jobs", "delete", NAME, region], { may_fail: true });
  gcloud.run(["storage", "rm", "--recursive", bucket(gcloud)], { may_fail: true });
  for (const d of databases()) gcloud.run(["firestore", "databases", "delete", `--database=${d}`], { may_fail: true });
  const still = (what, name, look) => {
    if ((gcloud.run(look) ?? []).some((x) => last(x) === name)) left.push(what);
  };
  still("the Cloud Run service", NAME, ["run", "services", "list", region]);
  still("the Cloud Run job", NAME, ["run", "jobs", "list", region]);
  still("the bucket", bucket(gcloud).slice(5), ["storage", "buckets", "list"]);
  left.push(...databases().map((d) => `the database ${d}`));
  if (left.length) throw new Error(`STILL THERE, and may cost money: ${left.join(", ")} (${NAME} in ${gcloud.project}). Run --remove again.`);
  say("Nothing is left");
}

export function build() {
  say("Building the server");
  const env = { ...process.env };
  delete env.GCP_SA_KEY_B64;
  execFileSync("cargo", ["build", "--release", "-p", "patina-server", "--features", "firestore"], { cwd: ROOT, env, stdio: "inherit" });
  return join(ROOT, "target/release/patina-server");
}

/** Run one of the server's own commands beside its database. */
const command = (gcloud, o, words) => runJob(gcloud, { ...o, name: NAME }, ["/work/task.sh", ...words]);

/** Run the Cloud Run job `o.name` with these arguments, to its end. */
export async function runJob(gcloud, o, words) {
  const region = `--region=${o.region}`;
  const args = `--args=^;^${words.join(";")}`;
  const execution = gcloud.run(["run", "jobs", "execute", o.name, region, args, "--async"]).metadata.name;
  const began = Date.now();
  for (;;) {
    await sleep(o.every);
    const s = gcloud.run(["run", "jobs", "executions", "describe", execution, region]).status ?? {};
    if (s.completionTime) {
      if (s.succeededCount) return Math.round((Date.parse(s.completionTime) - Date.parse(s.startTime)) / 1000);
      messages(gcloud, "job", o.name);
      throw new Error(`patina-server ${words.slice(-3).join(" ")} failed`);
    }
    if (Date.now() - began > (TIMEOUT + 300) * 1000) throw new Error("the job did not end in time");
  }
}

/** The last lines the server or the job wrote, while they are still there. */
export function messages(gcloud, kind, name = NAME) {
  const of = kind === "job" ? 'resource.type="cloud_run_job"' : 'resource.type="cloud_run_revision"';
  const log = gcloud.run(["logging", "read", `${of} AND "${name}" AND NOT textPayload:"gcsfuse"`, "--limit=60"], { may_fail: true }) ?? [];
  for (const l of log.reverse()) if (l.textPayload) console.error(l.textPayload.slice(0, 500));
}

async function trial(gcloud, o, work, program) {
  say(`Setting up in ${o.region}`);
  const to = bucket(gcloud);
  const region = `--region=${o.region}`;
  const name = `${NAME}-${randomBytes(3).toString("hex")}`;
  const password = randomBytes(18).toString("base64url");
  gcloud.run([
    "firestore", "databases", "create", `--database=${name}`, `--location=${o.region}`,
    "--edition=enterprise", "--enable-mongodb-compatible-data-access",
  ]);
  const database = gcloud.run(["firestore", "databases", "describe", `--database=${name}`]);
  gcloud.run([
    "storage", "buckets", "create", to, `--location=${o.region}`,
    "--uniform-bucket-level-access", "--public-access-prevention", "--soft-delete-duration=0",
  ]);
  writeFileSync(join(work, "roots.pem"), `${rootCertificates.join("\n")}\n`);
  writeFileSync(join(work, "task.sh"), TASK);
  writeFileSync(
    join(work, "server.toml"),
    `[database]\nbackend = "firestore"\naddress = "${address(database, name)}"\nname = "${name}"\nfiles = "${to}/files"\nshared = "/shared"\n`,
  );
  // The folder has to be there before it is mounted.
  writeFileSync(join(work, SLIDE), noiseSlide(SLIDE_WIDTH));
  gcloud.run(["storage", "cp", join(work, SLIDE), `${to}/shared/${SLIDE}`]);
  gcloud.run(["storage", "cp", program, `${to}/patina-server`]);
  gcloud.run(["storage", "cp", ...["roots.pem", "task.sh", "server.toml"].map((f) => join(work, f)), `${to}/`]);
  const machine = [
    region, "--image=docker.io/library/ubuntu:24.04", "--command=bash", `--cpu=${CPU}`, `--memory=${MEMORY_GB}Gi`,
    ...(gcloud.account ? [`--service-account=${gcloud.account}`] : []),
    `--add-volume=name=work,type=cloud-storage,bucket=${to.slice(5)},readonly=true`, "--add-volume-mount=volume=work,mount-path=/work",
    `--add-volume=name=shared,type=cloud-storage,bucket=${to.slice(5)},mount-options=only-dir=shared`, "--add-volume-mount=volume=shared,mount-path=/shared",
  ];

  say("Making the indexes and the first account");
  gcloud.run(["run", "jobs", "create", NAME, ...machine, "--tasks=1", "--max-retries=0", `--task-timeout=${TIMEOUT}s`, `--set-env-vars=PATINA_PASSWORD=${password}`]);
  const setup = await command(gcloud, o, ["user", "add", "admin", "--admin"]);

  say("Starting the server");
  const service = gcloud.run([
    "run", "deploy", NAME, ...machine, "--no-allow-unauthenticated", "--port=8080",
    "--args=/work/task.sh,--addr,0.0.0.0:8080,--https-proxy,--slides,/shared",
    // All the copies from the start, so that a run shows what they do together.
    `--min-instances=${o.copies > 1 ? o.copies : 0}`, `--max-instances=${o.copies}`, "--concurrency=200", "--timeout=300", "--cpu-boost",
  ]);
  const url = service.status.url;
  let token = { value: null, until: 0 };
  const server = {
    url,
    pass: () => {
      if (Date.now() > token.until) {
        const args = ["auth", "print-identity-token"];
        if (gcloud.account) args.push(`--audiences=${url}`);
        token = { value: gcloud.text(args), until: Date.now() + 45 * 60_000 };
      }
      return token.value;
    },
  };
  try {
    await firstAnswer(server);
    say("People, a project, slides and annotations");
    const scene = await setTheScene(server, password, publicSlides(4));
    say(`${o.viewers} people looking for ${o.seconds} s`);
    const windows = await windowsHear(scene, 6);
    const looking = await manyLook(scene, o);
    say("A scan, a model and a de-identified copy");
    const files = await shareFiles(scene, `/shared/${SLIDE}`, noiseScan(SLICES));
    say("Replacing the copy with a new, empty one");
    gcloud.run(["run", "services", "update", NAME, region, "--update-env-vars=PATINA_TRIAL=2"]);
    const after = await firstAnswer(server);
    await allThere(scene);
    const files_after = await filesThere(scene);
    return { region: o.region, copies: o.copies, set_up_s: setup, add_slide_ms: scene.add_slide_ms, windows, looking, files, files_after, first_answer_after_replacing_ms: after, all_there: true, access_log_entries: scene.logged };
  } catch (e) {
    messages(gcloud, "service");
    throw e;
  }
}

async function main() {
  const { values: v } = parseArgs({
    options: {
      run: { type: "boolean" }, remove: { type: "boolean" }, login: { type: "boolean" },
      url: { type: "string" }, project: { type: "string" }, out: { type: "string" },
      region: { type: "string", default: "us-east4" },
      viewers: { type: "string", default: "40" }, seconds: { type: "string", default: "60" },
      copies: { type: "string", default: "1" },
      // For the script's own test, and to use --url without the internet.
      program: { type: "string" }, every: { type: "string", default: "10000" }, slides: { type: "string" }, shared: { type: "string" },
    },
  });
  const o = { ...v, viewers: Number(v.viewers), seconds: Number(v.seconds), copies: Number(v.copies), every: Number(v.every) };
  for (const n of ["viewers", "seconds", "copies"]) {
    if (!Number.isInteger(o[n]) || o[n] < 1) throw new Error(`${n} must be a whole number above 0`);
  }
  let result;
  if (o.url) {
    if (!process.env.PATINA_PASSWORD) throw new Error("--url needs the administrator's password in PATINA_PASSWORD");
    const server = { url: o.url.replace(/\/$/, ""), pass: () => null };
    const scene = await setTheScene(server, process.env.PATINA_PASSWORD, o.slides ? o.slides.split(",") : publicSlides(4));
    const windows = await windowsHear(scene, 6);
    const looking = await manyLook(scene, o);
    let files;
    if (o.shared) {
      const slide = join(resolve(o.shared), SLIDE);
      writeFileSync(slide, noiseSlide(SLIDE_WIDTH));
      files = await shareFiles(scene, slide, noiseScan(SLICES));
    }
    await allThere(scene);
    result = { add_slide_ms: scene.add_slide_ms, windows, looking, files, all_there: true, access_log_entries: scene.logged };
  } else if (o.run || o.remove) {
    const work = mkdtempSync(join(tmpdir(), "patina-server-trial-"));
    process.on("exit", () => rmSync(work, { recursive: true, force: true }));
    const program = o.remove ? null : (o.program ?? build());
    result = await cleanly(o, remove, (gcloud) => trial(gcloud, o, work, program));
  } else {
    console.log(`This would, in ${o.region}:
  1. build the server here;
  2. make a Firestore database and a private bucket, and add the first account;
  3. start ${o.copies === 1 ? "one copy" : `${o.copies} copies`} of the server on Cloud Run that only this project can reach;
  4. let two made-up people share a project of public slides and annotate it at once,
     with windows open that hear of each change and that an agent can use;
  5. let ${o.viewers} viewers look for ${o.seconds} seconds;
  6. send a scan of noise, download a model and make a de-identified copy of a slide
     of noise, and read each through every copy;
  7. replace ${o.copies === 1 ? "the copy with an empty one" : "the copies with empty ones"}, and check that everything is still there;
  8. remove everything it made.
It takes about 15 minutes and costs at most about $${mostItCosts(o).toFixed(2)} at list prices.
Nothing was done. Add --run to do it, with the owner's OK.`);
    return;
  }
  if (!result) return;
  const text = JSON.stringify(result, null, 2);
  if (o.out) writeFileSync(o.out, `${text}\n`);
  console.log(text);
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main().catch((e) => {
    console.error(e.message);
    process.exitCode = 1;
  });
}
