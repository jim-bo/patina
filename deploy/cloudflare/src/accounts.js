// Signed-in people on patina.bio (docs/view-only.md, "Accounts"). Accounts
// and what people save live on a patina-server behind this Worker, which
// answers nobody else ([server] trusted_proxy = "worker" in docs/server.md).
// Here is what goes to it: signing in, and what a signed-in person asks
// about themselves and their own projects. Everything else (the published
// projects, the catalog, every slide image) is still answered here, so
// looking around never waits for that server.
//
// Vars and secrets; without the first the site has no accounts:
//   ACCOUNTS_ORIGIN    the server's address
//   ACCOUNTS_SECRET    what it expects in X-Patina-Proxy-Secret
//   ACCOUNTS_PROVIDER  the sign-in provider's id there (default auth0)
//   ACCOUNTS_LIMIT     optional binding: a rate limit per visitor

import { isRun } from "./catalog.js";
import { keepable } from "./outlines.js";

/** The server's session cookie (SECURE_COOKIE in its server.rs). */
const COOKIE = "__Host-patina_session";
/** Long enough for a sleeping server to wake up. */
const PATIENCE_MS = 60_000;
/** Google Cloud takes 32 MB in a request, and says so in a page of its own. */
const MOST_SENT = 32_000_000;
/** What of their own projects a person may change, as [method, the path
 * after the project]. Anything not here is refused, above all the server's
 * ways to add a slide by its address: slides come from this site's catalog
 * only (FROM_CATALOG). Cell detection is the server's to allow and to limit
 * ([limits.detection] in docs/server.md); taking its cells off again, or
 * giving them classes, sends the cells. Workflows and uploads are not
 * offered. */
const CHANGES = [
  ["PATCH DELETE", /^$/],
  ["POST", /^\/slides\/(query|remove)$/],
  ["PATCH", /^\/slides\/[^/]+$/],
  ["PUT", /^\/slides\/[^/]+\/(annotations|thumbnail)$/],
  ["POST", /^\/slides\/[^/]+\/(notes|opened|analysis|analysis\/estimate)$/],
  ["PUT DELETE", /^\/slides\/[^/]+\/detections$/],
  ["PUT", /^\/display$/],
  ["POST PUT DELETE", /^\/findings(\/[^/]+)?$/],
  ["POST PATCH DELETE", /^\/datasets(\/[^/]+(\/(link|unlink))?)?$/],
  ["POST PATCH DELETE", /^\/tags\/[^/]+$/],
  ["POST", /^\/metadata\/(set|remove)$/],
  ["POST", /^\/trash\/[^/]+\/restore$/],
];
/** Not to be read either: waiting for others' changes keeps a connection
 * open, and the server is paid for by the time it is busy; tiles are at
 * /images/, from here. */
const NOT_READ = /\/notes\/changes$|\/tiles\/|\/associated\//;
const FROM_CATALOG = "/slides/from-catalog";
/** Slides added at once: the server opens each. */
const AT_ONCE = 20;
/** Scans of the same patients: `scans/from-catalog` adds, `scans/remove`
 * takes out. The server's own way to set a project's scans takes any public
 * series, so it is not in CHANGES: this site offers only some
 * (docs/view-only.md, "Scans of the catalog's patients"). */
const SCANS = /^\/scans\/(from-catalog|remove)$/;
/** Scans in one request, and of one dataset in one project. */
const SCANS_AT_ONCE = 500;
const MOST_SCANS = 2000;
const SIGNING_IN = /^\/api\/v1\/auth\/oidc\/(callback|[A-Za-z0-9_-]+\/authorize)$/;
const ABOUT_ME = /^\/api\/v1\/(me|home|my-work|terms|terms\/accept)$/;
/** Which cell detectors there are and how much the person may run them, and
 * how a run gets on or that it should stop: the server answers people about
 * their own runs only. */
const DETECTION = [
  ["GET", /^\/api\/v1\/(analysis\/detectors|jobs\/[^/]+)$/],
  ["POST", /^\/api\/v1\/jobs\/[^/]+\/cancel$/],
];
const PROJECT = /^\/api\/v1\/projects\/([^/]+)(\/.*)?$/;

export const accountsOn = (env) => !!(env.ACCOUNTS_ORIGIN && env.ACCOUNTS_SECRET);

const signedIn = (request) => (request.headers.get("cookie") ?? "").split(";").some((c) => c.trim().startsWith(`${COOKIE}=`));

const problem = (status, error, message, headers = {}) =>
  new Response(JSON.stringify({ error, message }), { status, headers: { "content-type": "application/json", "cache-control": "no-store", ...headers } });

