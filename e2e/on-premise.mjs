#!/usr/bin/env node
// Runs deploy/on-premise as a site would, with the guided demos' slides:
//
//   node e2e/on-premise.mjs [--part site|patient-data] [--image NAME] [--keep]
//
// 1. a server and a worker: sign in, look at a slide, detect cells on the
//    worker, and find it all again after a restart;
// 2. a slide in a bucket (Versity S3 Gateway): looked at twice, read once;
// 3. a worker alone, set up for that server from another folder;
// 4. a backup taken while the server runs, restored on a server whose
//    network has no way out.
//
// Then (--part patient-data), on another server: PHI mode with single sign-on
// from Keycloak, over HTTPS with an in-house certificate authority. Someone
// signs in on Keycloak's page, passwords are refused, the worker still works
// and the access log holds what was looked at.
//
// Needs Docker with compose, sqlite3 and rclone, and root or a user that may
// read files of user 10001 (the backup reads the server's data folder).
// Each part takes about a minute. --keep leaves the folder and the containers.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { cpSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import https from "node:https";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const args = process.argv.slice(2);
const image = args.includes("--image") ? args[args.indexOf("--image") + 1] : "ghcr.io/jim-bo/patina-server:latest";
const HOST = "patina.lab.test";
const PASSWORD = "on-premise-test";
const GATEWAY = "versity/versitygw:v1.12.0";
const KEYCLOAK = "quay.io/keycloak/keycloak:26.4";
const SLIDE = "pancreas-he.ome.tif";
const BUCKET_SLIDE = "artery-he.ome.tif";

const work = mkdtempSync(join(tmpdir(), "patina-on-premise-"));
const id = work.slice(-6).toLowerCase().replace(/[^a-z0-9]/g, "x");
const sh = (cmd, argv, opts = {}) =>
  execFileSync(cmd, argv, { encoding: "utf8", stdio: ["pipe", "pipe", "inherit"], ...opts }).trim();
const quiet = { stdio: ["pipe", "pipe", "pipe"] };
const step = (text) => console.log(`== ${text}`);
const wait = (ms) => new Promise((done) => setTimeout(done, ms));
async function until(what, seconds, ask) {
  for (const end = Date.now() + seconds * 1000; Date.now() < end; await wait(500)) {
    const got = await ask();
    if (got) return got;
  }
  throw new Error(`${what}: not within ${seconds} s`);
}

/** A copy of deploy/on-premise with a compose project of its own. */
class Kit {
  constructor(name) {
    this.dir = join(work, name);
    this.project = `patina-${id}-${name}`;
    cpSync(join(ROOT, "deploy/on-premise"), this.dir, {
      recursive: true,
      // Not what a trial run in the checkout left behind.
      filter: (f) => !/on-premise\/(\.env|data|certs|trust|secrets|models|cache|slides|config\/[a-z]+\.toml)$/.test(f),
    });
    this.env = { ...process.env, COMPOSE_PROJECT_NAME: this.project };
  }
  setup(argv, env = {}) {
    return sh("./setup.sh", argv, { ...quiet, cwd: this.dir, env: { ...this.env, ...env } });
  }
  compose(...argv) {
    return sh("docker", ["compose", ...argv], { ...quiet, cwd: this.dir, env: this.env });
  }
  /** Where the server listens inside its network. */
  address() {
    const c = this.compose("ps", "-q", "patina");
    return sh("docker", ["inspect", c, "-f", "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}"]);
  }
}

