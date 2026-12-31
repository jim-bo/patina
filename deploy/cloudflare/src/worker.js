// The view-only Patina site on Cloudflare (docs/view-only.md).
//
// It answers the web viewer's /api/v1 GETs from a snapshot that
// `patina-server publish-static` wrote to R2, and serves the viewer, the
// landing page and the docs as static assets. Nothing here writes, except
// the tile cache: tiles found at TILE_ORIGIN are kept in R2 so each one is
// fetched once.
//
// It also shows the data catalog's open-licence slides (src/catalog.js),
// from tile packs in R2 (src/packs.js) and, for what those lack, the tile
// server, within a monthly limit (src/books.js), and the guided demos'
// slides (src/guides.js), from static files.
//
// Bindings (wrangler.jsonc):
//   SNAPSHOT     R2 bucket holding current.json, manifests/ and blobs/
//   TILES        R2 bucket for cached tiles (may be the same bucket)
//   ASSETS       static assets: /app/ (the web build), /, /docs/
//   TILE_SERVER  optional: the tile server container (tiles/),
//                one instance per image, asked for tiles not cached yet
//   TILE_ORIGIN  optional, instead: a patina-server with [slides]
//                public_tiles on, asked for tiles not cached yet
//   LEDGER       optional: the site's books (src/ledger.js): how long tile
//                servers ran this month, what is stored, what is viewed.
//                Without it tile servers start with no limit
//   RENDER_LIMIT, TILE_LIMIT  optional: rate limits per visitor on tiles to
//                be made, and on all tiles this data centre has not cached
//   ASK_LIMIT    optional: a rate limit per visitor on searches of the
//                catalog and on usage counts
//   ACCOUNTS_ORIGIN, ACCOUNTS_SECRET  optional: the server that keeps
//                signed-in people's projects (src/accounts.js); without
//                them nobody signs in
//   EVENTS       optional: a Workers Analytics Engine dataset for usage
//                counts (src/usage.js); without it nothing is counted

import { accounts, accountsOn, theme } from "./accounts.js";
import { LEASE_SLACK_MS } from "./books.js";
import { cellsAnswer, cellsPart, forgetCells } from "./cells.js";
import { JSON_NULL, catalogAnswer, catalogImage, catalogOutlines, catalogProject, catalogScans, catalogSource, forgetLists, isRun, scanOutlines } from "./catalog.js";
import { cleanup } from "./cleanup.js";
import { GUIDE, assetBucket, guidePack, guideProject, isGuideImage, isGuideProject } from "./guides.js";
import { forgetPacks, openPack, packKey, packThumbnail, packTile } from "./packs.js";
import { kind, tilePrefix, versions } from "./renderer.js";
import { postEvent, record } from "./usage.js";

const FORMAT = 1;
const MANIFEST_TTL_MS = 30_000;
const API_CACHE = "public, max-age=60";
const TILE_CACHE = "public, max-age=86400, immutable";

const IMAGE_TILE = /^\/api\/v1\/images\/([0-9a-f]{20})\/tiles\/(\d{1,2})\/(\d{1,7})\/(\d{1,7})$/;
const CHANNELS = /^\d{1,4}(,\d{1,4}){0,63}$/;
/** The longest search of the catalog, in characters. */
const MOST_ASKED = 200;

// The manifest in use, kept between requests on one isolate.
let loaded = null; // { version, manifest, images: Set, checkedAt }

/** When this isolate last got a lease on a slide's tile server. */
const leased = new Map();

/** For tests: forget the manifest and everything else kept. */
export function reset() {
  loaded = null;
  leased.clear();
  forgetLists();
  forgetPacks();
  forgetCells();
}

function json(status, body, headers = {}) {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json", ...headers },
  });
}

function error(status, kind, message, headers = {}) {
  return json(status, { error: kind, message }, headers);
}

async function readJson(bucket, key) {
  const obj = await bucket.get(key);
  return obj ? JSON.parse(await obj.text()) : null;
}

/** The live manifest: current.json is read again at most every 30 s. */
async function manifest(env, now = Date.now()) {
  if (loaded && now - loaded.checkedAt < MANIFEST_TTL_MS) return loaded;
  const current = await readJson(env.SNAPSHOT, "current.json");
  if (!current) throw new Error("no current.json in the snapshot bucket");
  if (current.format !== FORMAT) throw new Error(`snapshot format ${current.format} is not ${FORMAT}`);
  if (loaded && loaded.version === current.version) {
    loaded.checkedAt = now;
    return loaded;
  }
  const m = await readJson(env.SNAPSHOT, current.manifest);
  if (!m) throw new Error(`${current.manifest} is missing`);
  loaded = { version: m.version, manifest: m, images: new Set(m.images), checkedAt: now };
  return loaded;
}

