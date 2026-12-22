// Everything the three layouts share: the slide, the view, channels, layers,
// annotations, the current tool. Switching layouts keeps all of it, so the
// layouts can be compared on the same picture.

export const DATA = "./data/";

/// Slides. `space` is the coordinate frame: slides that share one are
/// registered to each other and can be panned together.
export const SLIDES = [
  { id: "orion", name: "CRC33_01-orion", stain: "Immunofluorescence, 12 of 19 channels", kind: "if", space: "crc33", w: 36354, h: 52740, um: 0.325,
    detail: [20400, 18000, 5120, 6400], start: [22350, 20550, 0.17], thumb: "thumb-if.webp", bg: "#08090a", project: "ORION colorectal cancer" },
  { id: "he", name: "CRC33_01-he", stain: "H&E, same section", kind: "rgb", space: "crc33", w: 36354, h: 52740, um: 0.325,
    detail: [20400, 18000, 5120, 6400], start: [22350, 20550, 0.17], thumb: "thumb-he.webp", whole: "he.webp", part: "hed.webp", bg: "#efeff1", project: "ORION colorectal cancer" },
  { id: "cam", name: "tumor_091", stain: "H&E, lymph node", kind: "rgb", space: "cam", w: 61440, h: 53760, um: 0.243,
    detail: [32000, 28672, 16384, 11264], start: [40400, 33700, 0.055], thumb: "thumb-cam.webp", whole: "cam.webp", part: "camd.webp", bg: "#e6e3e6", project: "CAMELYON16 tumour contours" },
];
export const slideOf = (id) => SLIDES.find((s) => s.id === id);

export const CLASSES = [
  { name: "Tumor", color: "#e5484d" }, { name: "Immune cells", color: "#c77dff" }, { name: "Normal", color: "#4cc38a" },
  { name: "Stroma", color: "#f5a524" }, { name: "Necrosis", color: "#12b5cb" }, { name: "Exclusion", color: "#5b8def" },
];
export const classColor = (n) => CLASSES.find((c) => c.name === n)?.color ?? "#d0d4d8";

export const TYPES = [
  { name: "Not typed", color: "#a7adb3" }, { name: "Epithelial", color: "#f0d04c" }, { name: "Helper T cell", color: "#4fc3f7" },
  { name: "Killer T cell", color: "#ff5c8a" }, { name: "B cell", color: "#6ee787" }, { name: "Macrophage", color: "#ff9d4d" },
  { name: "Smooth muscle", color: "#b79cff" },
];

export const MARKERS = ["Hoechst", "Pan-CK", "E-cadherin", "CD45", "CD3e", "CD4", "CD8a", "CD20", "CD68", "CD163", "Ki67", "SMA"];
const COLORS = { Hoechst: "#4f6bff", "Pan-CK": "#2ee57a", "E-cadherin": "#18d3c5", CD45: "#ff3bd0", CD3e: "#ffd23f", CD4: "#35b6ff", CD8a: "#ff4d5e",
  CD20: "#58e06a", CD68: "#ff9130", CD163: "#d06bff", Ki67: "#ffee58", SMA: "#ff9a2e" };
export const MARKER_NOTE = { Hoechst: "nuclei", "Pan-CK": "epithelium", "E-cadherin": "cell junctions", CD45: "immune cells", CD3e: "T cells", CD4: "helper T cells",
  CD8a: "killer T cells", CD20: "B cells", CD68: "macrophages", CD163: "macrophages", Ki67: "dividing cells", SMA: "smooth muscle" };

export const VIEWS = [
  { name: "Tissue overview", on: ["Hoechst", "Pan-CK", "CD45", "SMA"] },
  { name: "T cells", on: ["Hoechst", "Pan-CK", "CD3e", "CD4", "CD8a"] },
  { name: "B cells and macrophages", on: ["Hoechst", "CD20", "CD68", "CD163"] },
  { name: "Dividing cells", on: ["Hoechst", "E-cadherin", "Ki67"] },
];

