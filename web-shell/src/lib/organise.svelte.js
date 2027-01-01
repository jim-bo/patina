// Organising a project in the page, as in the Mac app: its name, its
// datasets and tags, its slides and its trash. Every change here can be
// taken back (rule UNDO-1 in docs/design.md): slides, datasets and tags that
// are removed go to the project's trash.
import { api } from "./api.js";
import { planCaseChange } from "./cases.js";
import { loadImages } from "./images.svelte.js";
import { changeScans, loadProjects } from "./projects.svelte.js";
import { forget } from "./router.svelte.js";
import { publicSite, session } from "./session.svelte.js";

export const org = $state({
  project: null,
  datasets: [],
  tags: [],
  /// What to undo and redo, the newest last: { label, act, undo }.
  done: [],
  undone: [],
  /// What just happened, to say so: { text, undo (whether to offer it) }.
  said: null,
  error: null,
  busy: false,
});

/// What the person may do in project `p`: what patina_core::access says,
/// which the server checks again.
const full = (a) => !a.group || a.admin || a.role === "owner" || a.user === a.owner;
const ORDER = ["private", "read-only", "read-annotate", "read-write"];
/// The level that holds for the person: their group's, or the one the
/// project is shared at with them, whichever allows more.
export const levelHere = (a) => ORDER[Math.max(a.role ? ORDER.indexOf(a.level) : -1, ORDER.indexOf(a.shared))];
export function mayOrganise(p) {
  if (!p) return false;
  if (publicSite()) return session.own.includes(p.id);
  return !!p.access && (full(p.access) || levelHere(p.access) === "read-write");
}
export const mayManage = (p) => !!p && (publicSite() ? session.own.includes(p.id) : !!p.access && full(p.access));

/// A project of one's own needs a group to be in, unless the server gives
/// administrators one.
export const mayMake = () => publicSite() || !!session.me?.groups?.length || !!session.me?.user?.admin;

/// The groups the person may put a project in; none to choose from on a
/// public site.
export const groups = () => (publicSite() ? [] : (session.me?.groups ?? []).map((m) => m.group.name));

const at = (path = "") => `/projects/${encodeURIComponent(org.project)}${path}`;
const one = (id) => encodeURIComponent(id);
const post = (path, body) => api(at(path), { method: "POST", body });
const patch = (path, body) => api(at(path), { method: "PATCH", body });
const drop = (path) => api(at(path), { method: "DELETE" });
export const slidesOf = (n) => `${n} slide${n === 1 ? "" : "s"}`;
const these = (slides) => (slides.length === 1 ? slides[0].name : slidesOf(slides.length));

/// Read what the project page shows besides the slides.
export async function loadOrganised(project) {
  if (org.project !== project) Object.assign(org, { project, datasets: [], tags: [], done: [], undone: [], said: null, error: null });
  const base = at();
  const [datasets, tags] = await Promise.all([api(`${base}/datasets`), api(`${base}/tags`)]);
  if (org.project !== project) return;
  Object.assign(org, { datasets, tags });
}

/// Run `act`, which changes something and resolves to what takes it back.
async function perform(label, act) {
  const undo = await act();
  org.done.push({ label, act, undo });
}
async function once(work, said) {
  if (org.busy) return false;
  const project = org.project;
  org.busy = true;
  org.error = null;
  try {
    await work();
    org.said = said;
    return true;
  } catch (e) {
    org.said = null;
    org.error = e.message;
    return false;
  } finally {
    org.busy = false;
    // What is there now, also when only half of it worked.
    if (org.project === project) await Promise.all([loadOrganised(project), loadImages(project)]).catch((e) => (org.error ??= e.message));
  }
}

/// Make a change that can be undone: `act` resolves to what takes it back.
export const change = (label, text, act) =>
  once(async () => {
    await perform(label, act);
    org.undone = [];
  }, { text, undo: true });

export function undo() {
  const last = org.done.at(-1);
  if (!last) return;
  return once(async () => {
    await last.undo();
    org.done.pop();
    org.undone.push(last);
  }, { text: `Undid: ${last.label}`, undo: false });
}
export function redo() {
  const last = org.undone.at(-1);
  if (!last) return;
  return once(async () => {
    await perform(last.label, last.act);
    org.undone.pop();
  }, { text: `Did again: ${last.label}`, undo: true });
}

export const readTrash = () => api(at("/trash"));
const restore = (entry) => post(`/trash/${one(entry)}/restore`);
/// Delete with `act`; resolves to the entries that brought to the trash.
async function trashed(act) {
  const had = new Set((await readTrash()).map((e) => e.id));
  await act();
  return (await readTrash()).filter((e) => !had.has(e.id));
}
/// Delete with `act`, and put back what went.
async function remove(act) {
  const went = await trashed(act);
  return async () => {
    for (const e of went) await restore(e.id);
  };
}

export function putBack(entry) {
  return once(() => restore(entry.id), { text: `Put back ${entry.name}`, undo: false });
}

// ---- the project ----

export function editProject(p, { name, description, group }) {
  const now = { name: p.name, description: p.description ?? "", ...(group && { group: p.access.group }) };
  const next = { name, description, ...(group && { group }) };
  const set = async (to) => {
    await patch("", to);
    await loadProjects();
  };
  return change("Edit project", "Project saved", async () => {
    await set(next);
    return () => set(now);
  });
}

// ---- slides ----

export function removeSlides(slides) {
  const ids = slides.map((s) => s.id);
  const project = org.project;
  return change(`Remove ${these(slides)}`, `Moved ${these(slides)} to the trash`, async () => {
    const back = await remove(() => post("/slides/remove", { slides: ids }));
    for (const id of ids) forget(project, id);
    return back;
  });
}

