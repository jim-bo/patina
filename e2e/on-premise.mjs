#!/usr/bin/env node
// Runs deploy/on-premise as a site would, with the guided demos' slides:
//
//   node e2e/on-premise.mjs [--part site|patient-data|postgres] [--image NAME] [--server FILE] [--keep]
//
// 1. a server and a worker: sign in, look at a slide, detect cells on the
//    worker, and find it all again after a restart;
// 2. a slide in a bucket (Versity S3 Gateway): looked at twice, read once;
// 3. a worker alone, set up for that server from another folder;
// 4. a backup taken while the server runs, restored on a server whose
//    network has no way out.
//
// Then (--part patient-data), on another server: a server with
// its own Keycloak, in PHI mode. People made in Keycloak sign in on its page, passwords
// are refused, the worker still works, the access log holds what was looked at,
// and all of it is there after a stop. A second server then signs people in with
// that Keycloak, as a site that already runs one would.
//
// Then (--part postgres), a server that keeps its records in PostgreSQL: the
// database restarts under it, and a backup of it is restored into a PostgreSQL
// that the setup did not make, over an encrypted connection.
//
// --server FILE puts this patina-server, built on this computer (Ubuntu or
// Debian) with the feature postgres, in the place of the image's.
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
import { freePort } from "./port.mjs";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const args = process.argv.slice(2);
let image = args.includes("--image") ? args[args.indexOf("--image") + 1] : "ghcr.io/jim-bo/patina-server:latest";
const HOST = "patina.lab.test";
const PASSWORD = "on-premise-test";
const GATEWAY = "versity/versitygw:v1.12.0";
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
      filter: (f) => !/on-premise\/(\.env|data|certs|trust|secrets|models|cache|keycloak-db|database|slides|config\/[a-z]+\.toml)$/.test(f),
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
  /** `hosts`: name -> { ip, ca }, what a browser gets from DNS. */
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
            host: at.ip, port: u.port, ca: at.ca, servername: u.hostname, agent: false,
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
        if (value) assert.match(c, /;\s*secure/i, `the cookie ${name} is not Secure`);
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
const theirDatabase = `patina-${id}-database`;
const part = args.includes("--part") ? args[args.indexOf("--part") + 1] : "all";
assert.ok(["all", "site", "patient-data", "postgres"].includes(part), `no part ${part}`);

