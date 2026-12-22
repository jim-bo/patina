// Counting where people look on slides, on patina.bio alone. The site's
// page carries <meta name="patina:usage" content="/track.js"> (added by
// deploy/cloudflare/scripts/app.sh), the script that counts; a Patina
// server's page has no such line, so there nothing is loaded, counted or
// said.
import { viewer } from "./viewer.svelte.js";

const src = document.querySelector('meta[name="patina:usage"]')?.content;
const SEEN = "patina.usage-notice";

/// Whether this site counts usage, so has privacy and terms pages.
export const countsUsage = !!src;
export const usage = $state({
  /// Show the notice: this browser is counted and hasn't closed it before.
  notice: false,
});

/// Start counting, once the viewer runs; `el` holds everything that moves
/// the view.
export async function startUsage(el) {
  if (!src) return;
  try {
    const t = await import(/* @vite-ignore */ src);
    if (t.asksNotToTrack() || t.optedOut()) return;
    usage.notice = !seen();
    t.trackLooks(read, "app", el);
  } catch (e) {
    console.warn("Patina: usage is not counted", e);
  }
}

function read() {
  const { place, slide } = viewer.page ?? {};
  // Hidden while you browse Home or a project.
  if (!place?.view || !place.slide || !slide || location.hash.indexOf("/slides/") < 0) return null;
  const [x, y, scale] = place.view;
  const channels = (slide.display?.channels ?? []).flatMap((c, i) => (c.visible ? [c.index ?? i] : [])).join(",");
  return { project: place.project, slide: place.slide, x, y, scale, channels };
}

function seen() {
  try {
    return localStorage.getItem(SEEN) === "1";
  } catch {
    return false;
  }
}

export function closeNotice() {
  usage.notice = false;
  try {
    localStorage.setItem(SEEN, "1");
  } catch {
    // It shows again next time.
  }
}