/// Remove slides, and scans of public studies, in one go. A scan has no entry
/// in the trash: it is only listed here, and undoing lists it again.
export function removeImages(slides, scans) {
  if (!scans.length) return removeSlides(slides);
  const [ids, project] = [slides.map((s) => s.id), org.project];
  const what = [slides.length && slidesOf(slides.length), `${scans.length} scan${scans.length === 1 ? "" : "s"}`].filter(Boolean).join(" and ");
  const each = async (out) => {
    for (const dataset of new Set(scans.map((s) => s.of))) {
      await changeScans(project, dataset, scans.filter((s) => s.of === dataset).map((s) => s.key.replace(/^idc(-2)?:/, "")), out);
    }
  };
  return change(`Remove ${what}`, `Removed ${what}`, async () => {
    const back = ids.length ? await remove(() => post("/slides/remove", { slides: ids })) : async () => {};
    await each(true);
    for (const id of ids) forget(project, id);
    return async () => {
      await each(false);
      await back();
    };
  });
}

export function renameSlide(slide, name) {
  const [path, was] = [`/slides/${one(slide.id)}`, slide.name];
  return change(`Rename ${was}`, `Renamed to ${name}`, async () => {
    await patch(path, { name });
    return () => patch(path, { name: was });
  });
}

/// Put slides in a dataset, or with `out` take them out of it.
export function link(dataset, slides, out = false) {
  const ids = slides.filter((s) => (s.datasets ?? []).includes(dataset.id) === out).map((s) => s.id);
  const to = `/datasets/${one(dataset.id)}`;
  const [go, back] = out ? ["unlink", "link"] : ["link", "unlink"];
  const label = out ? `Take ${these(slides)} out of ${dataset.name}` : `Add ${these(slides)} to ${dataset.name}`;
  return change(label, out ? `Took ${these(slides)} out of ${dataset.name}` : `Added ${these(slides)} to ${dataset.name}`, async () => {
    if (ids.length) await post(`${to}/${go}`, { slides: ids });
    return async () => void (ids.length && (await post(`${to}/${back}`, { slides: ids })));
  });
}

/// Give `slides` the tags in `add` and take off those in `remove`.
export function tagSlides(slides, add, remove) {
  const ids = slides.map((s) => s.id);
  // By tag, whose slides change: only those change back.
  const has = (s, t) => (s.tags ?? []).some((x) => x.toLowerCase() === t.toLowerCase());
  const [given, taken] = [
    add.map((t) => [t, slides.filter((s) => !has(s, t)).map((s) => s.id)]),
    remove.map((t) => [t, slides.filter((s) => has(s, t)).map((s) => s.id)]),
  ];
  const fresh = add.filter((t) => !org.tags.some((x) => x.name.toLowerCase() === t.toLowerCase()));
  return change(`Tag ${these(slides)}`, `Tags saved on ${these(slides)}`, async () => {
    await post("/tags/apply", { slides: ids, add, remove });
    return async () => {
      for (const [t, on] of given) if (on.length) await post("/tags/apply", { slides: on, remove: [t] });
      for (const [t, on] of taken) if (on.length) await post("/tags/apply", { slides: on, add: [t] });
      // A tag made for this goes too.
      for (const t of await api(at("/tags"))) if (fresh.some((f) => f.toLowerCase() === t.name.toLowerCase()) && !t.slide_count) await drop(`/tags/${one(t.id)}`);
    };
  });
}

/// Set `slides` to `value` as their Case, or remove Case when `value` is blank.
export function setCase(slides, value) {
  const to = (value ?? "").trim();
  const plan = planCaseChange(slides, to);
  const label = to ? `Set case of ${these(slides)} to ${to}` : `Remove case from ${these(slides)}`;
  const text = to ? `Set case of ${these(slides)} to ${to}` : `Removed case from ${these(slides)}`;
  const run = async (steps) => {
    for (const s of steps) await post(s.path, s.body);
  };
  return change(label, text, async () => {
    await run(plan.forward);
    return () => run(plan.undo);
  });
}

// ---- datasets and tags ----

/// Make a dataset, with `slides` in it.
export function makeDataset(name, slides = []) {
  const ids = slides.map((s) => s.id);
  return change(`Make dataset ${name}`, ids.length ? `Made ${name} with ${slidesOf(ids.length)}` : `Made dataset ${name}`, async () => {
    const { id } = await post("/datasets", { name });
    if (ids.length) await post(`/datasets/${one(id)}/link`, { slides: ids });
    return () => drop(`/datasets/${one(id)}`);
  });
}

/// `kind` is "dataset" or "tag" here and below.
export function renameThing(kind, thing, name) {
  const path = `/${kind}s/${one(thing.id)}`;
  return change(`Rename ${thing.name}`, `Renamed to ${name}`, async () => {
    await patch(path, { name });
    return () => patch(path, { name: thing.name });
  });
}
export const deleteThing = (kind, thing) =>
  change(`Delete ${kind} ${thing.name}`, `Moved the ${kind} ${thing.name} to the trash; its slides stay`, () => remove(() => drop(`/${kind}s/${one(thing.id)}`)));

/// The project's slides `scope` shows: { kind: "all" | "unsorted" | "nopatient" },
/// { kind: "dataset", id } or { kind: "tag", name }.
export function inScope(slide, scope) {
  const within = slide.datasets ?? [];
  if (scope.kind === "dataset") return within.includes(scope.id);
  if (scope.kind === "tag") return (slide.tags ?? []).some((t) => t.toLowerCase() === scope.name.toLowerCase());
  if (scope.kind === "nopatient") return !slide.case;
  return scope.kind !== "unsorted" || !within.length;
}