async function blob(env, entry, request) {
  const etag = `"${entry.blob.slice(entry.blob.lastIndexOf("/") + 1)}"`;
  const headers = { "cache-control": API_CACHE, etag };
  if (entry.status === 204) return new Response(null, { status: 204, headers });
  if (request.headers.get("if-none-match") === etag) return new Response(null, { status: 304, headers });
  const obj = await env.SNAPSHOT.get(entry.blob);
  if (!obj) return error(500, "internal", `snapshot file ${entry.blob} is missing`);
  // Cloudflare compresses text on its own but not binary blobs (detection
  // sets reach 100 MB); gzip those here for browsers that take it.
  const zip =
    entry.content_type === "application/octet-stream" &&
    (entry.bytes ?? 0) > 1024 &&
    /\bgzip\b/.test(request.headers.get("accept-encoding") ?? "");
  if (zip) headers["content-encoding"] = "gzip";
  // Its size once unpacked, for the viewer to show how far along it is.
  if (zip) headers["x-patina-bytes"] = String(entry.bytes);
  headers.vary = "accept-encoding";
  const body = request.method === "HEAD" ? null : zip ? obj.body.pipeThrough(new CompressionStream("gzip")) : obj.body;
  return new Response(body, {
    status: entry.status ?? 200,
    headers: { "content-type": entry.content_type, ...headers },
    // Already compressed: the runtime must not do it again.
    encodeBody: zip ? "manual" : "automatic",
  });
}

/** `/api/v1/catalog?q=...`: the published entries whose text holds every word. */
async function catalogSearch(env, m, q, request) {
  const entry = m.manifest.routes["/api/v1/catalog"];
  if (!entry) return error(404, "not_found", "this site shows no catalog");
  if (!q.trim()) return blob(env, entry, request);
  if (q.length > MOST_ASKED) return error(400, "bad_request", `q takes at most ${MOST_ASKED} characters`);
  // Each search reads the whole catalog.
  const over = await limited(env.ASK_LIMIT, request);
  if (over) return over;
  const all = JSON.parse(await (await env.SNAPSHOT.get(entry.blob)).text());
  const words = q.toLowerCase().split(/\s+/).filter(Boolean);
  const datasets = (all.datasets ?? []).filter((d) => {
    const text = JSON.stringify(d).toLowerCase();
    return words.every((w) => text.includes(w));
  });
  return json(200, { ...all, query: q, count: datasets.length, datasets }, { "cache-control": API_CACHE });
}

/** A tile's type: as stored, else from its first bytes (`rclone sync`
 * uploads publish-static's rendered tiles with no content type). */
function tileType(stored, bytes) {
  if (stored && stored !== "application/octet-stream") return stored;
  if (bytes[0] === 0xff && bytes[1] === 0xd8) return "image/jpeg";
  if (bytes[0] === 0x89 && bytes[1] === 0x50) return "image/png";
  const magic = String.fromCharCode(...bytes.subarray(0, 4));
  if (magic === "PCV1") return "application/x-patina-view";
  if (magic === "PCH1") return "application/x-patina-channels";
  return "application/octet-stream";
}

function tileKey(prefix, image, level, col, row, channels, enc) {
  return `${prefix}${image}/${level}/${col}/${row}${channels ? `.c${channels}` : ""}${enc ? `.${enc}` : ""}`;
}

/** The address of an image this site shows, and whether it is one of its
 * own examples; null for any other image. */
async function known(env, m, image) {
  if (m?.images.has(image)) return { uri: m.manifest.image_uris?.[image], example: true };
  if (await isGuideImage(env, image)) return { uri: GUIDE, example: false };
  const c = await catalogImage(env, image);
  return c && { uri: c.uri, example: false };
}

/** The newest pack of `which` ("overview" or "full") for a slide. Whether
 * its tiles have channels is not known before a pack is open, so both kinds'
 * versions are looked for. */
