// Usage counts for the view-only site, kept in Workers Analytics Engine
// (docs/view-only.md, "Usage counts").
//
// Page views and visits come from Cloudflare Web Analytics, which the zone
// injects into every HTML page. This adds what that cannot count: which
// slides people open, and how. Each event is one row: what happened, which
// project and slide, the page it came from, a country and "phone" or
// "desktop". Nothing names or follows a visitor: no cookie, no IP address,
// no user agent string, no visitor id; browsers that send Do Not Track or
// Global Privacy Control are not counted, here or in public/track.js, nor
// are those left out by scripts/not-counted.js.
//
// "look" is different: one row per area of a slide somebody looked at, with
// the seconds, and no country or device, so that few visitors on a slide
// cannot be told apart by them. public/privacy/index.html tells visitors all
// of this; change the two together.

// The events a page may send, and what `detail` holds for each.
export const EVENTS = new Set([
  "showcase_open", //  front page: a gallery card (detail: look or app; ct, mri or pet for a scan)
  "hero_open", //      front page: the hero's open button (look or app)
  "tour_open", //      front page: a guided tour that runs in the browser (hero or section)
  "hero_zoom", //      front page: zoomed the hero slide (once a page)
  "download", //       front page: a download button (mac)
  "quicklook_open", // quick look: a slide shown (first, or next)
  "deep_zoom", //      quick look or hero: zoomed to half the scanned size or closer
  "view_pick", //      quick look: a channel view button
  "full_viewer", //    quick look: "open the full viewer"
  "look", //           any viewer: seconds spent on areas of a slide
]);
// Recorded by the Worker itself:
//   viewer_open      the web viewer (/app/) opened a slide
//   full_res_tile    a full-resolution tile was served (detail: edge,
//                    stored or rendered: from the data centre's cache, R2,
//                    or the tile server), so deep zoom in /app/ shows up too
const WHERE = new Set(["front", "look", "app"]);
const ID = /^[\w.~-]{1,80}$/;
const BOT = /bot|crawl|spider|slurp|preview|headless|lighthouse|curl|wget|python|node-fetch|^node$|^$/i;
// A browser its owner, or a test, asked to leave out (scripts/not-counted.js).
const LEFT_OUT = "x-patina-not-counted";

function device(request) {
  if (request.headers.get("sec-ch-ua-mobile") === "?1") return "phone";
  return /Mobi|Android|iPhone|iPad/.test(request.headers.get("user-agent") ?? "") ? "phone" : "desktop";
}

/** Robots, scripts, and browsers that ask not to be counted. */
const notCounted = ({ headers }) =>
  BOT.test(headers.get("user-agent") ?? "") || headers.has(LEFT_OUT) || headers.get("dnt") === "1" || headers.get("sec-gpc") === "1";

/** Write one event, if the site has the EVENTS binding. Never throws. */
export function record(env, request, event, { project = "", slide = "", where = "", detail = "" } = {}) {
  if (!env.EVENTS || notCounted(request)) return;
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

const MAX_AREAS = 40;
const MAX_BODY = 4096;
const whole = (v, max) => Number.isInteger(v) && v >= 0 && v <= max;
const CHANNELS = /^(\d{1,3}(,\d{1,3}){0,63})?$/;

/** Where somebody looked: `areas` is [[zoom, col, row, seconds, channels]],
 * as public/track.js `areaOf` numbers them. One row each: doubles are 1,
 * zoom, col, row, seconds. */
function recordLooks(env, request, { project, slide, where, areas }) {
  if (!env.EVENTS || !project || !slide || !Array.isArray(areas)) return;
  if (notCounted(request)) return;
  for (const a of areas.slice(0, MAX_AREAS)) {
    if (!Array.isArray(a)) continue;
    const [zoom, col, row, seconds, channels] = a;
    if (!whole(zoom, 12) || !whole(col, 9999) || !whole(row, 9999) || !whole(seconds, 120) || !seconds) continue;
    try {
      env.EVENTS.writeDataPoint({
        indexes: ["look"],
        blobs: ["look", project, slide, where, "", "", clean(channels, CHANNELS)],
        doubles: [1, zoom, col, row, seconds],
      });
    } catch {
      // Counting must never break the site.
    }
  }
}

const clean = (v, re) => (typeof v === "string" && re.test(v) ? v : "");

/** `POST /api/v1/events` from public/track.js: always 204, whatever it holds. */
export async function postEvent(request, env) {
  const done = new Response(null, { status: 204, headers: { "cache-control": "no-store" } });
  const size = Number(request.headers.get("content-length") ?? 0);
  if (size > MAX_BODY) return done;
  let body;
  try {
    const text = await request.text();
    if (text.length > MAX_BODY) return done;
    body = JSON.parse(text);
  } catch {
    return done;
  }
  if (!body || typeof body !== "object" || !EVENTS.has(body.event)) return done;
  const at = {
    project: clean(body.project, ID),
    slide: clean(body.slide, ID),
    where: WHERE.has(body.where) ? body.where : "",
  };
  if (body.event === "look") recordLooks(env, request, { ...at, areas: body.areas });
  else record(env, request, body.event, { ...at, detail: clean(body.detail, /^[a-z]{1,12}$/) });
  return done;
}