export const TOOLS = [
  { id: "move", name: "Move", key: "V", icon: "move" }, { id: "rect", name: "Rectangle", key: "R", icon: "rect" },
  { id: "ellipse", name: "Ellipse", key: "E", icon: "ellipse" }, { id: "polygon", name: "Polygon", key: "P", icon: "polygon" },
  { id: "free", name: "Freehand", key: "F", icon: "free" }, { id: "point", name: "Point", key: ".", icon: "point" },
];
export const MODES = [
  { id: "slide", name: "Slide", icon: "slide" }, { id: "compare", name: "Compare", icon: "compare" },
  { id: "explore", name: "Explore", icon: "explore" }, { id: "review", name: "Review", icon: "review" },
];

export const m = $state({
  layout: "canvas", phone: false,
  slide: "orion", other: "he", mode: "slide", task: "look", compare: "split", curtain: 0.5,
  view: { x: 0, y: 0, z: 0.1 }, view2: { x: 0, y: 0, z: 0.05 },
  stage: { w: 0, h: 0 },
  channels: [], activeView: "Tissue overview",
  adjust: { brightness: 0, contrast: 1, gamma: 1 },
  ann: {}, annOn: true, names: true, fill: 0.12,
  cellsOn: false, cellStyle: "outline", hiddenTypes: [], slideCounts: [], slideTotal: 0,
  tool: "move", cls: "Tumor", selected: null, undo: [], redo: [],
  axes: ["CD45", "Pan-CK"], picked: null, // picked: {n, byType} of an Explore selection
  verdicts: {},
  palette: false, sheet: null, toast: null, loading: 0, cursor: null,
  pad: { l: 0, r: 0, t: 0, b: 0 },
});
/// Big arrays stay outside the reactive state.
export const cells = { region: null, slide: null, pickedMask: null, version: 0 };
export const redraw = { fn: () => {} };

export const slide = () => slideOf(m.slide);
export const list = () => m.ann[m.slide] ?? [];
export const selected = () => list().find((a) => a.id === m.selected) ?? null;
export const hasCells = () => slide().space === "crc33";

const unb64 = (s, T) => { const b = Uint8Array.from(atob(s), (c) => c.charCodeAt(0)); return new T(b.buffer); };

export async function load() {
  const get = async (f) => { const r = await fetch(DATA + f); if (!r.ok) throw new Error(`${f} did not load`); return r.json(); };
  const d = await get("slides.json");
  m.channels = MARKERS.map((name) => {
    const [lo, hi, a, b, hist] = d.ranges[name];
    return { name, color: COLORS[name], on: VIEWS[0].on.includes(name), lo, hi, min: a, max: b, a0: a, b0: b, hist };
  });
  let id = 0;
  for (const s of SLIDES) m.ann[s.id] = (d.annotations[s.id] ?? []).map((a) => ({ id: ++id, by: s.id === "cam" ? "CAMELYON16 pathologists" : "Example", ...a }));
  m.ann.he = JSON.parse(JSON.stringify(m.ann.orion)).map((a) => ({ ...a, id: a.id + 500 }));
  const c = await get("cells-slide.json");
  cells.slide = { n: c.n, pos: unb64(c.pos, Uint16Array), type: unb64(c.type, Uint8Array) };
  m.slideCounts = c.counts; m.slideTotal = c.total;
  get("cells-region.json").then((r) => {
    const count = unb64(r.count, Uint8Array), start = new Uint32Array(r.n);
    for (let i = 1; i < r.n; i++) start[i] = start[i - 1] + count[i - 1];
    cells.region = { n: r.n, ox: r.origin[0], oy: r.origin[1], pos: unb64(r.pos, Uint16Array), type: unb64(r.type, Uint8Array), count, start,
      poly: unb64(r.poly, Int8Array), markers: r.markers, log: unb64(r.log, Uint8Array) };
    cells.version++; m.loading++; redraw.fn();
  }).catch(() => say("The cell outlines did not load."));
}

let timer;
export function say(text) { m.toast = text; clearTimeout(timer); timer = setTimeout(() => (m.toast = null), 3200); }

