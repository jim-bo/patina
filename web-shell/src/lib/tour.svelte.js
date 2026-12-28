// The guided demos a visitor clicks through (docs/guided-demos.md, "In the
// browser"): guides/*.toml, as deploy/cloudflare/scripts/guides.py puts them
// on the site. A demo's slides are a project of its own, `guide.<demo>`, so
// opening one of them starts the demo. The card and the ring are in
// parts/Tour.svelte; here is where the person is, whether the step is done,
// and doing it for them.
//
// Steps that need computing use a result made in the Mac app beforehand
// (`registration.use`). Nothing is saved.
import { route, href, readdress } from "./router.svelte.js";
import { viewer, run } from "./viewer.svelte.js";
import { ui, say } from "./shell.svelte.js";
import { publicSite } from "./session.svelte.js";

const FILES = "/guides/tours/";
/// How often the step is looked at, and how long a finished one with nothing
/// to look at stays up, in milliseconds.
const LOOK = 250, MOVE_ON = 900;

export const tour = $state({
  /// The demo, or null.
  guide: null,
  step: 0,
  /// waiting | done | wrong
  phase: "waiting",
  folded: false,
  /// The guide is doing the step.
  busy: false,
  /// It could not, so the person may go on without.
  stuck: false,
  /// Where the step's place on the slide is on the canvas, or null.
  spot: null,
});

export const guideOf = (project) => project?.match(/^guide\.([a-z0-9-]+)$/)?.[1] ?? null;
export const isGuide = (project) => !!guideOf(project);

const read = {};
/// A file of the demos'; null where the site has none.
function file(name) {
  read[name] ??= fetch(FILES + name)
    .then((r) => (r.ok && (r.headers.get("content-type") ?? "").includes("json") ? r.json() : null))
    .catch(() => null)
    .then((v) => v ?? ((read[name] = undefined), null));
  return read[name];
}

/// The demos that can be clicked through here: `{ id, title, area, about, minutes }`.
export const tours = $state({ list: [] });
export async function loadTours() {
  if (!publicSite() || tours.list.length) return;
  // Set only when there are some: a card that shows them asks again on each change.
  const list = await file("index.json");
  if (list?.length) tours.list = list;
}

/// Go to a demo's first slide, in place of the link that asked for it.
export async function openTour(id) {
  const g = await file(`${id}.json`);
  if (!g) return false;
  readdress(href.slide(g.project, g.slides.find((s) => s.name === g.open).image));
  return true;
}

/// The step as it is for this window: what a phone does otherwise is in `phone`.
export const step = () => {
  const s = tour.guide?.steps[tour.step];
  return s && ui.phone && s.phone ? { ...s, ...s.phone } : s;
};
export const acts = (s) => !!(s?.click || s?.on_slide);
export const last = () => tour.step + 1 === tour.guide.steps.length;
/// The step waits for the person to say so.
export const reads = (s) => !s?.done;

let before = null, doneAt = 0, film = null, timer = null, looking = false;

function go(n) {
  tour.step = n;
  tour.phase = "waiting";
  tour.stuck = false;
  tour.spot = null;
  before = null;
  // The slides need the phone's room when there is nothing to press.
  const s = step();
  if (ui.phone && !s.click) ui.sheet = false;
}

export const next = () => (last() ? null : go(tour.step + 1));

/// Start the demo of the open project, from its first step.
export async function begin(project) {
  const g = await file(`${guideOf(project)}.json`);
  if (!g || route.project !== project) return;
  film ??= ui.film;
  ui.film = false;
  tour.guide = g;
  tour.folded = false;
  tour.busy = false;
  go(0);
  clearInterval(timer);
  timer = setInterval(look, LOOK);
}

export async function again() {
  tour.busy = true;
  await run("compare.overlay", { remove: true }).catch(() => {});
  await run("compare.lens-off").catch(() => {});
  await run("compare.link", { mode: "off" }).catch(() => {});
  await run("compare.layout", { rows: 1, cols: 1 }).catch(() => {});
  for (const r of (await run("registration.list").catch(() => [])) ?? []) await run("registration.delete", { registration: r.id }).catch(() => {});
  await run("view.fit").catch(() => {});
  ui.task = "look";
  ui.card = true;
  ui.sheet = false;
  await begin(route.project);
}

export function end() {
  clearInterval(timer);
  timer = null;
  tour.guide = null;
  tour.spot = null;
  if (film !== null) ui.film = film;
  film = null;
}

/// What the conditions look at: the names are those of the Mac app's `state`.
const state = async () => ({ mode: viewer.page?.mode, task: ui.task, compare: await run("compare.state").catch(() => ({})) });
const at = (v, path) => path.split(".").reduce((o, k) => o?.[k], v) ?? null;
const same = (a, b) => JSON.stringify(a) === JSON.stringify(b);