/** Send a request on, as it is but for who vouches for it. */
async function pass(request, env, path, init) {
  const visitor = request.headers.get("cf-connecting-ip") ?? "";
  if (env.ACCOUNTS_LIMIT && !(await env.ACCOUNTS_LIMIT.limit({ key: visitor })).success) {
    return problem(429, "rate_limited", "Too many requests from your network; try again in a minute", { "retry-after": "60" });
  }
  const to = new URL(request.url);
  const origin = new URL(env.ACCOUNTS_ORIGIN);
  to.protocol = origin.protocol;
  to.host = origin.host;
  to.port = origin.port;
  if (path) to.pathname = path;
  const headers = new Headers(request.headers);
  // Set, not added: a visitor may have sent headers of the same names.
  headers.set("x-patina-proxy-secret", env.ACCOUNTS_SECRET);
  headers.set("x-patina-visitor", visitor);
  // The body sent on may not be the one that came.
  headers.delete("content-length");
  const method = init?.method ?? request.method;
  const body = method === "GET" || method === "HEAD" ? undefined : (init?.body ?? (await request.arrayBuffer()));
  if (body?.byteLength > MOST_SENT) return problem(413, "too_large", "This slide has too many cells to change them here");
  let res;
  // Until it answers: the cells of a whole slide take longer to come than that.
  const waited = new AbortController();
  const timer = setTimeout(() => waited.abort(), PATIENCE_MS);
  try {
    // Its redirects are the browser's to follow, cookies and all.
    res = await fetch(to, { method, headers, body, redirect: "manual", signal: waited.signal });
  } catch {
    return problem(503, "accounts_unavailable", "Accounts can't be reached right now, so your own projects can't be shown or changed. Everything else on this site still works. Try again in a minute.", { "retry-after": "60" });
  } finally {
    clearTimeout(timer);
  }
  const out = new Response(res.body, res);
  if (!out.headers.has("cache-control")) out.headers.set("cache-control", "no-store");
  return out;
}

/** `GET /server`: with a session, the accounts server's own answer. Else
 * the published one, which says that nobody signs in, and where one can.
 * `public_site` tells the page that there are published projects as well. */
async function server(request, env, published) {
  let ended = false;
  if (signedIn(request)) {
    const [me, info] = await Promise.all(["/api/v1/me", "/api/v1/server"].map((p) => pass(request, env, p, { method: "GET" })));
    if (me.ok && info.ok) return Response.json({ ...(await info.json()), public_site: true }, { headers: { "cache-control": "no-store" } });
    ended = me.status === 401;
  }
  const headers = new Headers({ "content-type": "application/json", "cache-control": "no-store" });
  // Without this the browser would ask after a session that is over on
  // every page.
  if (ended) headers.set("set-cookie", `${COOKIE}=; Path=/; Max-Age=0; HttpOnly; Secure; SameSite=Lax`);
  const sign_in_url = `/api/v1/auth/oidc/${env.ACCOUNTS_PROVIDER || "auth0"}/authorize?client=web`;
  return new Response(JSON.stringify({ ...(await published()), public_site: true, sign_in_url }), { headers });
}

/** `GET /projects`: a person's own first, marked `mine`, then the published
 * ones. */
async function projects(request, env, published) {
  const res = await pass(request, env);
  // Over, or out of reach: the published ones are here all the same.
  if (!res.ok) return null;
  const own = (await res.json()).map((p) => ({ ...p, mine: true }));
  const list = [...own, ...((await published()) ?? [])];
  return new Response(JSON.stringify(list), { headers: { "content-type": "application/json", "cache-control": "no-store" } });
}

/** Put a catalog slide's published outlines on the slide `id` of a person's
 * project. What is on it stays as it is, so adding a slide again brings only
 * those that are missing. False when they could not be read or saved. */
async function bringOutlines(request, env, project, id, source) {
  const drawn = await source.outlines();
  if (!drawn) return drawn === undefined;
  const at = `/api/v1/projects/${project}/slides/${encodeURIComponent(id)}/annotations`;
  // Once more if someone saved in between.
  for (let tries = 0; tries < 2; tries++) {
    const now = await pass(request, env, at, { method: "GET" });
    if (!now.ok) return false;
    const { revision, features } = await now.json();
    const there = new Set(features.features.map((f) => f.id));
    const missing = drawn.features.filter((f) => !there.has(f.id));
    if (!missing.length) return true;
    const all = { ...features, features: [...features.features, ...missing.map(keepable)] };
    const saved = await pass(request, env, at, { method: "PUT", body: JSON.stringify({ features: all, base_revision: revision }) });
    if (saved.ok) return true;
    if (saved.status !== 409) return false;
  }
  return false;
}

/** `POST /projects/ID/slides/from-catalog {images: [...]}`: add slides of the
 * catalog, by image id, with what the catalog says of them and the outlines
 * published with them. A slide whose outlines could not come is added all
 * the same, and marked `outlines_missing`. */