export function start(id = m.slide) { const s = slideOf(id); return { x: s.start[0], y: s.start[1], z: s.start[2] * (m.phone ? 0.62 : 1) }; }
export function fitView(id, w = m.stage.w, h = m.stage.h, pad = m.pad) {
  const s = slideOf(id), iw = Math.max(60, w - pad.l - pad.r), ih = Math.max(60, h - pad.t - pad.b);
  const z = Math.min(iw / s.w, ih / s.h) * 0.95;
  return { x: s.w / 2 - (pad.l - pad.r) / 2 / z, y: s.h / 2 - (pad.t - pad.b) / 2 / z, z };
}
export function fit() { glide(fitView(m.slide, paneW())); if (m.mode === "compare") m.view2 = fitView(m.other, paneW()); }
export const paneW = () => (m.mode === "compare" && m.compare === "split" ? m.stage.w / (m.phone ? 1 : 2) : m.stage.w);
let raf;
export function glide(to) {
  cancelAnimationFrame(raf);
  if (matchMedia("(prefers-reduced-motion: reduce)").matches) { m.view = to; return; }
  const from = { ...m.view }, t0 = performance.now();
  const step = (t) => {
    const k = Math.min(1, (t - t0) / 260), e = 1 - (1 - k) ** 3;
    const z = from.z * (to.z / from.z) ** e, f = Math.abs(1 / to.z - 1 / from.z) < 1e-9 ? e : (1 / z - 1 / from.z) / (1 / to.z - 1 / from.z);
    m.view = { x: from.x + (to.x - from.x) * f, y: from.y + (to.y - from.y) * f, z };
    if (k < 1) raf = requestAnimationFrame(step);
  };
  raf = requestAnimationFrame(step);
}
export const stopGlide = () => cancelAnimationFrame(raf);
export function zoomBy(k) { glide({ ...m.view, z: Math.min(2, Math.max(0.004, m.view.z * k)) }); }

export function openSlide(id) {
  if (id === m.slide) return;
  const same = slideOf(id).space === slide().space;
  if (id === m.other) m.other = m.slide;
  m.slide = id; m.selected = null; m.picked = null; cells.pickedMask = null; m.undo = []; m.redo = [];
  if (!same) m.view = start(id);
  if (m.other === id) m.other = SLIDES.find((s) => s.id !== id).id;
  if (!hasCells() && (m.mode === "explore")) setMode("slide");
}
let cellsWere = false;
export function setMode(id) {
  if (id === "explore" && !hasCells()) return say("This slide has no cells yet. Find cells first to explore them.");
  if (m.mode === "explore" && id !== "explore") m.cellsOn = cellsWere;
  if (id === "explore" && m.mode !== "explore") { cellsWere = m.cellsOn; m.cellsOn = true; }
  m.mode = id; m.tool = "move";
  if (id === "compare") m.view2 = fitView(m.other, m.stage.w / 2);
  if (id === "review" && !m.selected && list()[0]) select(list()[0].id);
}
export function applyView(v) {
  for (const c of m.channels) c.on = v.on.includes(c.name);
  m.activeView = v.name;
}
export function toggleChannel(c) { c.on = !c.on; m.activeView = null; }
export function autoRange(c) { c.min = c.a0; c.max = c.b0; }

export const bounds = (a) => {
  const xs = a.pts.map((p) => p[0]), ys = a.pts.map((p) => p[1]);
  return [Math.min(...xs), Math.min(...ys), Math.max(...xs), Math.max(...ys)];
};
export function select(id, go = true) {
  m.selected = id;
  const a = selected();
  if (!a || !go) return;
  m.annOn = true;
  const [x0, y0, x1, y1] = bounds(a);
  // On a phone the details sheet covers the lower half.
  const p = m.phone && m.layout === "canvas" ? { ...m.pad, b: m.stage.h * 0.47 } : m.pad;
  const w = paneW() - p.l - p.r, h = m.stage.h - p.t - p.b;
  const z = a.pts.length === 1 ? 0.3 : Math.min(1, Math.min(w / (x1 - x0), h / (y1 - y0)) * 0.72);
  glide({ x: (x0 + x1) / 2 - (p.l - p.r) / 2 / z, y: (y0 + y1) / 2 - (p.t - p.b) / 2 / z, z });
}
const copy = () => JSON.parse(JSON.stringify(list()));
export function edit(what, fn) { m.undo.push({ what, was: copy() }); m.redo = []; fn(); }
export function undo() { const u = m.undo.pop(); if (!u) return; m.redo.push({ what: u.what, was: copy() }); m.ann[m.slide] = u.was; if (!selected()) m.selected = null; say(`Undid: ${u.what}`); }
export function redo() { const u = m.redo.pop(); if (!u) return; m.undo.push({ what: u.what, was: copy() }); m.ann[m.slide] = u.was; }
let next = 2000;
export function add(pts) {
  const id = ++next;
  edit("draw region", () => m.ann[m.slide].push({ id, name: `${pts.length === 1 ? "Point" : "Region"} ${list().length + 1}`, cls: m.cls, pts, by: "You" }));
  m.annOn = true; m.selected = id; m.tool = "move";
}
export function remove(id) { const a = list().find((x) => x.id === id); if (!a) return; edit(`delete ${a.name}`, () => (m.ann[m.slide] = list().filter((x) => x.id !== id))); m.selected = null; say(`Deleted ${a.name}. Undo brings it back.`); }

