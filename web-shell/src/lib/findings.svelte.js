// Findings: something seen in a patient, with a mark on each image that
// shows it. One entry stands for the outline on the CT and the one on the
// H&E slide; picking it, or either outline, picks it everywhere.
//
// The server keeps them (/projects/P/findings). An outline on a slide is an
// ordinary annotation the finding points at; one on a scan is drawn here
// and kept with the finding. A finding belongs to the patient whose images
// its marks are on. It says nothing of where one image lies on another.
import { api } from "./api.js";
import { route, go, href } from "./router.svelte.js";
import { images } from "./images.svelte.js";
import { flip } from "./flip.svelte.js";
import { viewer, run } from "./viewer.svelte.js";
import { ui, act, say, area } from "./shell.svelte.js";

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
  /// Id of the finding picked.
  picked: null,
  shape: "ellipse",
  /// Being drawn: { on: "scan" | "slide", id (of the finding, or null for
  /// a new one), before (the slide's annotations until then) }.
  drawing: null,
});

const path = (p, id) => `/projects/${encodeURIComponent(p)}/findings${id ? `/${encodeURIComponent(id)}` : ""}`;

let asked = 0;
export async function loadFindings(project) {
  const mine = ++asked;
  if (findings.project !== project) Object.assign(findings, { project, list: [], canAdd: false, picked: null, drawing: null });
  // A server from before findings has none.
  const r = await api(path(project)).catch((e) => void (e.status !== 404 && say(e)));
  if (mine !== asked) return;
  findings.list = r?.findings ?? [];
  findings.canAdd = r?.can_add ?? false;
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

/// A mark's size: across for an outline on a scan, its length for a line;
/// a slide's outline as the slide measures it, while that slide is open.
export function sizeOf(m) {
  if (m.on === "slide") {
    const f = m.slide === route.slide && ui.features.find((x) => x.id === m.annotation);
    const um = f && (f.properties?.patina?.measurements ?? f.properties?.patina)?.length_um;
    if (f && um && !f.geometry?.type?.includes("Polygon")) return lengthOf(um / 1000);
    return f ? area(f) : "";
  }
  if (!m.spacing) return "";
  const [dy, dx] = m.spacing;
  const pts = m.points.map(([x, y]) => [x * dx, y * dy]);
  let most = 0;
  for (let i = 0; i < pts.length; i++) for (let j = i + 1; j < pts.length; j++) most = Math.max(most, Math.hypot(pts[i][0] - pts[j][0], pts[i][1] - pts[j][1]));
  return lengthOf(most);
}
/// The open scan gives no pixel size, so nothing on it has a size.
export const unmeasured = () => !!route.scan && viewer.page?.series?.pixel_size === false;
const lengthOf = (mm) => (mm >= 10 ? `${(mm / 10).toFixed(1)} cm` : mm >= 1 ? `${mm.toFixed(1)} mm` : `${Math.round(mm * 1000)} µm`);

const markId = (f, i) => `${f.id}/${i}`;
/// The open scan's marks, as series.marks takes them.
export const onScan = () =>
  mineNow.flatMap((f) =>
    f.marks.flatMap((m, i) =>
      m.on === "scan" && m.scan === route.scan
        ? [{ id: markId(f, i), series: m.series, instance: m.instance, points: m.points, closed: m.closed, name: m.closed ? f.name : `${f.name} ${sizeOf(m)}`.trim(), color: f.color, selected: f.id === findings.picked }]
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
    return act("series.show-mark", { id: `${at.id}/${at.i}` });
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
/// `id`, or of a new one.
export async function draw(on, id = null) {
  await stop();
  const shape = SHAPES.find((s) => s.id === findings.shape);
  if (ui.phone) ui.sheet = false;
  try {
    if (on === "scan") await run("series.draw", { shape: shape.id });
    else await run(shape.slide);
    findings.drawing = { on, id, before: on === "slide" ? ui.features.map((f) => f.id) : null, drawn: viewer.page?.series?.marks?.drawn?.n ?? 0 };
  } catch (e) {
    say(e);
  }
}

let later = null;
/// Outline a finding on another of the patient's images: go there first.
export function drawOn(image, id) {
  const on = image.kind;
  if (image.key === (on === "scan" ? route.scan : route.slide)) return draw(on, id);
  later = { on, key: image.key, id };
  if (ui.phone) ui.sheet = false;
  if (route.slide && route.scan) return go(on === "scan" ? href.beside(route.project, route.slide, image.key) : href.beside(route.project, image.key, route.scan));
  go(on === "scan" ? href.scan(route.project, image.key) : href.slide(route.project, image.key));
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
  return keep(d.id, { on: "scan", scan: route.scan, ...rest });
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

function nextName() {
  const used = new Set(mineNow.map((f) => f.name));
  for (let n = mineNow.length + 1; ; n++) if (!used.has(`Finding ${n}`)) return `Finding ${n}`;
}

/// Put a mark on finding `id`, or make a new finding of it, called and
/// coloured as given. True once it is kept.
export async function keep(id, mark, { name = nextName(), color = COLORS[mineNow.length % COLORS.length] } = {}) {
  try {
    const f = id && findings.list.find((x) => x.id === id);
    if (f) return await change(f, { marks: [...$state.snapshot(f.marks), mark] });
    const made = await api(path(route.project), { method: "POST", body: { name, color, marks: [mark] } });
    findings.list.push(made);
    findings.picked = made.id;
    const size = sizeOf(mark);
    ui.notice = size ? `${made.name}: ${size}${mark.on === "scan" && mark.closed ? " across" : ""}` : `${made.name} added`;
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
    const now = await api(path(route.project, f.id), { method: "PUT", body: { base_revision: f.revision, finding: { name, color, marks, ...what } } });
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

/// The patient's images a finding has no mark on yet, one for each kind:
/// the one on screen, else the first.
export const without = (f) =>
  flip.kinds
    .filter((k) => !k.of.some((image) => f.marks.some((m) => imageOf(m) === image)))
    .map((k) => ({ label: k.label, image: k.of.find((i) => i.key === (i.kind === "scan" ? route.scan : route.slide)) ?? k.of[0] }));