async function fromCatalog(request, env, project, site) {
  const { images } = await request.json().catch(() => ({}));
  if (!Array.isArray(images) || !images.length || images.length > AT_ONCE || !images.every((i) => /^[0-9a-f]{20}$/.test(i))) {
    return problem(400, "bad_request", `images takes 1 to ${AT_ONCE} image ids`);
  }
  const found = await Promise.all(images.map(site.catalogSlide));
  if (found.includes(null)) return problem(404, "not_found", "Only slides of this site's data catalog can be added to a project");
  // The accounts server reads slides where they are published, and a run is
  // not one file there.
  if (found.some((s) => isRun(s.uri))) return problem(400, "bad_request", "Xenium and Visium HD runs can be looked at here but not added to a project yet");
  const [{ dataset }] = found;
  if (found.some((s) => s.dataset !== dataset)) return problem(400, "bad_request", "add one dataset's slides at a time");
  const slides = found.map(({ uri, name, case: of, metadata }) => ({ path: uri, name, ...(of ? { case: of } : {}), metadata }));
  const res = await pass(request, env, `/api/v1/projects/${project}/slides/register`, {
    method: "POST",
    body: JSON.stringify({ slides, source: `catalog:${dataset}` }),
  });
  if (!res.ok) return res;
  const done = await res.json();
  await Promise.all(
    (done.slides ?? []).map(async (s) => {
      const source = s.id && found.find((f) => f.uri === s.path);
      if (source && !(await bringOutlines(request, env, project, s.id, source).catch(() => false))) s.outlines_missing = true;
    }),
  );
  return Response.json(done, { headers: { "cache-control": "no-store" } });
}

/** `POST /projects/ID/scans/from-catalog {dataset, scans: [series]}` and
 * `POST /projects/ID/scans/remove {dataset, scans: [series]}`: change which
 * scans of a catalog dataset a project has. They stay where they are
 * published. Answers how many came or went. */
async function changeScans(request, env, project, what, site) {
  const { dataset, scans } = await request.json().catch(() => ({}));
  if (typeof dataset !== "string" || !Array.isArray(scans) || !scans.length || scans.length > SCANS_AT_ONCE || !scans.every((s) => /^[0-9a-f-]{36}$/.test(s))) {
    return problem(400, "bad_request", `takes a dataset and 1 to ${SCANS_AT_ONCE} scans of it`);
  }
  const at = `/api/v1/projects/${project}/scans`;
  const now = await pass(request, env, at, { method: "GET" });
  if (!now.ok) return now;
  const old = (await now.json()).find((s) => s.catalog === dataset);
  const had = old?.scans ?? [];
  let set = old;
  let all;
  if (what === "remove") {
    const gone = new Set(scans);
    all = had.filter((s) => !gone.has(s.key.split(":")[1]));
  } else {
    const source = await site.catalogScans(dataset);
    const found = scans.map((s) => source?.scans.get(s));
    if (!found.every(Boolean)) return problem(404, "not_found", "Only scans that this site offers can be added to a project");
    const there = new Set(had.map((s) => s.key));
    all = [...had, ...new Set(found.filter((s) => !there.has(s.key)))];
    if (all.length > MOST_SCANS) return problem(400, "too_many", `A project takes at most ${MOST_SCANS.toLocaleString("en")} scans of one dataset`);
    set = source.set;
  }
  const changed = Math.abs(all.length - had.length);
  if (changed) {
    const to = `${at}/${encodeURIComponent(dataset)}`;
    const res = await pass(request, env, to, all.length ? { method: "PUT", body: JSON.stringify({ ...set, scans: all }) } : { method: "DELETE", body: "" });
    if (!res.ok) return res;
  }
  return Response.json({ changed, scans: all.length }, { headers: { "cache-control": "no-store" } });
}

/** The answer to an API request that is about accounts, or null when it is
 * the site's own to answer. `site.published(path)` reads a published JSON
 * answer; `site.isPublic(id)` says whether a project is the site's own;
 * `site.catalogSlide(image)` is what the catalog says of a slide, or null, and
 * `site.catalogScans(dataset)` which scans of a dataset it offers. */
export async function accounts(request, env, path, site) {
  if (!accountsOn(env)) return null;
  if (SIGNING_IN.test(path) && request.method === "GET") return pass(request, env);
  if (path === "/api/v1/auth/session" && request.method === "DELETE") return pass(request, env);
  const read = request.method === "GET" || request.method === "HEAD";
  if (path === "/api/v1/server" && read) return server(request, env, () => site.published(path));
  if (!signedIn(request)) return null;
  if (ABOUT_ME.test(path) || DETECTION.some(([method, what]) => method === request.method && what.test(path))) return pass(request, env);
  if (path === "/api/v1/projects") return read ? projects(request, env, () => site.published(path)) : pass(request, env);
  const [, id, rest = ""] = path.match(PROJECT) ?? [];
  if (!id || (await site.isPublic(decodeURIComponent(id)))) return null;
  if (rest === FROM_CATALOG && request.method === "POST") return fromCatalog(request, env, id, site);
  const scans = request.method === "POST" && rest.match(SCANS);
  if (scans) return changeScans(request, env, id, scans[1], site);
  const allowed = read ? !NOT_READ.test(rest) : CHANGES.some(([methods, what]) => methods.split(" ").includes(request.method) && what.test(rest));
  return allowed ? pass(request, env) : problem(403, "forbidden", "This can't be done on this site");
}

/** The look of the one page the accounts server shows by itself: why a
 * sign-in was refused. */
export const theme = (request, env) => pass(request, env);
