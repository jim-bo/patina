// A project's patients: what its tables say about them, counted and compared
// by the server (/patient-data), and one filter for the project's three tabs.
// The filter stays while you go between them and to a patient.
// With ALL as the project it is the patients of every project the person may
// see: the server finds and counts them, and there are no tables to change.
import { api } from "./api.js";
import { change } from "./organise.svelte.js";
import { ALL } from "./router.svelte.js";

const fresh = () => ({
  project: null,
  /// The tables, without their rows, and what each study still lacks.
  tables: null,
  missing: [],
  /// { field, any: [value], from, to, missing }: all of them hold.
  filters: [],
  /// Part of a patient's name.
  text: "",
  /// What survival is split by, and the two numbers set against each other.
  by: "",
  x: "",
  y: "",
  /// What the server counted, and who fits: { all, slides, scans }.
  sum: null,
  fits: null,
  /// The Patients tab: its rows so far (null until read), how many there are,
  /// and their order.
  list: null,
  found: 0,
  sort: "",
  down: false,
  busy: false,
  error: null,
});
export const pts = $state(fresh());

const at = (project, path = "") => project === ALL ? `/patient-data${path}` : `/projects/${encodeURIComponent(project)}/patient-data${path}`;
const ask = (project, path, body) => api(at(project, path), { method: "POST", body });
export const PAGE = 50;

export const filtering = () => pts.filters.length > 0 || !!pts.text.trim();
const who = () => ({ filters: $state.snapshot(pts.filters), text: pts.text });
/// What the numbers depend on, to work them out again when it changes.
export const question = () => JSON.stringify([pts.project, pts.tables?.length, who(), pts.by, pts.x, pts.y]);
export const order = () => JSON.stringify([question(), pts.sort, pts.down]);

/// What was asked about all projects, for coming back from one of them.
let kept = null;
/// Go to another project's patients, or to those of ALL.
function turnTo(project) {
  if (pts.project === project) return;
  if (pts.project === ALL) {
    const { filters, text, by, x, y, sort, down } = $state.snapshot(pts);
    kept = { filters, text, by, x, y, sort, down };
  }
  Object.assign(pts, fresh(), { project }, project === ALL && kept);
}
export const searchAll = () => turnTo(ALL);

/// Read which tables the project has.
export async function loadTables(project) {
  turnTo(project);
  try {
    const { tables, missing } = await api(at(project));
    if (pts.project === project) Object.assign(pts, { tables, missing, error: null });
  } catch (e) {
    if (pts.project === project) Object.assign(pts, { tables: [], error: e.message });
  }
}

/// The last answer asked for wins.
let asked = { sum: 0, list: 0 };
async function latest(kind, work) {
  const [mine, project] = [++asked[kind], pts.project];
  pts.busy = true;
  try {
    const got = await work(project);
    if (mine === asked[kind] && pts.project === project) Object.assign(pts, got, { error: null });
  } catch (e) {
    if (mine === asked[kind] && pts.project === project) pts.error = e.message;
  } finally {
    if (mine === asked[kind]) pts.busy = false;
  }
}

/// Count the patients, and find the images of those who fit.
export const loadSummary = () =>
  latest("sum", async (project) => {
    const [sum, found] = await Promise.all([
      ask(project, "/summary", { ...who(), by: pts.by, x: pts.x, y: pts.y }),
      filtering() && project !== ALL ? ask(project, "/find", { ...who(), limit: 1_000_000 }) : null,
    ]);
    const fits = found && { images: new Set(found.shown.flatMap((p) => [...p.slides, ...(p.scans ?? [])])) };
    return { sum, fits };
  });

export const loadList = (more = false) =>
  latest("list", async (project) => {
    const had = (more && pts.list) || [];
    const r = await ask(project, "/find", { ...who(), sort: pts.sort, down: pts.down, limit: PAGE, offset: had.length });
    return { list: [...had, ...r.shown], found: r.found };
  });

export const loadPatient = (project, study, id) => ask(project, "/patient", { study, id });

// ---- the filter ----

export const filterOn = (field) => pts.filters.find((f) => f.field === field);
function put(field, f) {
  const rest = pts.filters.filter((x) => x.field !== field);
  const empty = !f || (!f.any?.length && f.from == null && f.to == null && !f.missing);
  pts.filters = empty ? rest : [...rest, { field, ...f }];
}
export const dropFilter = (field) => put(field, null);
export const clearFilters = () => ((pts.filters = []), (pts.text = ""));

