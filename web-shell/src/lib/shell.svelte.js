// What the viewer's HTML around the canvas shares: the task, which cards
// and sheets are open, and what it has read from the viewer (annotations,
// classes, the cells' summary, the project's slides). Parts read and set
// it directly; every change to the slide itself still goes through a
// registry command, as an agent's would.
import { tick } from "svelte";
import { viewer, run } from "./viewer.svelte.js";
import { publicSite, viewOnly } from "./session.svelte.js";
import { here } from "./here.svelte.js";
import { go, href, onTask, pushTask, route } from "./router.svelte.js";
import { formatColumnName } from "./columns.js";

export const TASKS = [
  ["look", "Look", "eye"],
  ["annotate", "Annotate", "pen"],
  ["cells", "Cells", "cells"],
  ["compare", "Compare", "compare"],
  ["review", "Review", "review"],
];
/// A scan with no slide beside it.
export const scanOnly = () => !!route.scan && !route.slide;
/// The tasks offered here: a view-only site has nothing to annotate or
/// review, and all but Look work on slides only so far. The public site's
/// slides with gene counts are sections of different patients, with nothing
/// to line up: several genes on one of them are compared instead.
export const tasks = () => {
  if (scanOnly()) return TASKS.filter(([id]) => id === "look");
  const alone = publicSite() && viewer.page?.slide?.genes > 0 && viewer.page.mode !== "compare";
  const not = [...(viewOnly() ? ["annotate", "review"] : []), ...(alone ? ["compare"] : [])];
  return TASKS.filter(([id]) => !not.includes(id));
};
export const TITLE = {
  look: "On this slide",
  annotate: "Annotations",
  cells: "Cells",
  compare: "Compare two slides",
  review: "Check annotations and notes",
};
// The viewer mode each task runs in. Annotate is its own mode once the
// viewer knows it; until then it is the slide mode.
const MODE = { look: "slide", annotate: "annotate", cells: "explore", compare: "compare", review: "slide" };

export const TOOLS = [
  { id: "move", name: "Move", key: "M", icon: "move" },
  { id: "rectangle", name: "Rectangle", key: "R", icon: "rect" },
  { id: "ellipse", name: "Ellipse", key: "E", icon: "ellipse" },
  { id: "polygon", name: "Polygon", key: "P", icon: "polygon" },
  { id: "brush", name: "Brush", key: "B", icon: "free" },
  { id: "points", name: "Points", key: ".", icon: "point" },
];

const phoneQuery = matchMedia("(max-width: 720px), (max-width: 960px) and (max-height: 500px)");

export const ui = $state({
  task: "look",
  phone: phoneQuery.matches,
  /// The left card (laptop) is open.
  card: true,
  /// The slides strip (laptop) or menu (phone) is open.
  film: !phoneQuery.matches,
  map: true,
  /// The phone's sheet is open.
  sheet: false,
  /// How tall its bar was dragged, in points (null: as it comes): now, and
  /// as it was let go, which is what the slide makes room for.
  tray: { tall: null, kept: null },
  /// The annotation that stays selected with its details put away, on a phone.
  away: null,
  /// A phone goes through a prediction layer's top tiles: { slide, layer }.
  stepping: null,
  /// What a phone showed before its tray opened over it: { slide, view,
  /// region }.
  before: null,
  /// The note whose pin was pressed, until Review shows it.
  note: null,
  palette: false,
  notice: null,
  /// Errors, newest last. Each stays until it is closed.
  problems: [],
  /// What is on screen, { scan, slide, name }, and the one each problem came up on.
  image: null,
  about: {},
  /// The locked annotations that kept a change from being made, by the
  /// problem that says so.
  locked: {},
  /// The viewer's own messages (`page.messages`) that were closed, by id.
  closed: [],
  /// What the first scroll or drag did, and the other thing it could do.
  hint: null,
  /// Read from the viewer:
  features: [],
  /// The slide `features` were read from.
  featuresOf: null,
  classes: [],
  slides: [],
  summary: null,
  project: null,
  /// Verdicts given in Review this session, by annotation id, until saved
  /// on the annotation.
  verdicts: {},
  /// The annotations that Review brought up on this visit, by id.
  looked: {},
});
phoneQuery.addEventListener("change", (e) => {
  ui.phone = e.matches;
  ui.film = !e.matches;
  ui.sheet = false;
  ui.tray = { tall: null, kept: null };
});

