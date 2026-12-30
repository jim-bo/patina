// Two people on a site with accounts (docs/view-only.md, "Accounts"): what
// one keeps there, the other can neither read nor change.
//
// The real server answers only the real Worker (deploy/cloudflare/src), as
// on patina.bio. Ada makes a project with a slide, outlines, a note, a tag
// and a dataset. Then Bo, signed in as well, asks the site for every address
// the server's own description lists under a project, with every method it
// has there, and for the changes the site lets a person make to their own.
// None may be answered as if Bo were allowed, nothing of Ada's may come back,
// and afterwards Ada's project is as she left it. Ada asks for the same
// addresses first, so that the check is known to ask for things that exist.
//
//   cargo build -p patina-server
//   node e2e/accounts/two-people.mjs [target/debug/patina-server]
import { execFileSync, spawn } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import worker from "../../deploy/cloudflare/src/worker.js";
import { freePort } from "../port.mjs";

const bin = process.argv[2] || "target/debug/patina-server";
const failures = [];
const check = (ok, msg) => {
  if (ok) return;
  failures.push(msg);
  console.error(`FAILED: ${msg}`);
};

// ---- the accounts server ----
const SECRET = "two-people-".padEnd(40, "x");
const PASSWORD = "a-long-password-for-tests";
const dir = mkdtempSync(join(tmpdir(), "patina-two-people-"));
writeFileSync(join(dir, "proxy.secret"), SECRET);
writeFileSync(
  join(dir, "server.toml"),
  `[server]\ntrusted_proxy = "worker"\nproxy_secret_file = ${JSON.stringify(join(dir, "proxy.secret"))}\n[limits]\npersonal_groups = true\nmax_projects_per_user = 5\n[limits.rate]\napi_per_sec = 10000\napi_burst = 10000\n`,
);
for (const who of ["ada", "bo"]) execFileSync(bin, ["--data", dir, "user", "add", who], { env: { ...process.env, PATINA_PASSWORD: PASSWORD }, stdio: "inherit" });
const port = await freePort();
const origin = `http://127.0.0.1:${port}`;
const server = spawn(bin, ["--data", dir, "--addr", `127.0.0.1:${port}`, "--https-proxy"], { stdio: ["ignore", "pipe", "inherit"] });
process.on("exit", () => {
  server.kill();
  rmSync(dir, { recursive: true, force: true });
});
await new Promise((ok, fail) => {
  server.stdout.on("data", (d) => String(d).includes("Patina server on") && ok());
  server.on("exit", (c) => fail(new Error(`patina-server exited with ${c}`)));
  setTimeout(() => fail(new Error("patina-server did not start")), 60000);
});

/** Sign in straight at the server, as the provider's answer would. */
async function cookieOf(login) {
  const r = await fetch(`${origin}/api/v1/auth/session`, {
    method: "POST",
    headers: { "content-type": "application/json", "x-patina-csrf": "1", "x-patina-proxy-secret": SECRET },
    body: JSON.stringify({ login, password: PASSWORD, client: "e2e" }),
  });
  if (!r.ok) throw new Error(`signing in as ${login}: ${r.status} ${await r.text()}`);
  return r.headers.getSetCookie()[0].split(";")[0];
}
const [ada, bo] = [await cookieOf("ada"), await cookieOf("bo")];