/// Show patients with this value too, or no longer.
export function toggle(field, value) {
  const f = filterOn(field) ?? {};
  const any = f.any ?? [];
  put(field, { ...f, any: any.includes(value) ? any.filter((v) => v !== value) : [...any, value] });
}
export function toggleMissing(field) {
  const f = filterOn(field) ?? {};
  put(field, { ...f, missing: !f.missing });
}
/// A bar of a histogram: choose it, stretch the range to it, or, inside the
/// range, choose it alone. Chosen alone, it is let go.
export function toggleBin(field, bin) {
  const f = filterOn(field) ?? {};
  const has = f.from != null;
  if (has && f.from === bin.from && f.to === bin.to) return put(field, { missing: f.missing });
  const inside = has && bin.from >= f.from && bin.to <= f.to;
  const range = has && !inside ? { from: Math.min(f.from, bin.from), to: Math.max(f.to, bin.to) } : { from: bin.from, to: bin.to };
  put(field, { missing: f.missing, ...range });
}
/// Whether a bar is one of those chosen; all are while none is.
export function chosen(field, { value, from, to }) {
  const f = filterOn(field);
  if (!f) return true;
  return value != null ? !!f.any?.includes(value) : f.from != null && from >= f.from && to <= f.to;
}

const chartOf = (field) => pts.sum?.charts.find((c) => c.field === field);
export const labelOf = (field) => chartOf(field)?.label ?? field;
/// A filter in words: "Stage group: Stage I, Stage II".
export function inWords(f) {
  const chart = chartOf(f.field);
  const parts = (f.any ?? []).map((v) => chart?.bars.find((b) => b.value === v)?.label ?? v);
  if (f.from != null) parts.push(rangeText(f, chart?.unit));
  if (f.missing) parts.push("not stated");
  return `${chart?.label ?? f.field}: ${parts.join(", ")}`;
}

// ---- words and numbers ----

export const num = (n) => Number(n.toFixed(Math.abs(n) < 10 ? 2 : 1)).toLocaleString("en");
export const rangeText = ({ from, to }, unit = "") => `${num(from)} to under ${num(to)}${unit ? ` ${unit}` : ""}`;
export const many = (n, one, more = `${one}s`) => `${n.toLocaleString("en")} ${n === 1 ? one : more}`;
export const pText = (p) => (p < 0.001 ? "p < 0.001" : `p = ${p.toFixed(p < 0.1 ? 3 : 2)}`);

/// A patient's values of a field: their own, or else those of their samples.
export function valuesOf(p, field) {
  const own = p.values.filter((v) => v.field === field);
  if (own.some((v) => v.value != null)) return own;
  const theirs = (p.samples ?? []).flatMap((s) => s.values.filter((v) => v.field === field));
  return theirs.length ? theirs : own;
}
/// The project whose page a patient (or a dot of the plot) opens.
export const homeOf = (p, project) => (project === ALL ? (p.projects?.[0].id ?? p.project) : project);
/// Tells one patient of a list from another.
export const keyOf = (p) => [p.study, p.id, p.study ? "" : homeOf(p, ALL) ?? ""].join("|");
/// What a table's cell says: `odd` for words that don't fit the field.
export function cell(p, field) {
  const all = valuesOf(p, field);
  const good = [...new Set(all.filter((v) => v.value != null).map((v) => v.shown ?? v.value))];
  return good.length ? { text: good.join(", ") } : all.length ? { text: all[0].published, odd: true } : null;
}

// ---- adding and removing tables: each can be undone ----

const table = (project, id) => `/projects/${encodeURIComponent(project)}/clinical/${encodeURIComponent(id)}`;
/// Change the tables with `act`; undoing puts back those there were.
function edit(label, text, act) {
  const project = pts.project;
  const all = () => api(`/projects/${encodeURIComponent(project)}/clinical`);
  const read = () => (pts.project === project ? loadTables(project) : null);
  return change(label, text, async () => {
    const before = await all();
    await act(project);
    await read();
    return async () => {
      for (const t of await all()) if (!before.some((b) => b.id === t.id)) await api(table(project, t.id), { method: "DELETE" });
      for (const b of before) await api(table(project, b.id), { method: "PUT", body: b });
      await read();
    };
  });
}
export const planPublished = () => ask(pts.project, "/published", { dry_run: true });
export const addPublished = (ids) =>
  edit("Add patient data", `Added ${many(ids.length, "table")} of patient data`, (p) => ask(p, "/published", { tables: ids }));
let sharedFields;
/// The fields that can be compared between studies, once read.
export const readFields = () => (sharedFields ??= api("/patient-fields").catch((e) => ((sharedFields = null), Promise.reject(e))));
export const planImport = (what) => ask(pts.project, "/import", { ...what, dry_run: true });
export const importTable = (what) => edit(`Import ${what.name}`, `Imported ${what.name}`, (p) => ask(p, "/import", what));
export const removeTable = (t) =>
  edit(`Remove ${t.name}`, `Removed ${t.name}; the slides and scans stay`, (p) => api(table(p, t.id), { method: "DELETE" }));
