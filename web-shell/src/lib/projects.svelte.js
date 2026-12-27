// The projects a person can open: making and deleting one, and on a public
// site putting slides of the data catalog in it. Organising what is in one
// is in organise.svelte.js.
import { api } from "./api.js";
import { catalogPage, forget } from "./router.svelte.js";
import { publicSite, session } from "./session.svelte.js";

export const projects = $state({ list: [], error: null });

export async function loadProjects() {
  try {
    const list = await api("/projects");
    session.own = list.filter((p) => p.mine).map((p) => p.id);
    projects.list = [...list, ...projects.list.filter((p) => catalogPage(p.id))];
  } catch (e) {
    projects.error = String(e.message || e);
  }
}

/// A page of the data catalog is a project the list does not name.
export async function loadCatalogPage(id) {
  if (projects.list.some((p) => p.id === id)) return;
  const p = await api(`/projects/${encodeURIComponent(id)}`);
  projects.list = [...projects.list.filter((q) => q.id !== id), p];
}

export const ownProjects = () => projects.list.filter((p) => p.mine);

/// Make a project, in `group` where the person is in several; its id.
export async function createProject(name, group) {
  const p = await api("/projects", { method: "POST", body: { name, ...(group && { group }) } });
  // Shown at once; the list follows.
  const mine = publicSite();
  if (mine) session.own = [...session.own, p.id];
  projects.list = [{ ...p, name, ...(mine && { mine }) }, ...projects.list];
  loadProjects();
  return p.id;
}

export async function deleteProject(id) {
  await api(`/projects/${encodeURIComponent(id)}`, { method: "DELETE" });
  forget(id);
  await loadProjects();
}

/// Slides the server takes in one request.
export const AT_ONCE = 20;

/// Put catalog slides (one dataset's, by image id) in a person's project.
/// Resolves to the server's account of it, with each slide's new id.
export const addSlides = (project, images) =>
  api(`/projects/${encodeURIComponent(project)}/slides/from-catalog`, { method: "POST", body: { images } });

/// Scans the site takes in one request.
const SCANS_AT_ONCE = 500;
/// Put scans of a catalog dataset (by series id) in a person's project, or
/// with `out` take them out again. Resolves to how many came or went.
export async function changeScans(project, dataset, series, out = false) {
  let n = 0;
  for (let i = 0; i < series.length; i += SCANS_AT_ONCE) {
    const r = await api(`/projects/${encodeURIComponent(project)}/scans/${out ? "remove" : "from-catalog"}`, { method: "POST", body: { dataset, scans: series.slice(i, i + SCANS_AT_ONCE) } });
    n += r.changed;
  }
  return n;
}
