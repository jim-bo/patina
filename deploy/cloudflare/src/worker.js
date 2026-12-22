// The view-only Patina site on Cloudflare (docs/view-only.md).
//
// It answers the web viewer's /api/v1 GETs from a snapshot that
// `patina-server publish-static` wrote to R2, and serves the viewer, the
// landing page and the docs as static assets. Nothing here writes, except
// the tile cache: tiles found at TILE_ORIGIN are kept in R2 so each one is
// fetched once.
//
// Bindings (wrangler.jsonc):
//   SNAPSHOT     R2 bucket holding current.json, manifests/ and blobs/
//   TILES        R2 bucket for cached tiles (may be the same bucket)
//   ASSETS       static assets: /app/ (the web build), /, /docs/
//   TILE_SERVER  optional: the tile server container (tiles/),
//                one instance per image, asked for tiles not cached yet
//   TILE_ORIGIN  optional, instead: a patina-server with [slides]
//                public_tiles on, asked for tiles not cached yet
//   EVENTS       optional: a Workers Analytics Engine dataset for usage
//                counts (src/usage.js); without it nothing is counted

import { postEvent, record } from "./usage.js";

const FORMAT = 1;
const MANIFEST_TTL_MS = 30_000;
const API_CACHE = "public, max-age=60";
const TILE_CACHE = "public, max-age=86400, immutable";

const IMAGE_TILE = /^\/api\/v1\/images\/([0-9a-f]{20})\/tiles\/(\d{1,2})\/(\d{1,7})\/(\d{1,7})$/;
const CHANNELS = /^\d{1,4}(,\d{1,4}){0,63}$/;

// The manifest in use, kept between requests on one isolate.
let loaded = null; // { version, manifest, images: Set, checkedAt }