async function pack(env, which, image, uri) {
  if (uri === GUIDE) return openPack(store(env, uri), guidePack(image));
  const tried = new Set([...versions(kind(uri, false)), ...versions(kind(uri, true))]);
  for (const v of [...tried].sort((a, b) => b - a)) {
    const p = await openPack(env.TILES, packKey(which, v, image));
    if (p) return p;
  }
  return null;
}

/** Where a slide's pack is. */
const store = (env, uri) => (uri === GUIDE ? assetBucket(env) : env.TILES);

const visitor = (request) => request.headers.get("cf-connecting-ip") ?? "";

/** Null while a visitor is within `limiter`, else the answer to give. */
async function limited(limiter, request) {
  if (!limiter || (await limiter.limit({ key: visitor(request) })).success) return null;
  return error(429, "rate_limited", "Too many requests from your network; try again in a minute", { "retry-after": "60" });
}

/** Ask the tile server, if the month's limit allows it. Always answers. */
async function ask(request, env, image, uri, path) {
  // All there is of a demo's slide is in its pack.
  if (uri === GUIDE) return error(404, "not_found", "this slide has no such tile");
  // Nor does the tile server read Xenium runs: all of one is in its pack.
  if (isRun(uri)) return error(404, "not_found", "this run has no such tile");
  // The tile server has no database: it is told the image's slide URI.
  const headers = uri ? { "x-patina-uri": uri } : {};
  // dnt: a Patina site asked this way must not count it as a visitor.
  if (env.TILE_ORIGIN) return fetch(`${env.TILE_ORIGIN.replace(/\/$/, "")}${path}`, { headers: { ...headers, dnt: "1" } });
  if (!env.TILE_SERVER || !uri) return error(404, "not_found", "this tile is not cached yet");
  const over = await limited(env.RENDER_LIMIT, request);
  if (over) return over;
  const now = Date.now();
  if (env.LEDGER && now - (leased.get(image) ?? 0) > LEASE_SLACK_MS) {
    const lease = await books(env).lease(image);
    if (!lease.ok) {
      return lease.why === "busy"
        ? error(503, "render_busy", "Many slides are being prepared right now; try again in a few minutes", { "retry-after": "120" })
        : error(503, "render_paused", "This month's budget for preparing close-ups is spent; slides show their zoomed-out views until next month", { "retry-after": "3600" });
    }
    leased.set(image, now);
    if (leased.size > 1000) leased.delete(leased.keys().next().value);
  }
  // One container per image, so it keeps that slide open.
  const go = () => env.TILE_SERVER.getByName(image).fetch(new Request(`http://tiles${path}`, { headers }));
  // The connection drops when the tile server is redeployed or its host
  // changes; a second try reaches the new one.
  return go().catch(go);
}

const books = (env) => env.LEDGER.getByName("books");

/** A tile's address with nothing but its channels and encoding after it. */
export function tileAddress(url) {
  const to = new URL(url.pathname, url);
  for (const name of ["c", "enc"]) {
    const value = url.searchParams.get(name);
    if (value && !(name === "enc" && value === "raw")) to.searchParams.set(name, value);
  }
  return to.href;
}

function pixels(request, bytes, type, from) {
  return new Response(request.method === "HEAD" ? null : bytes, {
    headers: { "content-type": type, "cache-control": TILE_CACHE, "x-patina-tile": from },
  });
}

