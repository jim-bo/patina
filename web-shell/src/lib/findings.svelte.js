// Findings: something seen in a patient, with a mark on each image that
// shows it. One entry stands for the outline on the CT and the one on the
// H&E slide; picking it, or either outline, picks it everywhere.
//
// The server keeps them (/projects/P/findings). An outline on a slide is an
// ordinary annotation the finding points at; one on a scan is drawn here
// and kept with the finding. A finding belongs to the patient whose images
// its marks are on. It says nothing of where one image lies on another.
//
// An outline on a scan may be the place a slide was cut from, as a person
// judged it: a box as large as the slide's scanned area. Zooming into it
// opens the slide (through.svelte.js).
import { api } from "./api.js";
import { measured, named } from "./measure.js";
import { route, go, href } from "./router.svelte.js";
import { images, nameOf } from "./images.svelte.js";
import { flip, inExam, keepLevel, levelNow } from "./flip.svelte.js";
import { viewer, run } from "./viewer.svelte.js";
import { ui, act, say, tell, size } from "./shell.svelte.js";
import { outlives } from "./typed.js";

export const SHAPES = [
  // On a scan (series.draw) and on a slide (tools.*).
  { id: "ellipse", name: "Ellipse", icon: "ellipse", slide: "tools.ellipse" },
  { id: "rectangle", name: "Box", icon: "rect", slide: "tools.rectangle" },
  { id: "freehand", name: "Freehand", icon: "free", slide: "tools.polygon" },
  { id: "line", name: "Ruler", icon: "ruler", slide: "tools.line" },
];
const COLORS = ["#ffb224", "#7cc7ff", "#ff8fab", "#b9e769", "#c8a2ff", "#ff9f6b"];

export const findings = $state({
  /// The project they are of.
  project: null,
  list: [],
  canAdd: false,
  /// May have a finding looked for on the patient's other CTs (carry.svelte.js).
  canCarry: false,
  /// Id of the finding picked.
  picked: null,
  shape: "ellipse",
  /// Being drawn: { on: "scan" | "slide", id (of the finding, or null for
  /// a new one), before (the slide's annotations until then), place (the
  /// slide whose box it is) }.
  drawing: null,
});

const path = (p, id) => `/projects/${encodeURIComponent(p)}/findings${id ? `/${encodeURIComponent(id)}` : ""}`;

let asked = 0;
export async function loadFindings(project) {
  const mine = ++asked;
  if (findings.project !== project) Object.assign(findings, { project, list: [], canAdd: false, canCarry: false, picked: null, drawing: null });
  // A server from before findings has none.
  const r = await api(path(project)).catch((e) => void (e.status !== 404 && say(e)));
  if (mine !== asked) return;
  findings.list = r?.findings ?? [];
  findings.canAdd = r?.can_add ?? false;
  findings.canCarry = r?.can_carry ?? false;
}

/// The image of this patient a mark is on.
export const imageOf = (m) =>
  m.on === "scan" ? flip.patient?.scans.find((s) => s.key === m.scan) : flip.patient?.slides.find((s) => s.key === m.slide);

const mineNow = $derived(findings.project === route.project ? findings.list.filter((f) => f.marks.some(imageOf)) : []);
const pickedNow = $derived(mineNow.find((f) => f.id === findings.picked) ?? null);
/// This patient's findings.
export const mine = {
  get list() { return mineNow; },
  get picked() { return pickedNow; },
  /// A patient with a scan: findings tie its images together.
  get here() { return !!flip.patient?.scans.length && (mineNow.length > 0 || findings.canAdd); },
};
/// The finding a slide's annotation is a mark of.
export const findingOf = (annotation) => mineNow.find((f) => f.marks.some((m) => m.on === "slide" && m.slide === route.slide && m.annotation === annotation)) ?? null;

/// An outline on the open slide that is no longer there.
export const gone = (m) => m.on === "slide" && m.slide === route.slide && annotationsRead() && !ui.features.some((f) => f.id === m.annotation);
const annotationsRead = () => ui.featuresOf === route.slide;