/** The API of a kit's server, checked against its own certificate. */
class Api {
  constructor(kit, host, port) {
    Object.assign(this, { host, port, ca: readFileSync(join(kit.dir, "trust/ca.crt")) });
  }
  raw(path, body) {
    return new Promise((done, fail) => {
      const req = https.request(
        {
          host: this.host, port: this.port, ca: this.ca, servername: HOST, agent: false, path,
          method: body ? "POST" : "GET",
          headers: {
            host: HOST,
            ...(body && { "content-type": "application/json" }),
            ...(this.token && { authorization: `Bearer ${this.token}` }),
          },
        },
        (res) => {
          const parts = [];
          res.on("data", (d) => parts.push(d));
          res.on("end", () => done({ status: res.statusCode, body: Buffer.concat(parts) }));
        },
      );
      req.on("error", fail);
      req.end(body && JSON.stringify(body));
    });
  }
  async json(path, body) {
    const r = await this.raw(`/api/v1${path}`, body);
    assert.ok(r.status < 300, `${path}: ${r.status} ${r.body}`);
    return JSON.parse(r.body);
  }
  async signIn() {
    this.token = (await this.json("/auth/login", { login: "admin", password: PASSWORD })).token;
    return this;
  }
  /** Detects cells on the whole slide; the finished job. */
  async detect(project, slide) {
    const { id } = await this.json(`/projects/${project}/slides/${slide}/analysis`, {
      kind: "detect", detector: "nuclei-threshold", whole_slide: true,
    });
    return until("cell detection", 60, async () => {
      const job = await this.json(`/jobs/${id}`);
      assert.notEqual(job.state, "failed", job.message);
      return job.state === "done" && job;
    });
  }
  async look(uri) {
    const info = await this.json(uri.replace("/api/v1", "") + "/info");
    for (let level = 0; level < info.levels.length; level++) {
      const tile = await this.raw(`${uri}/tiles/${level}/0/0`);
      assert.equal(tile.status, 200);
      assert.ok(tile.body.length > 1000, "an empty tile");
    }
  }
}

/** Follows a sign-in from page to page as a browser does, cookies included. */
class Browser {
  jar = {};
  /** `hosts`: name -> { ip, port, ca }, what a browser gets from DNS. */
  constructor(hosts) {
    this.hosts = hosts;
  }
  async open(url, form) {
    for (let hop = 0; hop < 12; hop++) {
      const u = new URL(url);
      const at = this.hosts[u.hostname];
      const jar = (this.jar[u.hostname] ??= {});
      const r = await new Promise((done, fail) => {
        const req = https.request(
          {
            host: at.ip, port: at.port, ca: at.ca, servername: u.hostname, agent: false,
            path: u.pathname + u.search, method: form ? "POST" : "GET",
            headers: {
              host: u.host,
              cookie: Object.entries(jar).map(([k, v]) => `${k}=${v}`).join("; "),
              ...(form && { "content-type": "application/x-www-form-urlencoded" }),
            },
          },
          (res) => {
            const parts = [];
            res.on("data", (d) => parts.push(d));
            res.on("end", () => done({ status: res.statusCode, headers: res.headers, body: String(Buffer.concat(parts)) }));
          },
        );
        req.on("error", fail);
        req.end(form && String(new URLSearchParams(form)));
      });
      for (const c of r.headers["set-cookie"] ?? []) {
        const [, name, value] = /^([^=]+)=([^;]*)/.exec(c);
        if (value && u.hostname === HOST) assert.match(c, /;\s*secure/i, `the cookie ${name} is not Secure`);
        if (value) jar[name] = value;
        else delete jar[name];
      }
      if (![302, 303, 307].includes(r.status)) return { ...r, url };
      url = String(new URL(r.headers.location, url));
      form = undefined;
    }
    throw new Error("too many redirects");
  }
}

const kits = [];
const kit = (name) => (kits.push(new Kit(name)), kits.at(-1));
const gateway = `patina-${id}-gateway`;
const keycloak = `patina-${id}-keycloak`;
const newPort = () => 20000 + Math.floor(Math.random() * 10000);
const part = args.includes("--part") ? args[args.indexOf("--part") + 1] : "all";
assert.ok(["all", "site", "patient-data"].includes(part), `no part ${part}`);