async function tile(request, env, ctx, m, match, url) {
  const [, image, l, c, r] = match;
  const [level, col, row] = [l, c, r].map(Number);
  const it = await known(env, m, image);
  if (!it) return error(404, "not_found", `image ${image}`);
  const { uri } = it;
  const channels = url.searchParams.get("c") || "";
  if (channels && !CHANNELS.test(channels)) return error(400, "bad_request", "c takes channel numbers, as 0,3,5");
  // enc=view: multichannel tiles as 8-bit JPEG per channel (a tenth of the
  // raw planes); cached apart from raw tiles.
  let enc = url.searchParams.get("enc") || "";
  if (enc === "raw") enc = "";
  if (enc && enc !== "view") return error(400, "bad_request", "enc takes raw or view");
  const over = await limited(env.TILE_LIMIT, request);
  if (over) return over;

  const kept = async () => {
    for (const v of versions(kind(uri, !!channels))) {
      const hit = await env.TILES.get(tileKey(tilePrefix(v), image, level, col, row, channels, enc));
      if (!hit) continue;
      const bytes = new Uint8Array(await hit.arrayBuffer());
      return pixels(request, bytes, tileType(hit.httpMetadata?.contentType, bytes), "stored");
    }
    return null;
  };
  // Packs hold what the viewer asks for: whole tiles of a plain slide, one
  // channel at a time (enc=view) of the others.
  const packed = async () => {
    const channel = enc === "view" && /^\d+$/.test(channels) ? Number(channels) : null;
    if (channel === null && (channels || enc)) return null;
    for (const which of ["overview", "full"]) {
      const p = await pack(env, which, image, uri);
      const bytes = p && (await packTile(store(env, uri), p, level, col, row, channel));
      // The slide's file is damaged there: asking the tile server won't help.
      if (bytes && !bytes.length) return error(404, "not_found", "this tile cannot be read from the slide's file", { "cache-control": API_CACHE });
      if (bytes) return pixels(request, bytes, tileType(null, bytes), "stored");
    }
    return null;
  };
  // Where it most likely is first.
  for (const look of it.example ? [kept, packed] : [packed, kept]) {
    const res = await look();
    if (res) return res;
  }

  const params = new URLSearchParams();
  if (channels) params.set("c", channels);
  if (enc) params.set("enc", enc);
  const q = params.size ? `?${params.toString().replaceAll("%2C", ",")}` : "";
  const res = await ask(request, env, image, uri, `${url.pathname}${q}`);
  if (res.status !== 200) {
    if ([404, 429, 503].includes(res.status) && res.headers.get("content-type") === "application/json") return res;
    return error(res.status === 404 ? 404 : 502, res.status === 404 ? "not_found" : "internal", `tile origin answered ${res.status}`);
  }
  const type = res.headers.get("content-type") ?? "image/jpeg";
  const bytes = await res.arrayBuffer();
  const [newest] = versions(kind(uri, !!channels));
  const key = tileKey(tilePrefix(newest), image, level, col, row, channels, enc);
  ctx.waitUntil(env.TILES.put(key, bytes, { httpMetadata: { contentType: type } }));
  if (env.LEDGER && !it.example) ctx.waitUntil(books(env).stored(image, bytes.byteLength));
  return pixels(request, bytes, type, "rendered");
}

/** `/images/{id}/...` of a catalog slide: its info, channel statistics,
 * thumbnail, and `ready`, which says how far one can zoom in now. */
async function catalogSlide(request, env, ctx, image, uri, part) {
  const p = await pack(env, "overview", image, uri);
  const headers = { "cache-control": API_CACHE };
  if (part === "info") {
    if (env.LEDGER && request.method === "GET" && uri !== GUIDE) ctx.waitUntil(books(env).viewed(image));
    if (p) return json(200, p.header.info, headers);
    const res = await ask(request, env, image, uri, `/api/v1/images/${image}/info`);
    return res.ok ? json(200, await res.json(), headers) : res;
  }
  if (part === "stats") return p?.header.stats ? json(200, p.header.stats, headers) : error(404, "not_found", "no channel statistics");
  if (part === "ready") {
    const all = p && p.header.levels.length === p.header.info.levels.length;
    const full = all || !!(await pack(env, "full", image, uri));
    const state = env.LEDGER ? await books(env).state() : { paused: false };
    return json(200, { overview: !!p, full, paused: state.paused, until: state.until }, headers);
  }
  const bytes = p && (await packThumbnail(store(env, uri), p));
  if (!bytes) return error(404, "not_found", "no thumbnail yet", headers);
  return pixels(request, bytes, "image/jpeg", "stored");
}