/// A mark's size: on a scan, a box's width × height, any other outline's
/// longest diameter, a line's length;
/// a slide's outline as the slide measures it, while that slide is open.
export function sizeOf(m) {
  if (m.on === "slide") {
    const f = m.slide === route.slide && ui.features.find((x) => x.id === m.annotation);
    return f ? size(f) : "";
  }
  return m.spacing ? measured(m).text : "";
}
/// The same, saying what was measured on a scan.
export const sizeSaid = (m) => (m.on === "slide" ? sizeOf(m) : m.spacing ? named(m) : "");
/// The open scan gives no pixel size, so nothing on it has a size.
export const unmeasured = () => !!route.scan && viewer.page?.series?.pixel_size === false;

/// Which scan a mark is on, where it could be taken for another: the patient
/// has several of that kind, or its study holds several series. Its size is
/// of that scan alone.
export function scanOf(m) {
  const image = m.on === "scan" && imageOf(m);
  if (!image) return "";
  const open = route.scan === m.scan ? viewer.page?.series : null;
  const at = open?.uids?.indexOf(m.series) ?? -1;
  if (flip.patient.scans.filter((s) => s.label === image.label).length < 2 && !(open?.uids?.length > 1)) return "";
  if (at >= 0 && at === open.current) return "this scan";
  // Only an open study says what its series are called.
  if (open && open.uids?.length > 1) return at >= 0 ? open.series[at] : "another series";
  return nameOf(image);
}

/// A place a program proposed on a scan, until a person has looked at it.
export const unchecked = (m) => !!m.carried && !m.carried.checked;
const nameOn = (f, m) => (unchecked(m) ? `${f.name}? (software)` : m.closed ? f.name : `${f.name} ${sizeOf(m)}`.trim());

const markId = (f, i) => `${f.id}/${i}`;
/// The mark series.marks was given as `id`.
export function markOf(id) {
  const [of, i] = id.split("/");
  return mineNow.find((f) => f.id === of)?.marks[i] ?? null;
}
/// The slide whose place an outline on a scan is, if it is one's.
export const placeOf = (m) => (m.on === "scan" && m.slide && flip.patient?.slides.find((s) => s.key === m.slide)) || null;
/// The patient's slides with no place on the open scan yet.
export const unplaced = () => {
  const placed = new Set(mineNow.flatMap((f) => f.marks).filter((m) => m.on === "scan" && m.scan === route.scan && m.slide).map((m) => m.slide));
  return (flip.patient?.slides ?? []).filter((s) => !placed.has(s.key));
};
/// How much of the view a slide's box takes up when shown: small enough to
/// see where it is.
export const PLACE_FILL = 0.35;
/// The open scan's marks, as series.marks takes them.
export const onScan = () =>
  mineNow.flatMap((f) =>
    f.marks.flatMap((m, i) =>
      m.on === "scan" && m.scan === route.scan
        ? [{ id: markId(f, i), series: m.series, instance: m.instance, points: m.points, closed: m.closed, name: nameOn(f, m), color: f.color, dashed: unchecked(m), selected: f.id === findings.picked, opens: !!placeOf(m) }]
        : [],
    ),
  );

/// Pick a finding (or none), and its outline on the slide on screen.
export function pick(id) {
  const outline = () => pickedNow?.marks.find((x) => x.on === "slide" && x.slide === route.slide);
  const now = viewer.page?.slide?.selected ?? [];
  const before = outline();
  findings.picked = id;
  if (!id && before && now.includes(before.annotation)) return act("objects.select", { ids: [] });
  const m = outline();
  if (m && !now.includes(m.annotation) && !gone(m)) act("objects.select", { ids: [m.annotation] });
}