async function site() {
  mkdirSync(join(work, "bucket/slides"), { recursive: true });
  cpSync(join(ROOT, "guides/slides", BUCKET_SLIDE), join(work, "bucket/slides", BUCKET_SLIDE));

  step("a server and a worker");
  const home = kit("site");
  const port = newPort();
  const flags = ["--host", HOST, "--port", String(port), "--slides", join(work, "slides"), "--image", image];
  home.setup(flags, { PATINA_PASSWORD: PASSWORD });
  const env = readFileSync(join(home.dir, ".env"), "utf8");
  // The bucket, as a second storage location.
  const key = 'access_key_id = "patina"\nsecret_access_key = "patina-secret"\n';
  writeFileSync(join(home.dir, "secrets/storage/bucket.key"), key, { mode: 0o600 });
  writeFileSync(
    join(home.dir, "config/server.toml"),
    readFileSync(join(home.dir, "config/server.toml"), "utf8") +
      '\n[[storage]]\nname = "bucket"\nkind = "s3"\nendpoint = "http://gateway:7070"\n' +
      'bucket = "slides"\ncredentials_file = "/storage-keys/bucket.key"\n',
  );
  // A second run keeps the settings, and lets the containers read the key.
  home.setup([]);
  assert.equal(readFileSync(join(home.dir, ".env"), "utf8"), env, "a second run changed .env");
  home.compose("up", "-d", "--wait");
  sh("docker", ["run", "-d", "--name", gateway, "--network", `${home.project}_default`, "--network-alias", "gateway",
    "-v", `${join(work, "bucket")}:/data`, "-e", "ROOT_ACCESS_KEY=patina", "-e", "ROOT_SECRET_KEY=patina-secret",
    GATEWAY, "--port", ":7070", "posix", "--nometa", "/data"], quiet);

  let api = await new Api(home, "127.0.0.1", port).signIn();
  await api.json("/groups", { name: "lab", level: "read-annotate" });
  const project = (await api.json("/projects", { name: "First", group: "lab" })).id;
  const add = async (path) => {
    const r = await api.json(`/projects/${project}/slides/register`, { slides: [{ path }] });
    assert.equal(r.added, 1, JSON.stringify(r));
    return r.slides[0].id;
  };
  const slide = await add(`loc://slides/${SLIDE}`);
  const uriOf = async (s) => (await api.json(`/projects/${project}/slides`)).find((x) => x.id === s).uri;
  await api.look(await uriOf(slide));
  assert.equal((await new Api(home, "127.0.0.1", port).raw(`${await uriOf(slide)}/tiles/0/0/0`)).status, 401);
  await until("a worker", 30, async () => (await api.json("/workers")).workers.some((w) => w.live));
  const job = await api.detect(project, slide);
  assert.match(job.placement, /on a worker next to slides/);
  assert.ok(job.result.objects > 100, `${job.result.objects} cells`);
  console.log(`   ${job.result.objects} cells found ${job.placement}`);

  step("a slide in a bucket, looked at twice");
  // From here on the gateway answers; it may have started after the server.
  const sent = () => Number(sh("docker", ["exec", gateway, "cat", "/sys/class/net/eth0/statistics/tx_bytes"]));
  const far = await until("the bucket", 20, () => add(`loc://bucket/${BUCKET_SLIDE}`).catch(() => null));
  await api.look(await uriOf(far));
  const first = sent();
  home.compose("restart", "patina");
  home.compose("up", "-d", "--wait");
  api = await new Api(home, "127.0.0.1", port).signIn();
  const before = sent();
  await api.look(await uriOf(far));
  const again = sent() - before;
  console.log(`   first ${first} bytes from the bucket, then ${again}`);
  assert.ok(first > 500_000 && again < first / 20, "the second look read the bucket again");
  const cells = `/projects/${project}/slides/${slide}/detections/summary`;
  assert.equal((await api.json(cells)).count, job.result.total, "cells lost in a restart");

  step("a worker alone, for that server");
  home.compose("stop", "worker");
  const remote = kit("remote");
  const token = home.compose("run", "--rm", "-T", "patina", "user", "token", "svc-worker", "--days", "1");
  remote.setup(["--worker-for", `https://${HOST}:7171`, "--slides", join(work, "slides"), "--image", image], { PATINA_TOKEN: token });
  cpSync(join(home.dir, "trust/ca.crt"), join(remote.dir, "trust/ca.crt"));
  writeFileSync(join(remote.dir, "compose.override.yaml"),
    `networks: { default: { external: true, name: ${home.project}_default } }\n`);
  remote.compose("up", "-d");
  const name = sh("docker", ["inspect", remote.compose("ps", "-q", "worker"), "-f", "{{.Config.Hostname}}"]);
  await until("the other worker", 30, async () => (await api.json("/workers")).workers.some((w) => w.live && w.name.endsWith(name)));
  const other = await api.detect(project, slide);
  assert.equal(other.result.objects, job.result.objects);

  step("a backup while the server runs, restored with no way out of the network");
  sh(join(ROOT, "deploy/backup.sh"), [join(home.dir, "data"), join(work, "backup")], quiet);
  const day = readdirSync(join(work, "backup")).find((d) => existsSync(join(work, "backup", d, "server.db")));
  const restored = kit("restored");
  mkdirSync(join(restored.dir, "data"));
  cpSync(join(work, "backup", day), join(restored.dir, "data"), { recursive: true });
  // The accounts came with the backup, so no password is asked for.
  restored.setup(flags);
  writeFileSync(join(restored.dir, "compose.override.yaml"), "networks: { default: { internal: true } }\n");
  restored.compose("up", "-d", "--wait");
  api = await new Api(restored, restored.address(), 7171).signIn();
  assert.equal((await api.json(cells)).count, other.result.total);
  await api.look(await uriOf(slide));
  await until("its worker", 30, async () => (await api.json("/workers")).workers.some((w) => w.live && !w.name.endsWith(name)));
  await api.detect(project, slide);
}

