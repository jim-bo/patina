// Usage counts for this site: which slides people open, how, and which
// parts of them they look at (src/usage.js in the Worker says what is kept;
// /privacy/ tells visitors). No cookies and no visitor id; nothing is sent
// when the browser asks not to be tracked, is driven by a program, or was
// told on /privacy/ to stop, a choice kept only in the browser
// (scripts/not-counted.js stops the site's other counts by it).

const CHOICE = "patina.usage";

/** Whether the browser itself asks not to be tracked. */
export const asksNotToTrack = () =>
  navigator.globalPrivacyControl === true || navigator.doNotTrack === "1" || window.doNotTrack === "1";

/** Whether this browser was told on /privacy/ to stop counting. */
export function optedOut() {
  try {
    return localStorage.getItem(CHOICE) === "off";
  } catch {
    return false;
  }
}

/** Stop counting in this browser, or count again. Throws if the browser
 * keeps nothing for this site, so the page can say it did not work. */
export function setOptedOut(off) {
  if (off) localStorage.setItem(CHOICE, "off");
  else localStorage.removeItem(CHOICE);
}

// Asked each time, so a choice made in another tab counts at once.
const off = () => asksNotToTrack() || optedOut() || navigator.webdriver === true || !navigator.sendBeacon;
const sent = new Set();

/** Count `event` (one of src/usage.js EVENTS) with project, slide, where, detail. */
export function track(event, data = {}) {
  if (off()) return;
  try {
    const body = JSON.stringify({ event, ...data });
    navigator.sendBeacon("/api/v1/events", new Blob([body], { type: "application/json" }));
  } catch {
    // Counting must never get in the way.
  }
}

/** As `track`, at most once per page for the same event and key. */
export function trackOnce(event, key, data = {}) {
  const k = `${event}\n${key}`;
  if (sent.has(k)) return;
  sent.add(k);
  track(event, data);
}

// ---- where people look ----

const AREA_PX = 512;
const MAX_ZOOM_OUT = 12;
const IDLE_MS = 30_000;
const SEND_MS = 60_000;
/** Areas in one event; the Worker takes no more (src/usage.js). */
export const MAX_AREAS = 40;

/** The area a view is centred on, as [zoom, col, row]. `zoom` is how far
 * out it is in halvings of the scanned size (0 is full resolution), and an
 * area is 512 by 512 pixels at that zoom, the size of a tile: so col, row
 * cover 512 * 2^zoom slide pixels each. `scale` is device pixels per slide
 * pixel. */
export function areaOf(x, y, scale) {
  const zoom = Math.min(MAX_ZOOM_OUT, Math.max(0, Math.floor(Math.log2(1 / scale) + 1e-6)));
  const size = AREA_PX * 2 ** zoom;
  return [zoom, Math.floor(x / size), Math.floor(y / size)];
}

/** Adds up seconds per area for the slide on screen. Knows nothing of the
 * browser: `tick` is called once a second. Kept in memory only, and handed
 * to `send` as totals sorted by area, so the order someone moved in is
 * never sent. */
export class LookTally {
  constructor(send) {
    this.send = send;
    this.reset(null);
  }

  reset(slide) {
    this.slide = slide;
    this.areas = new Map();
    this.last = null; // the view a second ago
    this.moved = false; // the visitor has moved this slide's view
    this.sentAt = null;
  }

  /** `v`: {project, slide, x, y, scale, channels} or null. When the
   * visitor last did anything (ms), and last did something that can move
   * the view (`acted`: not just moving the mouse). */
  tick(v, now, touched, acted) {
    const id = v ? `${v.project}\n${v.slide}` : null;
    if (id !== this.slide) {
      this.flush();
      this.reset(id);
      this.openedAt = now;
    }
    if (!v || !(v.scale > 0) || !(v.x >= 0) || !(v.y >= 0)) return;
    this.sentAt ??= now;
    const view = `${v.x},${v.y},${v.scale}`;
    const rested = view === this.last;
    // The opening view is the same for everyone and says nothing about
    // where people look: count from the visitor's first move.
    if (!rested && this.last !== null && acted > this.openedAt && now - acted < 3000) this.moved = true;
    this.last = view;
    if (rested && this.moved && now - touched < IDLE_MS) {
      const key = [...areaOf(v.x, v.y, v.scale), v.channels ?? ""].join("|");
      this.areas.set(key, (this.areas.get(key) ?? 0) + 1);
      this.ids = { project: v.project, slide: v.slide };
    }
    if (this.areas.size >= MAX_AREAS || now - this.sentAt >= SEND_MS) {
      this.flush();
      this.sentAt = now;
    }
  }

  flush() {
    if (!this.areas.size) return;
    const areas = [...this.areas].sort(([a], [b]) => (a < b ? -1 : 1)).map(([key, seconds]) => {
      const [zoom, col, row, channels] = key.split("|");
      return [Number(zoom), Number(col), Number(row), seconds, channels];
    });
    this.areas = new Map();
    this.send({ ...this.ids, areas });
  }
}

/** Count where people look on the page's slide. `read()` returns the view
 * now ({project, slide, x, y, scale in CSS pixels, channels}) or null, and
 * `el` is what the visitor moves the view with. */
export function trackLooks(read, where, el) {
  if (off()) return;
  const tally = new LookTally((data) => track("look", { ...data, where }));
  let touched = -Infinity;
  let acted = -Infinity;
  const touch = (e) => {
    touched = Date.now();
    if (e.type !== "pointermove" || e.buttons) acted = touched;
  };
  for (const e of ["pointerdown", "pointermove", "wheel", "keydown"]) el.addEventListener(e, touch, { passive: true, capture: true });
  setInterval(() => {
    if (document.visibilityState !== "visible") return;
    try {
      const v = read();
      tally.tick(v && { ...v, scale: v.scale * (window.devicePixelRatio || 1) }, Date.now(), touched, acted);
    } catch {
      // Counting must never get in the way.
    }
  }, 1000);
  const flush = () => document.visibilityState === "hidden" && tally.flush();
  document.addEventListener("visibilitychange", flush);
  addEventListener("pagehide", () => tally.flush());
}