/// Open a finding from the list, and go to its outline on each image that is
/// on screen, so that the finding open is the one shown.
export async function openFinding(f) {
  pick(f.id);
  const series = viewer.page?.series;
  const here = (m) => !gone(m) && (m.on === "scan" ? m.scan === route.scan : m.slide === route.slide);
  for (const on of ["scan", "slide"]) {
    const marks = f.marks.filter((m) => m.on === on && here(m));
    const m = marks.find((x) => on === "slide" || x.series === series?.uids?.[series.current]) ?? marks[0];
    if (!m) continue;
    heading = { id: f.id, i: f.marks.indexOf(m) };
    await arrive();
  }
}

/// Go to one of a finding's marks, opening its image if need be.
let heading = null;
export function goTo(f, i) {
  const m = f.marks[i];
  const image = imageOf(m);
  if (!image) return;
  if (gone(m)) return say("That outline was deleted from the slide.");
  findings.picked = f.id;
  if (ui.phone) ui.sheet = false;
  heading = { id: f.id, i };
  const there = m.on === "scan" ? route.scan === m.scan : route.slide === m.slide;
  if (there) return arrive();
  if (route.slide && route.scan) return go(m.on === "scan" ? href.beside(route.project, route.slide, m.scan) : href.beside(route.project, m.slide, route.scan));
  go(m.on === "scan" ? href.scan(route.project, m.scan) : href.slide(route.project, m.slide));
}

/// Once the image is up (and its marks are on it): go to the mark.
export async function arrive() {
  const at = heading;
  const m = at && findings.list.find((f) => f.id === at.id)?.marks[at.i];
  if (!m) return;
  if (m.on === "scan") {
    if (route.scan !== m.scan) return;
    heading = null;
    await run("series.marks", { marks: onScan() });
    return act("series.show-mark", { id: `${at.id}/${at.i}`, ...(placeOf(m) ? { fill: PLACE_FILL } : {}) });
  }
  if (route.slide !== m.slide || !annotationsRead()) return;
  heading = null;
  const f = ui.features.find((x) => x.id === m.annotation);
  if (!f) return say("That outline was deleted from the slide.");
  await act("objects.select", { ids: [f.id] });
  await act("view.set", frame(f));
}

/// Where the slide's view goes to show an annotation with room around it.
function frame(f) {
  const xs = [], ys = [];
  const walk = (c) => (typeof c[0] === "number" ? (xs.push(c[0]), ys.push(c[1])) : c.forEach(walk));
  walk(f.geometry.coordinates);
  const lo = [xs, ys].map((v) => v.reduce((a, b) => Math.min(a, b))), hi = [xs, ys].map((v) => v.reduce((a, b) => Math.max(a, b)));
  const p = viewer.page?.parts?.slide ?? [0, 0, 800, 600];
  const zoom = 0.45 * Math.min((p[2] - p[0]) / Math.max(1, hi[0] - lo[0]), (p[3] - p[1]) / Math.max(1, hi[1] - lo[1]));
  return { center: [(lo[0] + hi[0]) / 2, (lo[1] + hi[1]) / 2], zoom: Math.min(1, zoom) };
}

/// Let the person draw one outline on the open scan or slide: of finding
/// `id`, or of a new one. `instead`: the mark it takes the place of.
export async function draw(on, id = null, instead = null) {
  await stop();
  const shape = SHAPES.find((s) => s.id === findings.shape);
  if (ui.phone) ui.sheet = false;
  try {
    if (on === "scan") await run("series.draw", { shape: shape.id });
    else await run(shape.slide);
    findings.drawing = { on, id, instead, before: on === "slide" ? ui.features.map((f) => f.id) : null, drawn: viewer.page?.series?.marks?.drawn?.n ?? 0 };
  } catch (e) {
    say(e);
  }
}

/// The shape last used that goes round something, which the ruler doesn't.
let round = "ellipse";
export function setShape(id) {
  findings.shape = id;
  if (id !== "line") round = id;
}
/// Pick the shape to draw, also of what is being drawn.
export async function pickShape(id) {
  setShape(id);
  const d = findings.drawing;
  if (d && !d.place) await draw(d.on, d.id, d.instead);
}