/// Whether one condition holds, as `holds` in crates/patina-app/src/guide.rs.
export function holds(want, now, was) {
  if (typeof want !== "object") return want === now;
  return Object.entries(want).every(([k, w]) => ({
    any: () => w === (now !== null),
    changed: () => w === !same(now, was),
    min: () => typeof now === "number" && now >= w,
    max: () => typeof now === "number" && now <= w,
    count: () => Array.isArray(now) && now.length === w,
  })[k]?.() ?? false);
}
const all = (want, now, was) => Object.entries(want ?? {}).every(([p, w]) => holds(w, at(now, p), at(was, p)));

/// Where a place on pane `k` (a fraction of its slide) is on the canvas.
function spotOf(s, now) {
  const { pane = 0, at: [x, y] } = s.on_slide;
  const p = now.compare.panes?.[pane];
  const size = tour.guide.slides.find((i) => i.image === String(p?.slide))?.size;
  if (!p?.rect || !p.center || !size) return null;
  const [l, t, w, h] = p.rect;
  const [sx, sy] = [l + w / 2 + (x * size[0] - p.center[0]) * p.zoom, t + h / 2 + (y * size[1] - p.center[1]) * p.zoom];
  return sx > l && sx < l + w && sy > t && sy < t + h ? [sx, sy] : null;
}

async function look() {
  if (looking || !tour.guide || viewer.status !== "ready") return;
  looking = true;
  try {
    const s = step(), n = tour.step;
    const now = await state();
    if (!tour.guide || n !== tour.step) return;
    before ??= now;
    tour.spot = s.on_slide && tour.phase === "waiting" ? spotOf(s, now) : null;
    if (tour.phase === "waiting" && s.done && all(s.done, now, before)) {
      tour.phase = all(s.expect, now, before) ? "done" : "wrong";
      doneAt = Date.now();
      if (ui.phone && s.see) ui.sheet = false;
    }
    if (tour.phase === "done" && !s.see && !tour.busy && Date.now() - doneAt > MOVE_ON) next();
  } finally {
    looking = false;
  }
}

/// The prepared registration of the two slides on screen, if the demo has it.
export const prepared = (a, b) => {
  const name = (id) => tour.guide?.slides.find((s) => s.image === String(id))?.name;
  const [x, y] = [name(a), name(b)];
  return (x && y && tour.guide.registrations?.find((r) => [r.fixed, r.moving].includes(x) && [r.fixed, r.moving].includes(y))) || null;
};

/// The control called `name`, as a screen reader would read it.
function control(name) {
  const root = document.querySelector(".vw");
  const text = (e) => (e?.textContent ?? "").replace(/\s+/g, " ").trim();
  for (const e of root?.querySelectorAll("button, a, select, input") ?? []) {
    if (e.closest(".tour") || !e.getClientRects().length) continue;
    const label = e.labels?.[0];
    const said = e.getAttribute("aria-label") ?? (label ? [...label.childNodes].filter((c) => c !== e && !c.contains?.(e)).map(text).join(" ").trim() : text(e));
    if (said === name) return e;
  }
  return null;
}

/// What to press now: the last of the step's controls that is on screen, or
/// the way to the card that holds it, when that is folded or shut.
export function target() {
  const s = step();
  if (!s?.click || tour.phase !== "waiting") return null;
  for (const name of [...s.click].reverse()) {
    const e = control(name);
    if (e) return e;
  }
  return control("Compare two slides") ?? control("Compare");
}

const pause = (ms) => new Promise((r) => setTimeout(r, ms));

/// Do the step for the person.
export async function doIt() {
  const s = step(), n = tour.step;
  tour.busy = true;
  try {
    if (s.on_slide) {
      const { pane = 0, at: [x, y] } = s.on_slide;
      const now = (await state()).compare.panes[pane];
      const size = tour.guide.slides.find((i) => i.image === String(now.slide)).size;
      const to = [x * size[0], y * size[1]], [cx, cy] = now.center;
      for (let i = 1; i <= 12; i++) {
        const f = i / 12;
        await run("compare.view", { pane, center_px: [cx + (to[0] - cx) * f, cy + (to[1] - cy) * f], zoom: now.zoom * 3 ** f });
        await pause(40);
      }
    } else {
      // Twice, when the first press only brings the control on screen.
      for (let i = 0; i < 4 && tour.phase === "waiting" && tour.step === n; i++) {
        const e = target();
        if (e) {
          e.scrollIntoView({ block: ui.phone ? "center" : "nearest" });
          await pause(350);
          if (e.tagName === "SELECT") {
            e.value = [...e.options].find((o) => o.text === s.pick)?.value ?? e.value;
            e.dispatchEvent(new Event("change", { bubbles: true }));
          } else e.click();
        }
        for (let w = 0; w < 24 && tour.phase === "waiting" && tour.step === n; w++) {
          await pause(150);
          if (w > 3 && target() !== e) break;
        }
      }
    }
    for (let w = 0; w < 20 && tour.phase === "waiting" && tour.step === n; w++) await pause(150);
    tour.stuck = tour.phase === "waiting" && tour.step === n;
  } catch (e) {
    say(e);
    tour.stuck = true;
  } finally {
    tour.busy = false;
  }
}