async function patientData() {
  const SSO = "sso.lab.test";
  step("a server set up with passwords");
  const kit1 = kit("phi");
  const port = newPort();
  kit1.setup(["--host", HOST, "--port", String(port), "--slides", join(work, "slides"), "--image", image], { PATINA_PASSWORD: PASSWORD });
  sh("docker", ["compose", "run", "--rm", "-T", "patina", "user", "add", "dave"], { ...quiet, cwd: kit1.dir, env: kit1.env, input: `${PASSWORD}\n` });

  step("Keycloak with an in-house certificate, then PHI mode");
  const sso = join(work, "sso");
  mkdirSync(join(sso, "import"), { recursive: true });
  const ssl = (...a) => sh("openssl", a, { ...quiet, cwd: sso });
  ssl("req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "2", "-subj", "/CN=Institution test authority",
    "-addext", "basicConstraints=critical,CA:TRUE", "-keyout", "ca.key", "-out", "ca.crt");
  ssl("req", "-newkey", "rsa:2048", "-nodes", "-subj", `/CN=${SSO}`, "-keyout", "tls.key", "-out", "tls.csr");
  writeFileSync(join(sso, "ext"), `subjectAltName=DNS:${SSO}\nbasicConstraints=CA:FALSE\n`);
  ssl("x509", "-req", "-in", "tls.csr", "-CA", "ca.crt", "-CAkey", "ca.key", "-CAcreateserial", "-days", "2", "-extfile", "ext", "-out", "tls.crt");
  sh("chmod", ["644", join(sso, "tls.key")]);
  const realm = JSON.parse(readFileSync(join(ROOT, "crates/patina-server/tests/keycloak/patina-realm.json"), "utf8"));
  realm.clients[0].redirectUris = [`https://${HOST}:${port}/api/v1/auth/oidc/callback`];
  writeFileSync(join(sso, "import/patina-realm.json"), JSON.stringify(realm));

  cpSync(join(sso, "ca.crt"), join(kit1.dir, "trust/sso-ca.crt"));
  writeFileSync(join(kit1.dir, "secrets/server/oidc.secret"), `${realm.clients[0].secret}\n`, { mode: 0o600 });
  const settings = join(kit1.dir, "config/server.toml");
  writeFileSync(settings, readFileSync(settings, "utf8").replace("# phi_mode = true", "phi_mode = true") + `
[[auth.oidc]]
id = "institution"
issuer = "https://${SSO}:8443/realms/patina"
client_id = "patina-server"
client_secret_file = "/secrets/oidc.secret"
ca_file = "/trust/sso-ca.crt"
required_groups = ["pathology-readers", "pathology-leads"]

[[auth.oidc.map]]
claim = "pathology-readers"
group = "pathology"
create = true
level = "read-annotate"
`);
  kit1.setup([]);
  console.log(`   ${kit1.compose("run", "--rm", "-T", "patina", "phi-mode").split("\n")[0]}`);
  kit1.compose("up", "-d", "--wait");
  sh("docker", ["run", "-d", "--name", keycloak, "--network", `${kit1.project}_default`, "--network-alias", SSO,
    "-v", `${sso}:/sso:ro`, "-v", `${join(sso, "import")}:/opt/keycloak/data/import:ro`, KEYCLOAK,
    "start-dev", "--import-realm", `--hostname=https://${SSO}:8443`,
    "--https-certificate-file=/sso/tls.crt", "--https-certificate-key-file=/sso/tls.key"], quiet);
  const ip = sh("docker", ["inspect", keycloak, "-f", "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}"]);
  const hosts = {
    [HOST]: { ip: "127.0.0.1", port, ca: readFileSync(join(kit1.dir, "trust/ca.crt")) },
    [SSO]: { ip, port: 8443, ca: readFileSync(join(sso, "ca.crt")) },
  };
  await until("Keycloak", 90, () => new Browser(hosts).open(`https://${SSO}:8443/realms/patina`).then((r) => r.status === 200, () => false));

  step("signing in on the institution's page");
  const start = `https://${HOST}:${port}/api/v1/auth/oidc/institution/authorize?next=/`;
  const signIn = async (user) => {
    const b = new Browser(hosts);
    const page = await b.open(start);
    const action = /action="([^"]+)"/.exec(page.body)?.[1].replaceAll("&amp;", "&");
    assert.ok(action, `no sign-in form at ${page.url}: ${page.status} ${page.body.slice(0, 300)}`);
    return { b, end: await b.open(action, { username: user, password: `${user}-password` }) };
  };
  const { b } = await signIn("alice");
  const me = JSON.parse((await b.open(`https://${HOST}:${port}/api/v1/me`)).body);
  assert.match(JSON.stringify(me), /alice/);
  assert.match(JSON.stringify(me), /pathology/);
  const carol = await signIn("carol"); // in none of the required groups
  assert.equal((await carol.b.open(`https://${HOST}:${port}/api/v1/me`)).status, 401);

  const dave = await new Api(kit1, "127.0.0.1", port).raw("/api/v1/auth/login", { login: "dave", password: PASSWORD });
  assert.ok([401, 403].includes(dave.status), `a password still worked: ${dave.status}`);

  step("work in PHI mode");
  const api = await new Api(kit1, "127.0.0.1", port).signIn(); // the administrator's way in
  const project = (await api.json("/projects", { name: "Patients", group: "pathology" })).id;
  const added = await api.json(`/projects/${project}/slides/register`, { slides: [{ path: `loc://slides/${SLIDE}` }] });
  assert.equal(added.added, 1, JSON.stringify(added));
  await until("a worker", 30, async () => (await api.json("/workers")).workers.some((w) => w.live));
  const job = await api.detect(project, added.slides[0].id);
  assert.match(job.placement, /on a worker next to slides/);
  const slides = await b.open(`https://${HOST}:${port}/api/v1/projects/${project}/slides`);
  assert.equal(slides.status, 200, slides.body);
  const tile = await b.open(`https://${HOST}:${port}${JSON.parse(slides.body)[0].uri}/tiles/0/0/0`);
  assert.equal(tile.status, 200);
  const log = await until("the access log", 10, () => {
    const l = kit1.compose("run", "--rm", "-T", "patina", "access-log", "--user", "alice");
    return l.includes(project) && l;
  });
  console.log(`   ${log.split("\n").length} entries for alice; ${kit1.compose("run", "--rm", "-T", "patina", "access-log", "verify")}`);
}

try {
  mkdirSync(join(work, "slides"));
  cpSync(join(ROOT, "guides/slides", SLIDE), join(work, "slides", SLIDE));
  if (part !== "patient-data") await site();
  if (part !== "site") await patientData();
  console.log("on-premise: all passed");
} catch (e) {
  if (e.stderr) console.error(String(e.stderr));
  for (const k of kits) {
    try {
      console.error(`-- ${k.project}\n${k.compose("logs", "--no-color", "--tail", "30")}`);
    } catch {}
  }
  throw e;
} finally {
  if (args.includes("--keep")) console.log(`kept in ${work}`);
  else {
    for (const c of [gateway, keycloak]) {
      try { sh("docker", ["rm", "-f", c], quiet); } catch {}
    }
    for (const k of kits.reverse()) {
      try { k.compose("down", "--timeout", "3"); } catch {}
    }
    rmSync(work, { recursive: true, force: true });
  }
}