/** The viewer's questions about the catalog; null when `path` is not one. */
async function catalog(request, env, ctx, path) {
  const of = path.match(/^\/api\/v1\/projects\/((?:catalog|guide)\.[^/]+)(\/.*)?$/);
  const id = of && decodeURIComponent(of[1]);
  const p = id && (await (isGuideProject(id) ? guideProject : catalogProject)(env, id));
  const slide = path.match(/^\/api\/v1\/(?:images|projects\/(?:catalog|guide)\.[^/]+\/slides)\/([0-9a-f]{20})\/(info|stats|thumbnail|ready)$/);
  if (slide) {
    const c = await known(env, null, slide[1]);
    if (c) return catalogSlide(request, env, ctx, slide[1], c.uri, slide[2]);
  }
  if (!p) return null;
  // Only of a slide in this very list, as with everything else here.
  const part = cellsPart(of[2] ?? "", new URL(request.url).searchParams);
  if (part && p.slides.some((s) => s.image === part.image)) {
    const res = await cellsAnswer(request, env.TILES, part);
    if (res) return res;
    if (res === null || /\/genes/.test(of[2])) return error(404, "not_found", "no such gene counts");
  }
  const drawn = await catalogOutlines(env, p, of[2] ?? "");
  if (drawn === null) return error(503, "unavailable", "the slide's outlines could not be read from its dataset; try again in a minute", { "cache-control": "no-store" });
  // They change only with a new release of the dataset.
  if (drawn) return json(200, drawn, { "cache-control": "public, max-age=3600" });
  const answer = catalogAnswer(p, of[2] ?? "");
  if (answer === null) return null;
  const headers = { "cache-control": API_CACHE };
  if (answer === undefined) return new Response(null, { status: 204, headers });
  return json(200, answer === JSON_NULL ? null : answer, headers);
}

async function api(request, env, ctx) {
  const url = new URL(request.url);
  const path = url.pathname.replace(/\/+$/, "") || "/";
  // The viewer notes which slides were opened, for a server's home page;
  // a view-only site keeps nothing, and that is not an error.
  // It is counted, though, as the full viewer opening a slide.
  const opened = path.match(/^\/api\/v1\/projects\/([^/]+)\/slides\/([^/]+)\/opened$/);
  const own = await accounts(request, env, path, {
    published: async (p) => {
      const entry = (await manifest(env)).manifest.routes[p];
      return entry ? JSON.parse(await (await env.SNAPSHOT.get(entry.blob)).text()) : null;
    },
    isPublic: async (id) => id.startsWith("catalog.") || isGuideProject(id) || !!(await manifest(env)).manifest.projects?.includes(id),
    catalogSlide: (image) => catalogSource(env, image),
    catalogScans: (dataset) => catalogScans(env, dataset),
  });
  if (own) return own;
  if (request.method === "POST" && opened) {
    const id = (s) => decodeURIComponent(s).slice(0, 80);
    record(env, request, "viewer_open", { project: id(opened[1]), slide: id(opened[2]), where: "app" });
    return new Response(null, { status: 204 });
  }
  // Usage events from the front page and the quick look (src/usage.js).
  if (request.method === "POST" && path === "/api/v1/events") {
    // Past the limit nothing is counted; the page is told the same either way.
    if (await limited(env.ASK_LIMIT, request)) return new Response(null, { status: 204, headers: { "cache-control": "no-store" } });
    return postEvent(request, env);
  }
  // A signed-in person's viewer asks for slides with a filter, as it asks a
  // server. Here the one answer is every slide, and the viewer filters.
  const query = request.method === "POST" && /^\/api\/v1\/projects\/[^/]+\/slides\/query$/.test(path);
  if (request.method !== "GET" && request.method !== "HEAD" && !query) {
    return error(405, "read_only", "This site is view-only: you can look, but not change anything", {
      allow: "GET, HEAD",
    });
  }
  if (path === "/api/v1/me" || path === "/api/v1/terms") {
    return error(401, "unauthorized", accountsOn(env) ? "Sign in first" : "This site is view-only; nobody signs in");
  }
  const m = await manifest(env);
  const t = path.match(IMAGE_TILE);
  if (t) {
    // Tiles go through the data centre's cache first; a hit there costs
    // no R2 read.
    const edge = typeof caches !== "undefined" && request.method === "GET" ? caches.default : null;
    // Under the address with only what a tile is made from, so that anything
    // else added to it finds the same tile.
    const kept = edge && tileAddress(url);
    const cached = edge && (await edge.match(kept));
    const full = t[2] === "0" && request.method === "GET";
    if (cached) {
      if (full) record(env, request, "full_res_tile", { detail: "edge" });
      return cached;
    }
    const res = await tile(request, env, ctx, m, t, url);
    if (full && res.status === 200) record(env, request, "full_res_tile", { detail: res.headers.get("x-patina-tile") ?? "" });
    if (edge && res.status === 200) ctx.waitUntil(edge.put(kept, res.clone()));
    return res;
  }
  if (path === "/api/v1/catalog") return catalogSearch(env, m, url.searchParams.get("q") ?? "", request);
  const drawn = path.match(/^\/api\/v1\/catalog\/outlines\/([0-9a-f-]{36})$/);
  if (drawn) return json(200, await scanOutlines(env, drawn[1]), { "cache-control": API_CACHE });
  const routes = m.manifest.routes;
  // A path published with its query wins; otherwise the query is ignored
  // (a snapshot holds one answer per path).
  const entry = (url.search && routes[path + url.search]) || routes[path];
  if (!entry) {
    const c = await catalog(request, env, ctx, path);
    if (c) return c;
    // A published project has no review workflows; say so rather than 404,
    // which the viewer would show as an error on every slide it opens.
    const w = path.match(/^\/api\/v1\/projects\/([^/]+)\/workflows$/);
    if (w && m.manifest.projects?.includes(decodeURIComponent(w[1]))) return json(200, [], { "cache-control": API_CACHE });
    // A snapshot from before findings has none.
    const f = path.match(/^\/api\/v1\/projects\/([^/]+)\/findings$/);
    if (f && m.manifest.projects?.includes(decodeURIComponent(f[1]))) return json(200, { findings: [], can_add: false }, { "cache-control": API_CACHE });
    // Nor agent notes: the viewer asks for them on every slide it opens and
    // would say it could not read them.
    const n = path.match(/^(\/api\/v1\/projects\/[^/]+\/slides\/[^/]+)\/notes(\/rev)?$/);
    if (n && routes[n[1]]) {
      const headers = { "cache-control": API_CACHE };
      return n[2] ? json(200, { rev: 0 }, headers) : new Response(null, { status: 204, headers });
    }
    return error(404, "not_found", `${path} is not on this site`);
  }
  return blob(env, entry, request);
}