/// Width and height of a slide's scanned area in mm, where it says.
async function sizeMm(slide) {
  const image = slide.uri?.match(/\/images\/([0-9a-f]{20})$/)?.[1];
  const info = image && (await api(`/images/${image}/info`).catch(() => null));
  const mpp = info?.microns_per_pixel;
  const um = slide.pixel_size ?? (mpp && [mpp, mpp]);
  const px = info?.levels?.[0];
  return um && px ? [(px.width * um[0]) / 1000, (px.height * um[1]) / 1000] : null;
}

/// Let the person put `slide`'s box on the open scan: a click puts down one
/// of the slide's own size or, where the slide or the scan gives none, a
/// drag draws it.
export async function place(slide) {
  await stop();
  if (ui.phone) ui.sheet = false;
  const at = route.scan;
  try {
    const mm = unmeasured() ? null : await sizeMm(slide);
    if (route.scan !== at) return;
    await run("series.draw", mm ? { shape: "place", size_mm: mm } : { shape: "rectangle" });
    findings.drawing = { on: "scan", id: null, place: slide.key, click: !!mm, drawn: viewer.page?.series?.marks?.drawn?.n ?? 0 };
  } catch (e) {
    say(e);
  }
}

let later = null;
/// Outline a finding on another of the patient's images: go there first.
function drawOn(image, id) {
  const on = image.kind;
  if (image.key === (on === "scan" ? route.scan : route.slide)) return draw(on, id);
  later = { on, key: image.key, id };
  if (ui.phone) ui.sheet = false;
  if (route.slide && route.scan) return go(on === "scan" ? href.beside(route.project, route.slide, image.key) : href.beside(route.project, image.key, route.scan));
  go(on === "scan" ? href.scan(route.project, image.key) : href.slide(route.project, image.key));
}
/// Outline a finding on an image of another kind: on a scan of the
/// examination it is marked in, at the level it is marked at.
export async function outlineOn(kind, f) {
  // It is to be outlined, whatever was measured last.
  setShape(round);
  if (kind.of[0].kind !== "scan") return drawOn(kind.of.find((i) => i.key === route.slide) ?? kind.of[0], f.id);
  const marks = f.marks.filter((m) => m.on === "scan" && imageOf(m));
  const m = marks.find((x) => x.scan === route.scan) ?? marks[0];
  const from = m ? imageOf(m) : null;
  const at = route.visit;
  const to = from ? await inExam(kind, from) : (kind.of.find((i) => i.key === route.scan) ?? kind.of[0]);
  if (!to || route.visit !== at) return;
  if (from && to.key !== from.key && to.key !== route.scan) {
    // Its slice, which is not always the one shown.
    const level = from.key === route.scan ? await run("series.show-mark", { id: markId(f, f.marks.indexOf(m)) }).then(levelNow, () => null) : null;
    const kept = await keepLevel(from, to, level);
    if (route.visit !== at) return;
    if (!kept) tell("Scroll to the finding first: Patina can't tell which slice it is on here.");
  }
  drawOn(to, f.id);
}
/// The image asked for is up: start drawing on it.
export function settled() {
  const l = later;
  if (!l || (l.on === "scan" ? route.scan : route.slide) !== l.key || (l.on === "slide" && !annotationsRead())) return;
  later = null;
  draw(l.on, l.id);
}

export async function stop() {
  const d = findings.drawing;
  findings.drawing = null;
  if (d?.on === "scan" && viewer.page?.series) await run("series.draw", { shape: "none" }).catch(() => {});
  if (d?.on === "slide") await run("tools.move").catch(() => {});
}