// Keys for effects to depend on. page() is a new object on every change
// (even a pan), so an effect that reads it directly re-runs all the time;
// these change only when what they name changes.
const slideKey = $derived(viewer.page?.place?.slide ?? null);
const modeKey = $derived(viewer.page?.mode ?? null);
const cellsKey = $derived(`${slideKey}|${viewer.page?.slide?.detections ?? 0}|${viewer.page?.slide?.cells_rev ?? 0}`);
const selectionKey = $derived(`${cellsKey}|${viewer.page?.slide?.cells_selected ?? 0}`);
const panesKey = $derived((viewer.page?.panes ?? []).map((p) => p.name ?? "").join("|"));
export const keys = {
  get panes() { return panesKey; },
  get slide() { return slideKey; },
  get mode() { return modeKey; },
  get cells() { return cellsKey; },
  get cellSelection() { return selectionKey; },
};

/// Show an error. It is about the image on screen, or the one it was asked
/// of where the answer came later.
export function say(e, image = ui.image) {
  const text = String(e?.message || e);
  ui.about[text] = image;
  ui.problems = [...ui.problems.filter((p) => p !== text), text];
}
let told = null;
/// Say what could not be saved, as the viewer has it (`page.unsaved`), and
/// take that back once it is saved. What was `lost` with its slide stays
/// until it is closed.
export function sayUnsaved(u) {
  if (told && !told.lost && told.n !== u?.n) ui.problems = ui.problems.filter((p) => p !== told.text);
  // It names what it is about itself.
  if (u && u.n !== told?.n) say(u.text, null);
  told = u;
}
/// What the viewer says, such as how a cell detection ended or what an agent
/// did: the page shows it, because its cards cover the canvas.
export const messages = () => (viewer.page?.messages ?? []).filter((m) => !ui.closed.includes(m.id) && !ui.problems.includes(m.text));
export const closeMessage = (m) => (ui.closed = [...ui.closed.slice(-50), m.id]);
/// Say something that goes by itself.
export function tell(text) {
  ui.notice = text;
  setTimeout(() => ui.notice === text && (ui.notice = null), 5000);
}
/// Run a command; show its error, if any, and resolve to its value (or
/// undefined when it failed).
export const act = (id, args) => {
  const image = ui.image;
  const locked = lockedOnly(id, args);
  return run(id, args).catch((e) => {
    if (locked) ui.locked[String(e?.message || e)] = locked;
    say(e, image);
  });
};
// What a lock keeps from happening.
const KEPT = new Set(["edit.delete", "edit.cut", "objects.set-class", "objects.update", "objects.translate", "objects.move-point", "objects.remove-point", "objects.fill-holes", "objects.simplify"]);
/// The annotations command `id` is about, when all of them are locked.
function lockedOnly(id, args) {
  if (!KEPT.has(id)) return null;
  const ids = args?.ids ?? (args?.id ? [args.id] : (viewer.page?.slide?.selected ?? []));
  const all = ids.map((i) => ui.features.find((f) => f.id === i));
  return all.length && all.every((f) => f && isLocked(f)) ? [...ids] : null;
}
export const closeProblem = (text) => {
  delete ui.locked[text];
  ui.problems = ui.problems.filter((p) => p !== text);
};
/// What was locked is no longer what is chosen, so its message is over.
export function lockedPassed(selected) {
  for (const [text, ids] of Object.entries(ui.locked)) if (!ids.some((id) => selected.includes(id))) closeProblem(text);
}
export async function unlock(text) {
  const ids = ui.locked[text];
  closeProblem(text);
  await act("objects.unlock", { ids });
}
/// The name of the image a problem is about, unless that is on screen.
export function elsewhere(text) {
  const [of, now] = [ui.about[text], ui.image];
  if (!of || (of.scan && of.scan === now?.scan) || (of.slide && of.slide === now?.slide)) return null;
  return of.name;
}