/** For tests: forget the manifest. */
export function reset() {
  loaded = null;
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

function tileKey(image, level, col, row, channels, enc) {
  return `tiles/${image}/${level}/${col}/${row}${channels ? `.c${channels}` : ""}${enc ? `.${enc}` : ""}`;
}

async function tile(request, env, ctx, m, match, url) {
  const [, image, level, col, row] = match;
  if (!m.images.has(image)) return error(404, "not_found", `image ${image}`);
  const channels = url.searchParams.get("c") || "";
  if (channels && !CHANNELS.test(channels)) return error(400, "bad_request", "c takes channel numbers, as 0,3,5");
  // enc=view: multichannel tiles as 8-bit JPEG per channel (a tenth of the
  // raw planes); cached apart from raw tiles.
  let enc = url.searchParams.get("enc") || "";
  if (enc === "raw") enc = "";
  if (enc && enc !== "view") return error(400, "bad_request", "enc takes raw or view");
  const key = tileKey(image, level, col, row, channels, enc);
  const hit = await env.TILES.get(key);
  if (hit) {
    const bytes = new Uint8Array(await hit.arrayBuffer());
    return new Response(request.method === "HEAD" ? null : bytes, {
      headers: {
        "content-type": tileType(hit.httpMetadata?.contentType, bytes),
        "cache-control": TILE_CACHE,
        "x-patina-tile": "stored",
      },
    });
  }
  const params = new URLSearchParams();
  if (channels) params.set("c", channels);
  if (enc) params.set("enc", enc);
  const q = params.size ? `?${params.toString().replaceAll("%2C", ",")}` : "";
  const uri = m.manifest.image_uris?.[image];
  // The tile server has no database: it is told the image's slide URI.
  const headers = uri ? { "x-patina-uri": uri } : {};
  let res;
  if (env.TILE_ORIGIN) {
    const origin = env.TILE_ORIGIN.replace(/\/$/, "");
    res = await fetch(`${origin}${url.pathname}${q}`, { headers });
  } else if (env.TILE_SERVER && uri) {
    // One container per image, so it keeps that slide open.
    const ask = () => env.TILE_SERVER.getByName(image).fetch(new Request(`http://tiles${url.pathname}${q}`, { headers }));
    // The connection drops when the tile server is redeployed or its host
    // changes; a second try reaches the new one.
    res = await ask().catch(ask);
  } else {
    return error(404, "not_found", "this tile is not cached yet");
  }
  if (res.status !== 200) {
    return error(res.status === 404 ? 404 : 502, res.status === 404 ? "not_found" : "internal", `tile origin answered ${res.status}`);
  }
  const type = res.headers.get("content-type") ?? "image/jpeg";
  const bytes = await res.arrayBuffer();
  ctx.waitUntil(env.TILES.put(key, bytes, { httpMetadata: { contentType: type } }));
  return new Response(request.method === "HEAD" ? null : bytes, {
    headers: { "content-type": type, "cache-control": TILE_CACHE, "x-patina-tile": "rendered" },
  });
}

async function api(request, env, ctx) {
  const url = new URL(request.url);
  const path = url.pathname.replace(/\/+$/, "") || "/";
  // The viewer notes which slides were opened, for a server's home page;
  // a view-only site keeps nothing, and that is not an error.
  // It is counted, though, as the full viewer opening a slide.
  const opened = path.match(/^\/api\/v1\/projects\/([^/]+)\/slides\/([^/]+)\/opened$/);
  if (request.method === "POST" && opened) {
    const id = (s) => decodeURIComponent(s).slice(0, 80);
    record(env, request, "viewer_open", { project: id(opened[1]), slide: id(opened[2]), where: "app" });
    return new Response(null, { status: 204 });
  }
  // Usage events from the front page and the quick look (src/usage.js).
  if (request.method === "POST" && path === "/api/v1/events") return postEvent(request, env);
  if (request.method !== "GET" && request.method !== "HEAD") {
    return error(405, "read_only", "This site is view-only: you can look, but not change anything", {
      allow: "GET, HEAD",
    });
  }
  if (path === "/api/v1/me" || path === "/api/v1/terms") {
    return error(401, "unauthorized", "This site is view-only; nobody signs in");
  }
  const m = await manifest(env);
  const t = path.match(IMAGE_TILE);
  if (t) {
    // Tiles go through the data centre's cache first; a hit there costs
    // no R2 read.
    const edge = typeof caches !== "undefined" && request.method === "GET" ? caches.default : null;
    const cached = edge && (await edge.match(request));
    const full = t[2] === "0" && request.method === "GET";
    if (cached) {
      if (full) record(env, request, "full_res_tile", { detail: "edge" });
      return cached;
    }
    const res = await tile(request, env, ctx, m, t, url);
    if (full && res.status === 200) record(env, request, "full_res_tile", { detail: res.headers.get("x-patina-tile") ?? "" });
    if (edge && res.status === 200) ctx.waitUntil(edge.put(request, res.clone()));
    return res;
  }
  if (path === "/api/v1/catalog") return catalogSearch(env, m, url.searchParams.get("q") ?? "", request);
  const routes = m.manifest.routes;
  // A path published with its query wins; otherwise the query is ignored
  // (a snapshot holds one answer per path).
  const entry = (url.search && routes[path + url.search]) || routes[path];
  if (!entry) {
    // A published project has no review workflows; say so rather than 404,
    // which the viewer would show as an error on every slide it opens.
    const w = path.match(/^\/api\/v1\/projects\/([^/]+)\/workflows$/);
    if (w && m.manifest.projects?.includes(decodeURIComponent(w[1]))) return json(200, [], { "cache-control": API_CACHE });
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

export default {
  async fetch(request, env, ctx) {
    const { pathname } = new URL(request.url);
    if (pathname.startsWith("/api/")) {
      try {
        return await api(request, env, ctx);
      } catch (e) {
        return error(500, "internal", String(e?.message ?? e));
      }
    }
    if (pathname === "/mcp") return error(404, "not_found", "this site has no MCP endpoint yet");
    return env.ASSETS.fetch(request);
  },
};