/** What every answer says to the browser, files included
 * (public/_headers holds the same for those the Worker never sees): take
 * the content type as given, show the site in no other site's frame, and
 * come back over HTTPS. */
export const HEADERS = {
  "x-content-type-options": "nosniff",
  "x-frame-options": "DENY",
  "content-security-policy": "frame-ancestors 'none'",
  "referrer-policy": "strict-origin-when-cross-origin",
  "strict-transport-security": "max-age=31536000",
};

/** `res` with HEADERS, where it does not set them itself. */
function withHeaders(res) {
  const missing = Object.entries(HEADERS).filter(([name]) => !res.headers.has(name));
  if (!missing.length) return res;
  try {
    for (const [name, value] of missing) res.headers.set(name, value);
    return res;
  } catch {
    // From a cache or another server: its headers can't be changed.
    const copy = new Response(res.body, res);
    for (const [name, value] of missing) copy.headers.set(name, value);
    return copy;
  }
}

export default {
  async fetch(request, env, ctx) {
    return withHeaders(await answer(request, env, ctx));
  },

  /** Once a day (`triggers` in wrangler.jsonc): keep R2 within its limits. */
  async scheduled(_event, env) {
    if (!env.LEDGER) return;
    const m = await manifest(env);
    const done = await cleanup({
      bucket: env.TILES,
      ledger: books(env),
      keep: m.images,
      overviewGb: Number(env.OVERVIEW_GB || 300),
      closeupGb: Number(env.CLOSEUP_GB || 100),
    });
    console.log(`clean-up: ${JSON.stringify(done)}`);
  },
};

/** The answer, before HEADERS. */
async function answer(request, env, ctx) {
  const { pathname } = new URL(request.url);
  if (pathname.startsWith("/api/")) {
    try {
      return await api(request, env, ctx);
    } catch (e) {
      // What went wrong is for the log (`npx wrangler tail`), not the visitor.
      console.error(`${request.method} ${pathname}: ${e?.stack ?? e}`);
      return error(500, "internal", "Something went wrong on this site; try again in a minute");
    }
  }
  if (accountsOn(env) && pathname.startsWith("/theme/")) return theme(request, env);
  if (pathname === "/mcp") return error(404, "not_found", "this site has no MCP endpoint yet");
  return file(await env.ASSETS.fetch(request));
}

/** A file, or that it isn't there. Cloudflare gives the rules of
 * public/_headers to a missing file too: a browser that asked for the new
 * viewer in the seconds before a deploy reached it would remember for a year
 * that there is none. */
function file(res) {
  if (res.ok || res.status === 304 || !res.headers.has("cache-control")) return res;
  const headers = new Headers(res.headers);
  headers.set("cache-control", "no-store");
  return new Response(res.body, { status: res.status, statusText: res.statusText, headers });
}