export const slideState = () => viewer.page?.slide;
export const selectedIds = () => new Set(viewer.page?.slide?.selected ?? []);
export const selectedFeature = () => {
  const ids = viewer.page?.slide?.selected ?? [];
  return ids.length === 1 ? ui.features.find((f) => f.id === ids[0]) : null;
};
/// The prediction layer whose top tiles a phone goes through, if it still shows.
export const stepped = () => (ui.phone && ui.stepping && ui.stepping.slide === viewer.page?.place?.slide && viewer.page.slide?.predictions?.find((p) => p.id === ui.stepping.layer && p.visible !== false)) || null;
export const hasCells = () => (viewer.page?.slide?.detections ?? 0) > 0;
/// What the detections on the slide are: a model's tiles are not cells.
export const areTiles = () => hasCells() && !!viewer.page?.slide?.tiles;
/// What to call `n` of them.
export const cellsWord = (n = 2) => (areTiles() ? "tile" : "cell") + (n === 1 ? "" : "s");
export const multichannel = () => (viewer.page?.slide?.display?.channels?.length ?? 0) > 0;

let noAnnotateMode = false;

export async function setTask(id) {
  if (ui.phone && id === ui.task && ui.sheet) {
    ui.sheet = false;
    return;
  }
  // Compare is on for as long as there is a second slide.
  const from = viewer.page?.mode === "compare" ? "compare" : ui.task;
  const openingSheet = ui.phone && !ui.sheet;
  if (from !== id || openingSheet) {
    pushTask(from, id, ui.phone ? ui.sheet : undefined, ui.phone ? true : undefined);
  }
  ui.card = true;
  if (ui.phone) ui.sheet = true;
  await enter(id);
}
/// A note's pin was pressed: `ui.note` is the note for Review to show.
let pressed = 0;
export function openNote({ id, n }) {
  // The same press again, when the page comes back to the slide.
  if (n <= pressed) return;
  pressed = n;
  ui.note = id;
  if (ui.task !== "review" || viewer.page?.mode === "compare" || (ui.phone && !ui.sheet)) setTask("review");
  else ui.card = true;
}
onTask((id, sheet) => {
  if (ui.phone && sheet === false && !ui.sheet && id === ui.task) return false;
  if (ui.phone && typeof sheet === "boolean") ui.sheet = sheet;
  if (tasks().some(([t]) => t === id)) enter(id);
});

async function enter(id) {
  ui.task = id;
  const want = MODE[id];
  const now = viewer.page?.mode;
  if (now === want) return;
  // Compare starts when a second slide is picked, or as it was left.
  if (id === "compare" && !viewer.page?.compare_kept) return;
  // Out of Compare, to the slide that was worked on there.
  const active = now === "compare" && viewer.page.active?.slide;
  const other = active && String(active) !== String(route.slide) ? String(active) : null;
  // Leaving Compare puts the second pane away; Annotate falls back to the
  // slide mode on viewers that don't have it.
  if (want === "annotate" && noAnnotateMode) return void (now !== "slide" && run("view.mode", { mode: "slide" }).catch(() => {}));
  await run("view.mode", { mode: want }).catch(() => {
    if (want === "annotate") noAnnotateMode = true;
    return want === "slide" ? null : run("view.mode", { mode: "slide" }).catch(() => {});
  });
  if (other) {
    go(href.slide(route.project, other));
    tell(`Comparison closed. This is ${ui.slides.find((s) => String(s.id) === other)?.name ?? "the slide you tapped"}.`);
  }
}

/// The colour of a class, as the slide draws it.
export function classColor(name) {
  const c = ui.summary?.colors?.[name ?? ""] ?? ui.classes.find((k) => k.name === name)?.color;
  if (Array.isArray(c)) return `rgb(${c.slice(0, 3).join(",")})`;
  return c ?? "#a8aab2";
}