/// A shape came back from the scan.
export function scanDrawn(shape) {
  const d = findings.drawing;
  if (d?.on !== "scan" || !shape || shape.n <= d.drawn) return;
  const { n, ...rest } = $state.snapshot(shape);
  findings.drawing = null;
  const slide = d.place && flip.patient?.slides.find((s) => s.key === d.place);
  if (slide) return keep(null, { on: "scan", scan: route.scan, ...rest, slide: slide.key }, { name: `Place of ${flip.patient.slides.length > 1 ? slide.name : `the ${slide.label} slide`}`.slice(0, 200), said: `${slide.label} slide placed. Zoom into its box to open it.` });
  return keep(d.id, { on: "scan", scan: route.scan, ...rest }, { instead: d.instead });
}
/// The slide's annotations changed: a new one is what was being drawn.
export function slideDrawn() {
  const d = findings.drawing;
  if (d?.on !== "slide" || !annotationsRead()) return;
  const f = ui.features.find((x) => !d.before.includes(x.id));
  if (!f) return;
  findings.drawing = null;
  run("tools.move").catch(() => {});
  return keep(d.id, { on: "slide", slide: route.slide, annotation: f.id });
}

/// A colour no finding here has, while there is one.
const nextColor = () => COLORS.find((c) => !mineNow.some((f) => f.color === c)) ?? COLORS[mineNow.length % COLORS.length];
function nextName() {
  const used = new Set(mineNow.map((f) => f.name));
  for (let n = mineNow.length + 1; ; n++) if (!used.has(`Finding ${n}`)) return `Finding ${n}`;
}

const same = (a, b) => JSON.stringify(a) === JSON.stringify(b);
/// Outline a finding at the place proposed for it, which the outline then
/// takes the place of. One that was measured with a line is again.
export const byLine = (f) => f.marks.findLast((m) => m.on === "scan" && m.spacing)?.closed === false;
export const outlineHere = (f, i) => {
  setShape(byLine(f) ? "line" : round);
  return draw("scan", f.id, $state.snapshot(f.marks[i]));
};
/// A person looked: the finding is where the circle is.
export const confirmPlace = (f, i) => change(f, { marks: $state.snapshot(f.marks).map((m, k) => (k === i ? { ...m, carried: { ...m.carried, checked: true } } : m)) });

/// Put a mark on finding `id`, or make a new finding of it, called and
/// coloured as given. True once it is kept.
export async function keep(id, mark, { name = nextName(), color = nextColor(), said = null, instead = null } = {}) {
  try {
    const f = id && findings.list.find((x) => x.id === id);
    if (f) {
      const marks = $state.snapshot(f.marks);
      const at = instead ? marks.findIndex((m) => same(m, instead)) : -1;
      return await change(f, { marks: at < 0 ? [...marks, mark] : marks.with(at, mark) });
    }
    const made = await api(path(route.project), { method: "POST", body: { name, color, marks: [mark] } });
    findings.list.push(made);
    findings.picked = made.id;
    const size = sizeSaid(mark);
    ui.notice = said ? said : size ? `${made.name}: ${size}` : `${made.name} added`;
    setTimeout(() => (ui.notice = null), 4000);
    return true;
  } catch (e) {
    say(e);
    if (route.project) loadFindings(route.project);
  }
}

export async function change(f, what) {
  const { name, color, marks } = $state.snapshot(f);
  try {
    const body = { base_revision: f.revision, finding: { name, color, marks, ...what } };
    const now = await api(path(route.project, f.id), { method: "PUT", body, keepalive: outlives(body) });
    findings.list = findings.list.map((x) => (x.id === now.id ? now : x));
  } catch (e) {
    say(e);
    loadFindings(route.project);
  }
}

export async function removeMark(f, i) {
  if (f.marks.length === 1) return remove(f);
  await change(f, { marks: $state.snapshot(f.marks).filter((_, k) => k !== i) });
}

export async function remove(f) {
  try {
    await api(path(route.project, f.id), { method: "DELETE" });
    findings.list = findings.list.filter((x) => x.id !== f.id);
    if (findings.picked === f.id) findings.picked = null;
  } catch (e) {
    say(e);
    loadFindings(route.project);
  }
}

/// The kinds of the patient's images a finding has no mark on yet.
export const without = (f) =>
  f.marks.some(placeOf) ? [] : flip.kinds
    .filter((k) => !k.of.some((image) => f.marks.some((m) => imageOf(m) === image)));
