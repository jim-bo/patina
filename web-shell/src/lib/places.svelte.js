// The places the rail switches between (rule NAV-1 in docs/design.md), as in
// the Mac app: each with where it was left, so that switching closes nothing.
// A phone has them along the bottom of its pages, and in the viewer in the
// menu under the slide's name.
import { route, href, left } from "./router.svelte.js";
import { session, publicSite, seesBenchmarks } from "./session.svelte.js";
import { catalog } from "./catalog.svelte.js";
import { api } from "./api.js";

/// What waits for the person: GET /api/v1/my-work.
export const work = $state({ mine: null, error: null });

/// A public site hands out no cases.
export const hasWork = () => !!session.me && !publicSite();

export async function loadWork() {
  if (!hasWork()) return;
  try {
    work.mine = await api("/my-work");
    work.error = null;
  } catch (e) {
    work.error = String(e.message || e);
  }
}

/// `{ id, name, icon, about, to, now, count }`: `to` is null while there is
/// nothing to go to, and `about` then says why.
export function places() {
  const at = ["project", "patients"].includes(route.name) ? "projects" : route.name === "benchmarks" && !seesBenchmarks() ? "home" : route.name;
  const place = (id, name, icon, about, to, count = 0) => ({ id, name, icon, about, to, count, now: at === id });
  return [
    place("home", "Home", "home", "Carry on where you left off, projects and recent slides", href.home()),
    // From the project itself it goes on to all of them.
    place("projects", "Projects", "folders", "The open project, or all projects", at === "projects" ? href.projects() : (left.project ?? href.projects())),
    place("viewer", "Viewer", "scope", left.viewer ? "The open slide" : "Open a slide first", left.viewer),
    ...(catalog.data ? [place("catalog", "Catalog", "data", "Slides from public datasets", at === "catalog" ? href.catalog() : (left.catalog ?? href.catalog()))] : []),
    ...(hasWork() ? [place("work", "Work", "work", "Cases handed to you, and notes that mention you", href.work(), (work.mine?.counts?.open_cases ?? 0) + (work.mine?.mentions?.length ?? 0))] : []),
    ...(seesBenchmarks() ? [place("benchmarks", "Benchmarks", "bench", "How the methods did on images with a known answer", href.bench())] : []),
  ];
}