/// The colour of an annotation of class `name`, as the slide draws it. The
/// cells without a class have a colour of their own.
export const NO_CLASS = "rgb(128,132,142)";
export const annotationColor = (name) => (name ? classColor(name) : NO_CLASS);

export function featureName(f) {
  const c = f.properties?.classification?.name;
  return f.properties?.name || (fromQc(f) && QC_WORDS[c]) || c || shapeName(f);
}
function shapeName(f) {
  const t = f.properties?.patina?.shape ?? f.geometry?.type ?? "";
  return { Polygon: "Polygon", MultiPolygon: "Region", LineString: "Line", Point: "Point", MultiPoint: "Points" }[t] ?? (t || "Annotation");
}
export const isLocked = (f) => f.properties?.isLocked === true;
export const featureClass = (f) => f.properties?.classification?.name ?? null;
/// Slide QC's outlines are a computer's work, so they are listed apart
/// from what people drew or a dataset brought.
const fromQc = (f) => f.properties?.qc === true;
export const drawn = () => ui.features.filter((f) => !fromQc(f));
export const qcOutlines = () => ui.features.filter(fromQc);
/// What slide QC's classes are called on screen, where the class is no help.
export const QC_WORDS = { Ignored: "Too small to measure" };

const sizes = (f) => f.properties?.patina?.measurements ?? f.properties?.patina ?? {};
export const areaUm2 = (f) => sizes(f).area_um2 ?? sizes(f)["area_µm2"];
export const areaText = (um) => (!um ? "" : um >= 1e6 ? `${(um / 1e6).toFixed(2)} mm²` : `${Math.round(um).toLocaleString()} µm²`);
/// A measurement's name as people write it: µm² for the µm^2 of the file,
/// and its compartment only where another has the same name without it, such
/// as the areas of the cell and of its nucleus.
export function columnName(c) {
  return formatColumnName(c, ui.summary?.measurements);
}
/// A box of the PHI check that nobody has judged: it says where to look, and
/// its area is not the ink's.
const isPlaceToCheck = (f) => !!f.properties?.phi && featureClass(f) === "Candidate";
/// A shape's size, as the Mac app gives it: the area of an outline, the
/// length of a line, or how many points.
export function size(f) {
  if (isPlaceToCheck(f)) return "place to check";
  const um = areaUm2(f), m = sizes(f);
  if (m.num_points) return `${m.num_points.toLocaleString()} point${m.num_points === 1 ? "" : "s"}`;
  if (m.length_um) return m.length_um >= 1000 ? `${(m.length_um / 1000).toFixed(2)} mm` : `${m.length_um.toFixed(1)} µm`;
  if (m.length_px) return `${Math.round(m.length_px).toLocaleString()} px`;
  if (um) return areaText(um);
  return m.area_px ? `${Math.round(m.area_px).toLocaleString()} px²` : "";
}
/// Whether an outline runs past the slide's edge. Its area is then that of
/// the part on the slide.
export const pastEdge = (f) => !!sizes(f).past_edge && !isPlaceToCheck(f);

export const pointsIn = (f) => sizes(f).num_points ?? 0;
/// How many points were placed for each class, in the order they were begun,
/// and for `placing`, the class in hand, even before its first.
export function pointCounts(placing) {
  const n = new Map();
  for (const f of drawn()) {
    const points = sizes(f).num_points, name = featureClass(f) ?? "No class";
    if (points) n.set(name, (n.get(name) ?? 0) + points);
  }
  if (placing && !n.has(placing)) n.set(placing, 0);
  return [...n];
}
export const countsText = (placing) => pointCounts(placing).map(([name, n]) => `${name} ${n.toLocaleString()}`).join(" · ");
/// What was drawn, in a few words. Points are counted one by one: a set of
/// them is one annotation only to the computer.
export function drawnText() {
  const points = pointCounts().reduce((a, [, n]) => a + n, 0);
  const other = drawn().filter((f) => !sizes(f).num_points).length;
  if (!points) return `${other}`;
  return `${other ? `${other.toLocaleString()} shape${other === 1 ? "" : "s"}, ` : ""}${points.toLocaleString()} point${points === 1 ? "" : "s"}`;
}

