// Putting slides of the data catalog in a person's own projects, while they
// go on with something else: which project they are filling, and what is on
// its way. Shown by parts/Adding.svelte on every page.
import { addSlides, loadProjects, ownProjects, projects } from "./projects.svelte.js";

const KEPT = "patina.filling";
const kept = () => { try { return sessionStorage.getItem(KEPT); } catch { return null; } };

const picked = $state({ id: kept() });

/// The project slides are being picked for, in this tab; null when none is,
/// or when it is gone.
export const filling = () => ownProjects().find((p) => p.id === picked.id) ?? null;

export function fill(id) {
  picked.id = id;
  try {
    if (id) sessionStorage.setItem(KEPT, id);
    else sessionStorage.removeItem(KEPT);
  } catch { /* private windows may keep nothing: it lasts until a reload */ }
}

/// Each: { key, project, name, slides: [{ image, name, state, id, error }],
/// since }. A slide's state is waiting, adding, added, existing or failed;
/// it is bare when its published outlines could not come with it.
export const jobs = $state([]);
let last = Promise.resolve();
let key = 0;

const LEFT = ["waiting", "adding"];
export const running = (job) => job.slides.some((s) => LEFT.includes(s.state));
export const only = (job, ...states) => job.slides.filter((s) => states.includes(s.state));
/// Slides on their way to a project, for its page to show before they are in.
export const coming = (project) => jobs.filter((j) => j.project === project).flatMap((j) => only(j, ...LEFT));
/// How many came to a project since this page was loaded.
export const arrived = (project) => jobs.filter((j) => j.project === project).reduce((n, j) => n + only(j, "added").length, 0);

/// Put `slides` ({ image, name }) in a project, after what is on its way.
export function add(project, slides) {
  for (const j of jobs.filter((j) => !running(j) && !only(j, "failed").length)) dismiss(j);
  jobs.push({
    key: ++key,
    project,
    name: projects.list.find((p) => p.id === project)?.name ?? "your project",
    slides: slides.map((s) => ({ ...s, state: "waiting", id: null, error: null })),
    since: null,
  });
  start(jobs.at(-1));
}

export function dismiss(job) {
  const i = jobs.findIndex((j) => j.key === job.key);
  if (i >= 0) jobs.splice(i, 1);
}

/// Leave out what has not begun; the slide being added still comes.
export function cancel(job) {
  job.slides = job.slides.filter((s) => s.state !== "waiting");
  if (!job.slides.length) dismiss(job);
}

/// Try the slides that could not be added once more.
export function retry(job) {
  for (const s of only(job, "failed")) Object.assign(s, { state: "waiting", error: null });
  start(job);
}

const start = (job) => (last = last.then(() => work(job)));

/// One slide a request: the server opens each file, which takes a second or
/// more, and so people see each one arrive.
async function work(job) {
  for (let s; (s = only(job, "waiting")[0]); ) {
    s.state = "adding";
    job.since = Date.now();
    try {
      const [r] = (await addSlides(job.project, [s.image])).slides;
      if (r?.id) Object.assign(s, { state: r.existing ? "existing" : "added", id: r.id, bare: !!r.outlines_missing });
      else Object.assign(s, { state: "failed", error: r?.error ?? "the server did not say why" });
    } catch (e) {
      Object.assign(s, { state: "failed", error: e.message });
    }
  }
  loadProjects();
}

addEventListener("beforeunload", (e) => {
  if (jobs.some(running)) e.preventDefault();
});
