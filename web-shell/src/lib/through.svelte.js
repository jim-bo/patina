// From a scan into a slide and back by zooming. A person puts the slide's box
// on the scan (findings.svelte.js); once the box fills the view, the slide
// opens, fitted. Zoomed out well past fitted, the slide gives way to the scan
// again, with the box in the middle. The box is a person's judgement: nothing
// here lines one image up with the other.
import { route, go, href } from "./router.svelte.js";
import { flip } from "./flip.svelte.js";
import { viewer, run } from "./viewer.svelte.js";
import { say, tell } from "./shell.svelte.js";
import { markOf, placeOf, PLACE_FILL } from "./findings.svelte.js";

/// Below this share of the fitted zoom, the slide has been zoomed out of.
const OUT = 0.6;
/// Scrolling that pauses this long, in ms, is a new scroll.
const PAUSE = 300;

/// The way in: { project, scan, slide, mark (its id), fitted }.
let way = $state(null);

/// The slide opened through its box and is still on screen.
export const inside = () => !!way && route.slide === way.slide && !route.scan;

/// The box `mark` fills the scan's view: open its slide.
export function enter(mark) {
  const m = markOf(mark);
  const slide = m && placeOf(m);
  if (!slide) return;
  way = { project: route.project, scan: route.scan, slide: slide.key, mark, fitted: false };
  hold();
  go(href.slide(route.project, slide.id));
}

/// The slide is up: show all of it, and set the scan back underneath so that
/// coming back to it, by any way, does not open the slide again.
export async function entered() {
  const w = way;
  if (!w || w.fitted || route.slide !== w.slide) return;
  try {
    await run("view.fit");
    await run("series.show-mark", { id: w.mark, fill: PLACE_FILL });
  } catch (e) {
    say(e);
  }
  if (way !== w) return;
  way = { ...w, fitted: true };
  tell(`${flip.slide?.label ?? "The"} slide, opened from its box, which was placed by hand. Zoom out to go back to the scan.`);
}

/// Going back once the slide's `zoom` is well under the one that fits
/// `size` in the uncovered `room`.
export function zoomed(zoom, size, room) {
  if (!way?.fitted || route.slide !== way.slide || route.scan || viewer.page?.mode === "compare") return;
  const fit = Math.min(room[0] / size[0], room[1] / size[1]);
  if (!(zoom < OUT * fit)) return;
  const w = way;
  way = null;
  hold();
  go(href.scan(w.project, w.scan));
}

/// Somewhere else than the slide: the way in is forgotten.
export function left() {
  if (way?.fitted && !inside()) way = null;
}

// The scroll or pinch that crossed over is not meant for the image it lands
// on: there it would go on through slices. It is let go of first.
let held = false, last = 0, fingers = 0;
function hold() {
  held = true;
  last = performance.now();
}
/// Whether a wheel turn or a finger's move still belongs to the crossing.
export function crossing(e) {
  const now = performance.now();
  if (held && !fingers && now - last > PAUSE) held = false;
  if (held) {
    last = now;
    e.stopPropagation();
    // A touch's own defaults are off already (touch-action).
    if (e.type === "wheel") e.preventDefault();
  }
  return held;
}
/// Fingers came down or lifted. A crossing they made ends with the last of
/// them, and a first finger is always a new gesture.
export function touches(e) {
  fingers = e.touches.length;
  if (!fingers || (e.type === "touchstart" && fingers === e.changedTouches.length)) held = false;
}