/// A feature's bounds in slide pixels: [left, top, right, bottom].
function bounds(f) {
  const pts = [];
  const walk = (c) => (typeof c[0] === "number" ? pts.push(c) : c.forEach(walk));
  walk(f.geometry?.coordinates ?? []);
  if (!pts.length) return null;
  const least = (i) => pts.reduce((a, p) => Math.min(a, p[i]), Infinity), most = (i) => pts.reduce((a, p) => Math.max(a, p[i]), -Infinity);
  return [least(0), least(1), most(0), most(1)];
}
/// The middle of a feature's bounds, in slide pixels.
export function centre(f) {
  const b = bounds(f);
  return b && [(b[0] + b[2]) / 2, (b[1] + b[3]) / 2];
}
/// The zoom that shows a feature with some of the tissue around it, no
/// closer than the slide's own pixels.
function closeUp(f) {
  const b = bounds(f), [w, h] = clearSize();
  return Math.min(1, 0.5 * Math.min(w / Math.max(1, b[2] - b[0]), h / Math.max(1, b[3] - b[1])));
}

/// Bring slide position `center` to the middle of the part of the canvas that
/// no card or sheet covers, at `zoom` (points per slide pixel; as it is, when
/// not given).
export function bring(center, zoom = viewer.page?.place?.view?.[2]) {
  // With a scan beside the slide the cards lie over the scan too.
  const p = viewer.page?.parts?.series || !zoom ? {} : here.cover;
  const [x, y] = center, { left = 0, right = 0, top = 0, bottom = 0 } = p;
  return act("view.set", { center: [x + (right - left) / 2 / (zoom || 1), y + (bottom - top) / 2 / (zoom || 1)], ...(zoom && { zoom }) });
}
/// How wide and high that part is, in points.
export function clearSize() {
  const [x0, y0, x1, y1] = viewer.page?.parts?.slide ?? [0, 0, 390, 400], { left, right, top, bottom } = here.cover;
  return [Math.max(100, x1 - x0 - left - right), Math.max(100, y1 - y0 - top - bottom)];
}
/// A mark that takes up less of the view than this is too small to judge.
const SMALL = 0.2;
/// Whether all of a feature is on screen, clear of the cards.
function inSight(f, zoom) {
  const b = bounds(f), [w, h] = clearSize(), view = viewer.page?.place?.view;
  if (!view) return false;
  const { left = 0, right = 0, top = 0, bottom = 0 } = here.cover;
  return [[view[0] - (right - left) / 2 / zoom, w / zoom, b[0], b[2]], [view[1] - (bottom - top) / 2 / zoom, h / zoom, b[1], b[3]]].every(([mid, size, from, to]) => from >= mid - size / 2 && to <= mid + size / 2);
}
/// Select an annotation and show it: closer when it is too small to judge,
/// from further away when it doesn't fit, or always as near as that with `close`. One that can be seen well is left where it is.
export async function pick(f, { add = false, go = true, close = false } = {}) {
  ui.away = null;
  await act("objects.select", { ids: [f.id], toggle: add });
  const c = centre(f);
  if (!c || !go || add) return;
  // Its card opens once the page hears of it, and covers more of the slide.
  for (let k = 0; k < 40 && !selectedIds().has(f.id); k++) await new Promise((r) => setTimeout(r, 25));
  await tick();
  const zoom = viewer.page?.place?.view?.[2], near = closeUp(f);
  if (!close && zoom) {
    const b = bounds(f), [w, h] = clearSize();
    const share = Math.max((b[2] - b[0]) / w, (b[3] - b[1]) / h) * zoom;
    if (!(share < SMALL && near > zoom) && share <= 1) return inSight(f, zoom) ? undefined : void (await bring(c));
  }
  await bring(c, near);
}

// For tests and the console: the shell's state, read-only by convention.
window.patinaShell = ui;
