// Hash routes, so the server needs no rewrite rules:
//   #/                                  Home
//   #/projects/P                        a project's slides
//   #/projects/P/slides/S[?view=x,y,z]  the viewer
//   #/projects/P/studies/ST[?series=SE] the slice viewer, on a study in the
//                                       project's DICOM archive
//   #/catalog[/DATASET[?page=N]]        the data catalog's slides, on a
//                                       view-only site that shows them; N
//                                       from 1. Its filters are in the query
//                                       too: q, and a key per filter
//   #radiology=SOURCE[&slice=N][&window=W,L] the slice viewer on another series
//                                       source, such as idc:<CRDC series UUID>,
//                                       first showing slice N (from 0)
//                                       through the window W wide, centred on L
export const route = $state({ name: "home", project: null, slide: null, view: null, study: null, series: null, radiology: null, slice: null, window: null, dataset: null, page: 1, query: "" });

// The catalog's filters as last set, for the links back to it.
let datasetFilters = "";

function parse() {
  // Links made for the classic viewer (#project=P&slide=S&view=x,y,z), as
  // shared from patina.bio, open the same slide here.
  if (/^#project=/.test(location.hash)) {
    const q = new URLSearchParams(location.hash.slice(1));
    const p = q.get("project");
    const s = q.get("slide");
    const v = q.get("view");
    let to = "#/";
    if (p) to = `#/projects/${encodeURIComponent(p)}`;
    if (p && s) to += `/slides/${encodeURIComponent(s)}${v ? `?view=${v}` : ""}`;
    history.replaceState(null, "", location.pathname + location.search + to);
  }
  if (/^#radiology=/.test(location.hash)) {
    // #radiology=idc:<uuid>[&slice=N][&window=W,L]: N from 0 in patient
    // order; the window (width, centre) to start with, not the file's.
    const q = new URLSearchParams(location.hash.slice(1));
    route.radiology = q.get("radiology");
    const k = Number(q.get("slice"));
    route.slice = q.has("slice") && Number.isInteger(k) && k >= 0 ? k : null;
    const w = (q.get("window") || "").split(",").map(Number);
    route.window = w.length === 2 && w.every(Number.isFinite) && w[0] > 0 ? w : null;
    route.project = route.slide = route.study = route.series = route.view = null;
    route.name = "viewer";
    return;
  }
  route.radiology = null;
  route.slice = null;
  route.window = null;
  const [path, query] = location.hash.replace(/^#/, "").split("?");
  const parts = path.split("/").filter(Boolean).map(decodeURIComponent);
  const q = new URLSearchParams(query || "");
  // A page of a catalog dataset is a project to the viewer; its own page is
  // the catalog's.
  const asked = parts[0] === "projects" && !parts[2] ? catalogPage(parts[1]) : null;
  if (parts[0] === "catalog" || asked) {
    route.dataset = asked?.dataset ?? parts[1] ?? null;
    route.page = asked?.page ?? Math.max(1, Math.trunc(Number(q.get("page"))) || 1);
    route.query = query ?? "";
    if (!route.dataset) datasetFilters = route.query;
    route.project = route.slide = route.study = route.series = route.view = null;
    route.name = "catalog";
    return;
  }
  const view = (q.get("view") || "").split(",").map(Number);
  route.view = view.length === 3 && view.every(Number.isFinite) ? view : null;
  route.project = parts[0] === "projects" ? parts[1] ?? null : null;
  route.slide = parts[2] === "slides" ? parts[3] ?? null : null;
  route.study = parts[2] === "studies" ? parts[3] ?? null : null;
  route.series = route.study ? q.get("series") : null;
  route.name = route.slide || route.study ? "viewer" : route.project ? "project" : "home";
}

/// The dataset and page (from 1) behind a catalog project's id, else null.
export function catalogPage(project) {
  const m = project?.match(/^catalog\.([a-z0-9-]+)\.(\d+)$/);
  return m && { dataset: m[1], page: Number(m[2]) + 1 };
}

export const href = {
  home: () => "#/",
  catalog: (dataset, page = 1) =>
    dataset ? `#/catalog/${encodeURIComponent(dataset)}${page > 1 ? `?page=${page}` : ""}` : `#/catalog${datasetFilters ? `?${datasetFilters}` : ""}`,
  catalogSlide: (dataset, page, image) => `#/projects/catalog.${dataset}.${page - 1}/slides/${image}`,
  project: (p) => {
    const c = catalogPage(p);
    return c ? href.catalog(c.dataset, c.page) : `#/projects/${encodeURIComponent(p)}`;
  },
  slide: (p, s) => `#/projects/${encodeURIComponent(p)}/slides/${encodeURIComponent(s)}`,
  study: (p, st) => `#/projects/${encodeURIComponent(p)}/studies/${encodeURIComponent(st)}`,
};

/// The classic web viewer, drawn wholly in egui: /app/ is this shell, on a
/// Patina server and on a view-only site alike.
export const classicViewer = () => "/app/classic.html";

/// Keep the view in the address without a history entry per pan.
export function replaceView(view) {
  const base = location.hash.split("?")[0];
  const v = view.map((n, i) => (i < 2 ? Math.round(n) : Number(n.toPrecision(4)))).join(",");
  history.replaceState(null, "", `${location.pathname}${base}?view=${v}`);
}

/// Keep the catalog's filters in the address, without a history entry each.
export function replaceQuery(query) {
  const base = location.hash.split("?")[0];
  history.replaceState(null, "", `${location.pathname}${base}${query ? `?${query}` : ""}`);
  parse();
}

addEventListener("hashchange", parse);
parse();