export function area(a, s = slide()) {
  if (a.pts.length < 3) return "";
  let t = 0; const p = a.pts;
  for (let i = 0; i < p.length; i++) { const q = p[(i + 1) % p.length]; t += p[i][0] * q[1] - q[0] * p[i][1]; }
  const um2 = (Math.abs(t) / 2) * s.um ** 2;
  return um2 > 1e5 ? `${(um2 / 1e6).toFixed(2)} mm²` : `${Math.round(um2).toLocaleString()} µm²`;
}
export function inside(p, x, y) {
  let c = false;
  for (let i = 0, j = p.length - 1; i < p.length; j = i++)
    if (p[i][1] > y !== p[j][1] > y && x < ((p[j][0] - p[i][0]) * (y - p[i][1])) / (p[j][1] - p[i][1]) + p[i][0]) c = !c;
  return c;
}
/// Cells inside a region by type: counted from the outlines when the region
/// lies in the detailed area, else scaled up from the sample of the slide.
export function cellsIn(a) {
  m.loading; // recount when the outlines arrive
  if (!hasCells() || a.pts.length < 3) return null;
  const [x0, y0, x1, y1] = bounds(a), r = cells.region, by = TYPES.map(() => 0);
  const [dx, dy, dw, dh] = slideOf("orion").detail;
  const exact = r && x0 >= dx && y0 >= dy && x1 <= dx + dw && y1 <= dy + dh;
  const src = exact ? r : cells.slide, ox = exact ? r.ox : 0, oy = exact ? r.oy : 0, k = exact ? 1 : m.slideTotal / src.n;
  for (let i = 0; i < src.n; i++) {
    const x = src.pos[2 * i] + ox, y = src.pos[2 * i + 1] + oy;
    if (x >= x0 && x <= x1 && y >= y0 && y <= y1 && inside(a.pts, x, y)) by[src.type[i]]++;
  }
  const out = by.map((n) => Math.round(n * k));
  return { exact, by: out, n: out.reduce((p, q) => p + q, 0) };
}

export function commands() {
  const c = [];
  const put = (group, name, run, key = "", off = "") => c.push({ group, name, run, key, off });
  for (const s of SLIDES) put("Slides", `Open ${s.name}`, () => openSlide(s.id));
  for (const t of TOOLS) put("Draw", t.id === "move" ? "Move the slide" : `Draw: ${t.name}`, () => (m.tool = t.id), t.key);
  put("Draw", "Undo", undo, "⌘Z"); put("Draw", "Redo", redo, "⇧⌘Z");
  put("View", "Fit the whole slide", fit, "0"); put("View", "Zoom in", () => zoomBy(1.6), "+"); put("View", "Zoom out", () => zoomBy(1 / 1.6), "−");
  put("View", m.annOn ? "Hide annotations" : "Show annotations", () => (m.annOn = !m.annOn), "A");
  if (hasCells()) put("View", m.cellsOn ? "Hide cells" : "Show cells", () => (m.cellsOn = !m.cellsOn), "C");
  if (slide().kind === "if") for (const v of VIEWS) put("Channels", `Channels: ${v.name}`, () => applyView(v));
  for (const x of MODES) put("Go to", x.name === "Slide" ? "Just the slide" : x.name, () => setMode(x.id));
  const later = (n) => () => say(`"${n}" works in the real app. It isn't part of this mockup.`);
  for (const n of ["Find cells…", "Measure cells…", "Type cells by markers…"]) put("Analyze", n, later(n));
  for (const n of ["Export annotations…", "Export image…", "Share a link to this view", "Slide details"]) put("File", n, later(n));
  return c;
}
