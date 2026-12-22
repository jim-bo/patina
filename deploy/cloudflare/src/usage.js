// Usage counts for the view-only site, kept in Workers Analytics Engine
// (docs/view-only.md, "Usage counts").
//
// Page views and visits come from Cloudflare Web Analytics, which the zone
// injects into every HTML page. This adds what that cannot count: which
// slides people open, and how. Each event is one row: what happened, which
// project and slide, the page it came from, a country and "phone" or
// "desktop". Nothing names or follows a visitor: no cookie, no IP address,
// no user agent string, no visitor id; browsers that send Do Not Track or
// Global Privacy Control send nothing (public/track.js).

// The events a page may send, and what `detail` holds for each.
export const EVENTS = new Set([
  "showcase_open", //  front page: a gallery card (detail: look or app; ct, mri or pet for a scan)
  "hero_open", //      front page: the hero's open button (look or app)
  "hero_zoom", //      front page: zoomed the hero slide (once a page)
  "download", //       front page: a download button (mac)
  "quicklook_open", // quick look: a slide shown (first, or next)
  "deep_zoom", //      quick look or hero: zoomed to half the scanned size or closer
  "view_pick", //      quick look: a channel view button
  "full_viewer", //    quick look: "open the full viewer"
]);
// Recorded by the Worker itself:
//   viewer_open      the web viewer (/app/) opened a slide
//   full_res_tile    a full-resolution tile was served (detail: edge,
//                    stored or rendered: from the data centre's cache, R2,
//                    or the tile server), so deep zoom in /app/ shows up too
const WHERE = new Set(["front", "look", "app"]);
const ID = /^[\w.~-]{1,80}$/;
const BOT = /bot|crawl|spider|slurp|preview|headless|lighthouse|curl|wget|python|node-fetch/i;

function device(request) {
  if (request.headers.get("sec-ch-ua-mobile") === "?1") return "phone";
  return /Mobi|Android|iPhone|iPad/.test(request.headers.get("user-agent") ?? "") ? "phone" : "desktop";
}

/** Write one event, if the site has the EVENTS binding. Never throws. */
export function record(env, request, event, { project = "", slide = "", where = "", detail = "" } = {}) {
  if (!env.EVENTS) return;
  if (BOT.test(request.headers.get("user-agent") ?? "")) return;
  try {
    env.EVENTS.writeDataPoint({
      indexes: [event],
      blobs: [event, project, slide, where, request.cf?.country ?? "", device(request), detail],
      doubles: [1],
    });
  } catch {
    // Counting must never break the site.
  }
}

const clean = (v, re) => (typeof v === "string" && re.test(v) ? v : "");

/** `POST /api/v1/events` from public/track.js: always 204, whatever it holds. */
export async function postEvent(request, env) {
  const done = new Response(null, { status: 204, headers: { "cache-control": "no-store" } });
  const size = Number(request.headers.get("content-length") ?? 0);
  if (size > 1024) return done;
  let body;
  try {
    const text = await request.text();
    if (text.length > 1024) return done;
    body = JSON.parse(text);
  } catch {
    return done;
  }
  if (!body || typeof body !== "object" || !EVENTS.has(body.event)) return done;
  record(env, request, body.event, {
    project: clean(body.project, ID),
    slide: clean(body.slide, ID),
    where: WHERE.has(body.where) ? body.where : "",
    detail: clean(body.detail, /^[a-z]{1,12}$/),
  });
  return done;
}