async function site() {
  mkdirSync(join(work, "bucket/slides"), { recursive: true });
  cpSync(join(ROOT, "guides/slides", BUCKET_SLIDE), join(work, "bucket/slides", BUCKET_SLIDE));

  step("a server and a worker");
  const home = kit("site");
  const port = await freePort({ host: "0.0.0.0" });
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
  step("a server with a Keycloak of its own");
  const kit1 = kit("phi");
  const port = await freePort({ host: "0.0.0.0" });
  const ssoPort = port + 1;
  kit1.setup(["--with-keycloak", "--host", HOST, "--port", String(port), "--sign-in-port", String(ssoPort), "--slides", join(work, "slides"),
    "--image", image], { PATINA_PASSWORD: PASSWORD });
  sh("docker", ["compose", "run", "--rm", "-T", "--no-deps", "patina", "user", "add", "dave"], { ...quiet, cwd: kit1.dir, env: kit1.env, input: `${PASSWORD}\n` });
  const settings = join(kit1.dir, "config/server.toml");
  writeFileSync(settings, readFileSync(settings, "utf8").replace("# phi_mode = true", "phi_mode = true"));
  console.log(`   ${kit1.compose("run", "--rm", "-T", "--no-deps", "patina", "phi-mode").split("\n")[0]}`);
  kit1.compose("up", "-d", "--wait");
  const ca = readFileSync(join(kit1.dir, "trust/ca.crt"));

  step("people and groups, made in Keycloak");
  const secret = /KC_BOOTSTRAP_ADMIN_PASSWORD=(\w+)/.exec(readFileSync(join(kit1.dir, "secrets/keycloak/keycloak.env"), "utf8"))[1];
  const keycloak = (path, { token, json, form } = {}) => new Promise((done, fail) => {
    const req = https.request({
      host: "127.0.0.1", port: ssoPort, ca, servername: HOST, agent: false, path, method: json || form ? "POST" : "GET",
      headers: { host: `${HOST}:${ssoPort}`, ...(token && { authorization: `Bearer ${token}` }),
        "content-type": json ? "application/json" : "application/x-www-form-urlencoded" },
    }, (res) => {
      const parts = [];
      res.on("data", (d) => parts.push(d));
      res.on("end", () => {
        const body = String(Buffer.concat(parts));
        if (res.statusCode < 300) done(body && JSON.parse(body));
        else fail(new Error(`${path}: ${res.statusCode} ${body}`));
      });
    });
    req.on("error", fail);
    req.end(json ? JSON.stringify(json) : form && String(new URLSearchParams(form)));
  });
  const adminToken = async () => (await keycloak("/realms/master/protocol/openid-connect/token", {
    form: { grant_type: "password", client_id: "admin-cli", username: "admin", password: secret },
  })).access_token;
  const token = await adminToken();
  await keycloak("/admin/realms/patina/groups", { token, json: { name: "lab-pathology" } });
  const person = (username, groups) => keycloak("/admin/realms/patina/users", { token, json: {
    username, enabled: true, email: `${username}@example.org`, emailVerified: true, firstName: username, lastName: "Test", groups,
    credentials: [{ type: "password", value: `${username}-password`, temporary: false }],
  } });
  await person("alice", ["patina-users", "lab-pathology"]);
  await person("bob", ["patina-admins"]);
  await person("carol", []);

  step("signing in on Keycloak's page");
  const hosts = { [HOST]: { ip: "127.0.0.1", ca } };
  const first = `https://${HOST}:${port}/api/v1/auth/oidc/keycloak/authorize?next=/`;
  const signIn = async (user, start = first) => {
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
  const bob = JSON.parse((await (await signIn("bob")).b.open(`https://${HOST}:${port}/api/v1/me`)).body);
  assert.equal(bob.admin ?? bob.user?.admin, true, JSON.stringify(bob));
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

  step("another server, with a Keycloak that is already there");
  const HOST2 = "patina-two.lab.test";
  const kit2 = kit("external");
  const port2 = port + 2;
  // Set up with passwords only; the sign-in is added on a later run.
  kit2.setup(["--host", HOST2, "--port", String(port2), "--slides", join(work, "slides"), "--image", image], { PATINA_PASSWORD: PASSWORD });
  kit2.setup(["--sign-in", `https://${HOST}:${ssoPort}/realms/patina`, "--sign-in-ca", join(kit1.dir, "trust/ca.crt")]);
  const client = JSON.parse(readFileSync(join(kit2.dir, "secrets/keycloak-client.json"), "utf8"));
  await keycloak("/admin/realms/patina/clients", { token: await adminToken(), json: { ...client, clientId: "patina-two" } });
  const toml2 = join(kit2.dir, "config/server.toml");
  writeFileSync(toml2, readFileSync(toml2, "utf8").replace('client_id = "patina"', 'client_id = "patina-two"'));
  // Stands in for the site's DNS and network.
  const at = sh("docker", ["inspect", kit1.compose("ps", "-q", "keycloak"), "-f", "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}"]);
  writeFileSync(join(kit2.dir, "compose.override.yaml"),
    `services: { patina: { extra_hosts: ["${HOST}:${at}"] } }\nnetworks: { default: { external: true, name: ${kit1.project}_default } }\n`);
  kit2.compose("up", "-d", "--wait", "patina");
  hosts[HOST2] = { ip: "127.0.0.1", ca: readFileSync(join(kit2.dir, "trust/ca.crt")) };
  const two = await signIn("alice", `https://${HOST2}:${port2}/api/v1/auth/oidc/keycloak/authorize?next=/`);
  assert.match((await two.b.open(`https://${HOST2}:${port2}/api/v1/me`)).body, /alice/);
  kit2.compose("down", "--timeout", "3");

  step("the same people after everything was stopped");
  kit1.compose("down");
  kit1.compose("up", "-d", "--wait");
  const again = await signIn("alice");
  assert.equal((await again.b.open(`https://${HOST}:${port}/api/v1/me`)).status, 200);
}

/** The image, with another patina-server in it. */
function imageWith(server) {
  const context = join(work, "image");
  mkdirSync(context);
  cpSync(server, join(context, "patina-server"));
  // The image's Debian is older than what the program was built on, and a
  // program needs the system libraries it was built with, or newer ones.
  const release = /^VERSION_CODENAME=(\w+)/m.exec(readFileSync("/etc/os-release", "utf8"))[1];
  writeFileSync(join(context, "Dockerfile"), `FROM ${image} AS published
FROM buildpack-deps:${release}-curl
RUN useradd --system --home /data --uid 10001 patina && mkdir -p /data && chown patina /data
COPY --from=published /opt/patina /opt/patina
COPY patina-server /opt/patina/patina-server
ENV PATH=/opt/patina:$PATH
USER patina
`);
  sh("docker", ["build", "-q", "-t", `patina-${id}`, context], quiet);
  return `patina-${id}`;
}

async function postgres() {
  step("a server with a PostgreSQL of its own");
  const home = kit("records");
  const port = await freePort({ host: "0.0.0.0" });
  const flags = ["--host", HOST, "--port", String(port), "--slides", join(work, "slides"), "--image", image];
  home.setup([...flags, "--with-postgres"], { PATINA_PASSWORD: PASSWORD });
  home.setup([]);
  home.compose("up", "-d", "--wait");
  let api = await new Api(home, "127.0.0.1", port).signIn();
  await api.json("/groups", { name: "lab", level: "read-annotate" });
  const project = (await api.json("/projects", { name: "First", group: "lab" })).id;
  const added = await api.json(`/projects/${project}/slides/register`, { slides: [{ path: `loc://slides/${SLIDE}` }] });
  const slide = added.slides[0].id;
  const uri = (await api.json(`/projects/${project}/slides`))[0].uri;
  await until("a worker", 30, async () => (await api.json("/workers")).workers.some((w) => w.live));
  const job = await api.detect(project, slide);
  assert.match(job.placement, /on a worker next to slides/);
  const cells = `/projects/${project}/slides/${slide}/detections/summary`;
  assert.equal((await api.json(cells)).count, job.result.total);
  const kept = readdirSync(join(home.dir, "data"));
  assert.ok(!kept.some((f) => /\.db$|^projects$/.test(f)), `records in files: ${kept}`);

  step("the database restarts under it");
  home.compose("restart", "database");
  await until("the database", 30, () => api.json(cells).catch(() => null));
  await api.json("/projects", { name: "Second", group: "lab" });

  step("a backup, restored into a PostgreSQL that is already there");
  const dump = `docker compose -f ${home.dir}/compose.yaml -f ${home.dir}/compose.postgres.yaml exec -T database pg_dump -U patina -Fc patina`;
  sh(join(ROOT, "deploy/backup.sh"), [join(home.dir, "data"), join(work, "records")], { ...quiet, env: { ...home.env, PATINA_DUMP: dump } });
  const day = readdirSync(join(work, "records")).find((d) => existsSync(join(work, "records", d, "database.dump")));
  home.compose("down", "--timeout", "3");
  // It has a certificate for its own name, signed by an authority of its own.
  const theirs = join(work, "their-postgres");
  mkdirSync(theirs);
  const openssl = (...argv) => sh("openssl", argv, { ...quiet, cwd: theirs });
  openssl("req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "2", "-subj", "/CN=Their authority", "-keyout", "ca.key", "-out", "ca.crt");
  openssl("req", "-newkey", "rsa:2048", "-nodes", "-subj", "/CN=db.lab.test", "-keyout", "db.key", "-out", "db.csr");
  writeFileSync(join(theirs, "ext"), "subjectAltName=DNS:db.lab.test\nbasicConstraints=CA:FALSE\n");
  openssl("x509", "-req", "-in", "db.csr", "-CA", "ca.crt", "-CAkey", "ca.key", "-CAcreateserial", "-days", "2", "-extfile", "ext", "-out", "db.crt");
  sh("docker", ["run", "-d", "--name", theirDatabase, "-p", `${port + 1}:5432`, "-e", "POSTGRES_USER=lab", "-e", "POSTGRES_PASSWORD=their-secret",
    "-v", `${theirs}:/theirs:ro`, "--entrypoint", "sh", "postgres:17-alpine", "-c",
    "install -o postgres -m 600 /theirs/db.key /theirs/db.crt /tmp && exec docker-entrypoint.sh postgres -c ssl=on -c ssl_cert_file=/tmp/db.crt -c ssl_key_file=/tmp/db.key"], quiet);
  const psql = (sql) => sh("docker", ["exec", theirDatabase, "psql", "-U", "lab", "-h", "127.0.0.1", "-Atc", sql], quiet);
  await until("their PostgreSQL", 30, () => { try { return psql("select 1"); } catch { return null; } });
  sh("docker", ["exec", "-i", theirDatabase, "pg_restore", "-U", "lab", "-d", "lab", "--no-owner"],
    { ...quiet, input: readFileSync(join(work, "records", day, "database.dump")) });

  const restored = kit("restored-records");
  const wrong = kit("wrong");
  for (const k of [wrong, restored]) {
    // Stands in for the site's DNS.
    writeFileSync(join(k.dir, "compose.override.yaml"), 'services: { patina: { extra_hosts: ["db.lab.test:host-gateway"] } }\n');
  }
  if (existsSync(join(work, "records/files/files"))) {
    cpSync(join(work, "records/files/files"), join(restored.dir, "data/files"), { recursive: true });
  }
  writeFileSync(join(theirs, "address"), `postgres://lab:their-secret@db.lab.test:${port + 1}/lab\n`);
  const connect = ["--database", join(theirs, "address")];
  // A certificate nobody vouches for is refused.
  assert.throws(() => wrong.setup([...flags, ...connect]), /certificate[^]*cannot use the database/);
  restored.setup([...flags, ...connect, "--database-ca", join(theirs, "ca.crt")]);
  restored.compose("up", "-d", "--wait");
  api = await new Api(restored, "127.0.0.1", port).signIn();
  assert.equal((await api.json(cells)).count, job.result.total);
  assert.deepEqual((await api.json("/projects")).map((p) => p.name).sort(), ["First", "Second"]);
  await api.look(uri);
  assert.equal(psql("select bool_and(ssl) from pg_stat_ssl join pg_stat_activity using (pid) where application_name = 'patina'"), "t");
  console.log(`   ${restored.compose("run", "--rm", "-T", "patina", "access-log", "verify")}`);
}

try {
  mkdirSync(join(work, "slides"));
  cpSync(join(ROOT, "guides/slides", SLIDE), join(work, "slides", SLIDE));
  if (args.includes("--server")) image = imageWith(args[args.indexOf("--server") + 1]);
  if (["all", "site"].includes(part)) await site();
  if (["all", "patient-data"].includes(part)) await patientData();
  if (["all", "postgres"].includes(part)) await postgres();
  console.log("on-premise: all passed");
} catch (e) {
  if (e.stderr) console.error(String(e.stderr));
  for (const k of kits) {
    try {
      console.error(`-- ${k.project}\n${k.compose("logs", "--no-color", "--tail", "60")}`);
    } catch {}
  }
  throw e;
} finally {
  if (args.includes("--keep")) console.log(`kept in ${work}`);
  else {
    for (const c of [gateway, theirDatabase]) {
      try { sh("docker", ["rm", "-f", "-v", c], quiet); } catch {}
    }
    for (const k of kits.reverse()) {
      try { k.compose("down", "--timeout", "3"); } catch {}
    }
    if (image === `patina-${id}`) sh("docker", ["rmi", "-f", image], quiet);
    rmSync(work, { recursive: true, force: true });
  }
}