/** Straight at the server, to set things up and to see what is there. */
async function direct(cookie, method, path, body) {
  const r = await fetch(`${origin}/api/v1${path}`, {
    method,
    headers: { cookie, "content-type": "application/json", "x-patina-csrf": "1", "x-patina-proxy-secret": SECRET },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  if (!r.ok) throw new Error(`${method} ${path}: ${r.status} ${await r.text()}`);
  return r.status === 204 ? null : r.json();
}

// ---- the site: the Worker, with nothing published ----
const empty = { format: 1, version: "v1", routes: {}, images: [], projects: [] };
const files = new Map([
  ["current.json", JSON.stringify({ format: 1, version: "v1", manifest: "manifests/v1.json" })],
  ["manifests/v1.json", JSON.stringify(empty)],
]);
const bucket = {
  get: async (key) => (files.has(key) ? { text: async () => files.get(key), body: new Blob([files.get(key)]).stream() } : null),
  list: async () => ({ objects: [] }),
  put: async () => null,
};
const env = { SNAPSHOT: bucket, TILES: bucket, ASSETS: { fetch: async () => new Response("", { status: 404 }) }, ACCOUNTS_ORIGIN: origin, ACCOUNTS_SECRET: SECRET };
const waits = { waitUntil: () => {} };
/** Ask the site as the browser of `cookie` would. Answers `{status, text}`. */
async function site(cookie, method, path, body) {
  const sends = method !== "GET" && method !== "HEAD";
  const res = await worker.fetch(
    new Request(`https://site.test${path}`, {
      method,
      headers: { cookie, "x-patina-csrf": "1", ...(sends ? { "content-type": "application/json" } : {}) },
      body: sends ? JSON.stringify(body ?? {}) : undefined,
    }),
    env,
    waits,
  );
  return { status: res.status, text: await res.text() };
}
const ok = (status) => status >= 200 && status < 300;

// ---- Ada's project ----
const MARK = "ADAS-SECRET-MARK";
const project = await direct(ada, "POST", "/projects", { name: `${MARK} project`, description: MARK });
const p = project.id;
const slide = await direct(ada, "POST", `/projects/${p}/slides`, { name: `${MARK} slide`, uri: "patina:demo" });
const s = slide.id ?? slide.slide?.id ?? slide.slides?.[0]?.id;
if (!s) throw new Error(`no slide id in ${JSON.stringify(slide)}`);
const at = `/projects/${p}/slides/${encodeURIComponent(s)}`;
const outline = {
  type: "FeatureCollection",
  features: [{ type: "Feature", id: "f-1", properties: { name: MARK }, geometry: { type: "Polygon", coordinates: [[[10, 10], [200, 10], [200, 200], [10, 10]]] } }],
};
const { revision } = await direct(ada, "GET", `${at}/annotations`);
await direct(ada, "PUT", `${at}/annotations`, { features: outline, base_revision: revision });
// Each of these is the site's own way to do it, so the site's list of
// changes is tried as Ada before it is tried as Bo.
const asAda = async (method, path, body) => {
  const r = await site(ada, method, `/api/v1${path}`, body);
  check(ok(r.status), `Ada could not ${method} ${path} on her own project: ${r.status} ${r.text.slice(0, 200)}`);
  return r.text ? JSON.parse(r.text) : null;
};
await asAda("POST", `${at}/notes`, { op: "start", title: MARK, goal: MARK });
await asAda("POST", `/projects/${p}/tags/apply`, { slides: [s], add: [MARK] });
const dataset = await asAda("POST", `/projects/${p}/datasets`, { name: MARK });
const d = dataset?.id ?? "1";
const before = await snapshot();

/** What Ada's project holds, as she reads it. */
async function snapshot() {
  const parts = ["", "/slides", `/slides/${encodeURIComponent(s)}/annotations`, `/slides/${encodeURIComponent(s)}/notes`, "/datasets", "/tags", "/trash"];
  const got = [];
  for (const part of parts) got.push(await direct(ada, "GET", `/projects/${p}${part}`).catch((e) => String(e)));
  // When a slide was last opened is not what it holds.
  return JSON.stringify(got, (k, v) => (/opened|viewed|seen|last_/.test(k) ? undefined : v));
}

// ---- every address under a project that the server describes ----
const described = (await direct(ada, "GET", "/openapi.json")).paths;
const fill = (path) =>
  path
    .replace("{p}", p)
    .replace(/\{(s|slide)\}/, encodeURIComponent(s))
    .replace(/\{(d|dataset)\}/, d)
    .replace(/\{tag\}/, MARK)
    .replace(/\{[^}]+\}/g, "1");
const asked = [];
for (const [path, methods] of Object.entries(described)) {
  if (!path.startsWith("/api/v1/projects/{p}")) continue;
  for (const method of Object.keys(methods)) if (["get", "post", "put", "patch", "delete"].includes(method)) asked.push([method.toUpperCase(), fill(path)]);
}
check(asked.length > 60, `the server describes only ${asked.length} requests under a project`);

// Reading first, as both: what Ada gets, Bo must not.
let adaRead = 0;
let unproven = 0;
for (const [method, path] of asked.filter(([m]) => m === "GET")) {
  const hers = await site(ada, method, path);
  const his = await site(bo, method, path);
  if (ok(hers.status)) adaRead++;
  check(!ok(his.status), `Bo read Ada's ${path}: ${his.status}`);
  check(!his.text.includes(MARK), `the answer to Bo's GET ${path} holds what is Ada's`);
  // 400: it wants a question in its address, and says so before it asks
  // whose project it is. Counted below with the changes that do the same.
  check([400, 401, 403, 404].includes(his.status), `Bo's GET ${path} was answered ${his.status}, not refused`);
  if (his.status === 400) unproven++;
}
check(adaRead >= 10, `Ada could read only ${adaRead} of her own project's addresses through the site, so the check proves little`);

// Then every change, as Bo only: with an empty body, which some refuse for
// what it lacks before they ask whose project it is. Those prove nothing,
// and are counted; the ones below send what the server takes.
for (const [method, path] of asked.filter(([m]) => m !== "GET")) {
  const his = await site(bo, method, path, {});
  check(!ok(his.status), `Bo could ${method} Ada's ${path}: ${his.status}`);
  check(!his.text.includes(MARK), `the answer to Bo's ${method} ${path} holds what is Ada's`);
  if ([400, 415, 422].includes(his.status)) unproven++;
}

// The changes the site lets a person make to their own, with bodies the
// server takes.
const changes = [
  ["PATCH", `/projects/${p}`, { name: "Bo's now" }],
  ["PUT", `${at}/annotations`, { features: { type: "FeatureCollection", features: [] }, base_revision: revision + 1 }],
  ["POST", `${at}/notes`, { op: "start", title: "from Bo" }],
  ["PATCH", at, { name: "renamed by Bo" }],
  ["POST", `/projects/${p}/slides/remove`, { slides: [s] }],
  ["POST", `/projects/${p}/slides/query`, {}],
  ["POST", `/projects/${p}/tags/apply`, { slides: [s], add: ["bo"] }],
  ["POST", `/projects/${p}/tags/apply`, { slides: [s], remove: [MARK] }],
  ["POST", `/projects/${p}/datasets`, { name: "Bo's" }],
  ["DELETE", `/projects/${p}/datasets/${d}`],
  ["PUT", `/projects/${p}/display`, {}],
  ["POST", `/projects/${p}/metadata/set`, { slides: [s], key: "k", value: "v" }],
  ["POST", `/projects/${p}/slides/from-catalog`, { images: ["0".repeat(20)] }],
  ["DELETE", `/projects/${p}`],
];
for (const [method, path, body] of changes) {
  const his = await site(bo, method, `/api/v1${path}`, body);
  check(!ok(his.status), `Bo could ${method} Ada's ${path}: ${his.status}`);
  check(!his.text.includes(MARK), `the answer to Bo's ${method} ${path} holds what is Ada's`);
}

// Bo's own list, and what the site says of him.
for (const path of ["/api/v1/projects", "/api/v1/home", "/api/v1/my-work", "/api/v1/me"]) {
  const his = await site(bo, "GET", path);
  check(ok(his.status), `Bo's own ${path}: ${his.status}`);
  check(!his.text.includes(MARK) && !his.text.includes(p), `${path} shows Bo what is Ada's`);
}
check((await site(ada, "GET", "/api/v1/projects")).text.includes(p), "Ada's own list lacks her project");

// Nobody without a session gets any of it, nor with a made-up one.
for (const cookie of ["", "__Host-patina_session=made-up"]) {
  const r = await site(cookie, "GET", `/api/v1/projects/${p}/slides`);
  check(!ok(r.status) && !r.text.includes(MARK), `Ada's slides were shown with ${cookie ? "a made-up session" : "no session"}: ${r.status}`);
}

check((await snapshot()) === before, "Ada's project is not as she left it");

console.log(`${asked.length} requests under a project tried as Bo; Ada could read ${adaRead} of them; ${unproven} were refused for what the request lacked before whose project it is came up`);
if (failures.length) {
  console.error(`\n${failures.length} failed`);
  process.exit(1);
}
console.log("two people: passed");
process.exit(0);
