// What scrolling, dragging and swiping do over a scan and over a slide.
// Each starts with what its readers are used to: over a scan scrolling
// moves through slices and dragging sets the contrast, over a slide
// scrolling zooms. People can switch either, here and in the hint shown the
// first time they scroll or drag; the browser remembers both.
import { viewer, run } from "./viewer.svelte.js";
import { ui } from "./shell.svelte.js";

export const CHOICES = {
  scan: { scroll: ["slices", "zoom"], drag: ["contrast", "move"], swipe: ["slices", "move", "contrast"] },
  slide: { scroll: ["zoom", "move"] },
};
export const WORD = { slices: "Slices", zoom: "Zoom", move: "Move", contrast: "Window" };
export const NAME = { scroll: "Scroll", drag: "Drag", swipe: "Swipe" };
const DOING = { scroll: "Scrolling", drag: "Dragging", swipe: "Swiping" };
const SAYS = { slices: "moves through the slices", zoom: "zooms", move: "moves the picture", contrast: "changes the window width and level" };

const KEY = "patina.gestures";
const read = () => {
  try {
    return JSON.parse(localStorage.getItem(KEY)) ?? {};
  } catch {
    return {};
  }
};
const kept = read();
const save = () => {
  try {
    localStorage.setItem(KEY, JSON.stringify(kept));
  } catch {} // private windows: for this page only
};

/// What `gesture` does over `kind` now, as the viewer says.
export const does = (kind, gesture) =>
  kind === "scan"
    ? (viewer.page?.series?.gestures?.[gesture] ?? CHOICES.scan[gesture][0])
    : viewer.page?.slide?.scroll === "move" ? "move" : "zoom";

const send = (kind, gesture, what) =>
  kind === "scan" ? run("series.gestures", { [gesture]: what }) : run("view.scroll", { does: what });

export function choose(kind, gesture, what) {
  kept[`${kind} ${gesture}`] = what;
  seen(kind, gesture);
  ui.hint = null;
  return send(kind, gesture, what);
}

/// Bring back what this browser chose before; once, when the viewer is up.
export async function restore() {
  for (const kind of ["scan", "slide"]) {
    for (const [gesture, all] of Object.entries(CHOICES[kind])) {
      const what = kept[`${kind} ${gesture}`];
      if (all.includes(what)) await send(kind, gesture, what).catch(() => {});
    }
  }
}

/// Close the hint. Whoever closes one has got the idea, so the others stay
/// away too; the switches by the zoom buttons are still there.
export function dismiss() {
  for (const [kind, all] of Object.entries(CHOICES)) for (const gesture of Object.keys(all)) seen(kind, gesture);
  clearTimeout(timer);
  ui.hint = null;
}

function seen(kind, gesture) {
  kept.hinted = [...new Set([...(kept.hinted ?? []), `${kind} ${gesture}`])];
  save();
}

let timer;
/// Someone scrolled, dragged or swiped over `kind`: the first time, say
/// what it did and offer the other.
export function noticed(kind, gesture) {
  if (!CHOICES[kind][gesture] || kept.hinted?.includes(`${kind} ${gesture}`)) return;
  seen(kind, gesture);
  const now = does(kind, gesture);
  ui.hint = { kind, gesture, text: `${DOING[gesture]} ${SAYS[now]} on a ${kind}.`, other: CHOICES[kind][gesture].find((x) => x !== now) };
  clearTimeout(timer);
  timer = setTimeout(() => (ui.hint = null), 8000);
}
