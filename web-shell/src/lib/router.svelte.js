// Hash routes, so the server needs no rewrite rules:
//   #/                                  Home
//   #/projects                          every project
//   #/patients[/list]                   what is known of the patients of all
//                                       projects, or a row for each
//   #/projects/P                        a project's slides
//   #/projects/P/summary                what is known of its patients
//   #/projects/P/patients[/ID[?study=D]] the patients, or one of them; D is
//                                       the catalog dataset, if there is one
//   #/projects/P/slides/S[?view=x,y,z]  the viewer
//          [?note=ID]                 with this note shown
//          [?check]                   with what a workflow asks about it
//          [?gene=NAME]               with its cells coloured by this gene,
//                                       on a view-only site
//          [?channels=N:RRGGBB,...]   with these channels showing (N from 0)
//                                       in these colours, on a view-only site
//          [?with=SCAN]               with a scan beside it: study:ST or
//                                       idc:UUID, as below, or compared with
//                                       another slide: slide:ID
//          [&beside=x,y,z][&link=HOW]  that slide's own view, and how the two
//                                       move together (see compare.link)
//   #/projects/P/studies/ST[?series=SE] the slice viewer, on a study in the
//                                       project's DICOM archive. Takes slice
//                                       and window as below
//   #/projects/P/scans/UUID[?slice=N][&window=W,L] the slice viewer on a
//                                       series of the Imaging Data Commons,
//                                       first showing slice N (from 0)
//                                       through the window W wide, centred on
//                                       L. Both follow what is on screen, the
//                                       window once it was changed
//   #/catalog[/DATASET[?page=N]]        the data catalog's slides, on a
//                                       view-only site that shows them; N
//                                       from 1. Its filters are in the query
//                                       too: q, and a key per filter
//   #/tours/ID                          a guided demo to click through, on a
//                                       view-only site; goes to its slide
//   #/work                              the cases handed to you
//   #/benchmarks[?type=T][&by=organ]    how the methods did on images with a
//                                       known answer; T is a kind of image
//   #/benchmarks/TASK[?organ=O]         one task's results, on one organ
//   #/people[/ID]                       your groups, and who is in one
//   #radiology=idc:UUID[&slice=N][&window=W,L] the same series, without
//                                       saying which project it is in
export const route = $state({
  name: "home",
  /// How many addresses were gone to. One that asks for what the last one
  /// did, after something else was chosen here, is followed again.
  visit: 0,
  project: null,
  slide: null,
  view: null,
  /// The note asked for, on the slide.
  note: null,
  /// Whether to show what a workflow asks a person about the slide.
  check: false,
  /// The gene to colour the cells by, or several with commas between.
  gene: null,
  /// The channels to show, each with its colour: "0:0000ff,3:ff0000".
  channels: null,
  /// The scan shown, alone or beside the slide: study:<UID> in the
  /// project's archive, or idc:<CRDC series UUID> (or idc-nc:, idc-2:).
  scan: null,
  /// The slide that a link compares this one with, until it is there.
  compare: null,
  /// That slide's view, and how the two move together.
  compareAt: { view: null, link: null },
  series: null,
  /// The project page's tab, and the patient whose page it is.
  tab: "images",
  patient: null,
  study: "",
  slice: null,
  window: null,
  dataset: null,
  /// The guided demo asked for.
  tour: null,
  page: 1,
  /// On Benchmarks: the task, the kind of image, the table and the organ.
  bench: {},
  /// The group whose people are shown, by its number.
  group: null,
  /// The catalog's query, as written.
  query: "",
  /// The address of the catalog's list that the slide on screen was opened
  /// from, with its filters. Kept in the history entry, so it is still there
  /// after a reload and after Back.
  list: null,
});

/// In place of a project: all that the person may see.
export const ALL = "*";

/// Where each place was left, for the rail to go back to: the addresses of
/// the open project, the open image (with its view) and the catalog's page.
export const left = $state({ project: null, viewer: null, catalog: null });

/// Forget a project that is gone, or one slide of it.
export function forget(project, slide = null) {
  const page = href.project(project);
  if (!slide && (left.project === page || left.project?.startsWith(`${page}/`))) left.project = null;
  const gone = slide ? href.slide(project, slide) : `${href.project(project)}/`;
  if (slide ? left.viewer?.split("?")[0] === gone : left.viewer?.startsWith(gone)) left.viewer = null;
}

// The catalog's filters as last set, for the links back to it.
let datasetFilters = "";

/// A link's slice and window: N from 0 in patient order; the window
/// (width, centre) to start with, not the file's.
function sliceOf(q) {
  const k = Number(q.get("slice"));
  route.slice = q.has("slice") && Number.isInteger(k) && k >= 0 ? k : null;
  const w = (q.get("window") || "").split(",").map(Number);
  route.window = w.length === 2 && w.every(Number.isFinite) && w[0] > 0 ? w : null;
}

/// The slide that an address compares its own with (`with=slide:ID`).
const besideSlide = (q) => q.get("with")?.match(/^slide:(.+)$/)?.[1] ?? null;

/// An address's `x,y,zoom`, or null.
function viewOf(text) {
  const view = (text || "").split(",").map(Number);
  return view.length === 3 && view.every(Number.isFinite) ? view : null;
}

function parse() {
  route.visit++;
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
    const q = new URLSearchParams(location.hash.slice(1));
    route.scan = q.get("radiology");
    sliceOf(q);
    route.project = route.slide = route.series = route.view = route.note = route.compare = null;
    route.name = "viewer";
    return;
  }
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
    route.project = route.slide = route.scan = route.series = route.view = route.note = route.compare = null;
    route.name = "catalog";
    return;
  }
  route.list = history.state?.list ?? null;
  route.view = viewOf(q.get("view"));
  route.project = parts[0] === "projects" ? parts[1] ?? null : null;
  route.slide = parts[2] === "slides" ? parts[3] ?? null : null;
  route.scan =
    parts[2] === "studies" && parts[3] ? `study:${parts[3]}`
    : parts[2] === "scans" && parts[3] ? (parts[3].includes(":") ? parts[3] : `idc:${parts[3]}`)
    : route.slide && !besideSlide(q) ? q.get("with") : null;
  route.compare = route.slide ? besideSlide(q) : null;
  route.compareAt = { view: viewOf(q.get("beside")), link: q.get("link") };
  route.tab = parts[0] === "patients" ? (parts[1] === "list" ? "patients" : "summary") : ["summary", "patients"].includes(parts[2]) ? parts[2] : "images";
  route.patient = parts[2] === "patients" ? parts[3] ?? null : null;
  route.study = route.patient ? q.get("study") ?? "" : "";
  // A demo's slides are a project too, whose page is the demo.
  route.tour = parts[0] === "tours" ? (parts[1] ?? null) : route.project && !parts[2] ? (route.project.match(/^guide\.(.+)$/)?.[1] ?? null) : null;
  route.note = route.slide ? q.get("note") : null;
  route.check = !!route.slide && q.has("check");
  route.gene = route.slide ? q.get("gene") : null;
  route.channels = route.slide ? q.get("channels") : null;
  route.series = route.slide ? null : q.get("series");
  sliceOf(q);
  route.bench = parts[0] === "benchmarks" ? { task: parts[1] ?? null, type: q.get("type"), by: q.get("by"), organ: q.get("organ") } : {};
  const group = parts[0] === "people" ? Number(parts[1]) : NaN;
  route.group = Number.isInteger(group) ? group : null;
  route.name = route.slide || route.scan ? "viewer" : route.tour ? "tour" : route.project ? "project" : ["projects", "patients", "work", "people", "benchmarks"].includes(parts[0]) ? parts[0] : "home";
}

/// The dataset and page (from 1) behind a catalog project's id, else null.
export function catalogPage(project) {
  const m = project?.match(/^catalog\.([a-z0-9-]+)\.(\d+)$/);
  return m && { dataset: m[1], page: Number(m[2]) + 1 };
}

export const href = {
  home: () => "#/",
  projects: () => "#/projects",
  work: () => "#/work",
  /// `at`: type, by or organ, as in the address.
  bench: (task = null, at = {}) => {
    const q = new URLSearchParams(Object.entries(at).filter(([, v]) => v));
    return `#/benchmarks${task ? `/${task}` : ""}${q.size ? `?${q}` : ""}`;
  },
  group: (id) => (id == null ? "#/people" : `#/people/${id}`),
  tour: (id) => `#/tours/${encodeURIComponent(id)}`,
  /// `query`: filters to start the dataset with, which lists all its pages.
  catalog: (dataset, page = 1, query = "") =>
    dataset ? `#/catalog/${encodeURIComponent(dataset)}${query ? `?${query}` : page > 1 ? `?page=${page}` : ""}` : `#/catalog${datasetFilters ? `?${datasetFilters}` : ""}`,
  catalogSlide: (dataset, page, image) => `#/projects/catalog.${dataset}.${page - 1}/slides/${image}`,
  project: (p) => {
    const c = catalogPage(p);
    if (c && p === route.project && route.list) return route.list;
    return c ? href.catalog(c.dataset, c.page) : `#/projects/${encodeURIComponent(p)}`;
  },
  tab: (p, tab) => (p === ALL ? `#/patients${tab === "patients" ? "/list" : ""}` : tab === "images" ? href.project(p) : `#/projects/${encodeURIComponent(p)}/${tab}`),
  /// A patient's page, in the project `p`.
  patient: (p, { id, study }) => `${href.tab(p, "patients")}/${encodeURIComponent(id)}${study ? `?study=${encodeURIComponent(study)}` : ""}`,
  slide: (p, s) => `#/projects/${encodeURIComponent(p)}/slides/${encodeURIComponent(s)}`,
  note: (p, s, n) => `${href.slide(p, s)}?note=${encodeURIComponent(n)}`,
  /// A slide with what a workflow asks about it, or a scan, which shows that
  /// by itself.
  check: (p, id) => (id.startsWith("study:") ? href.unit(p, id) : `${href.slide(p, id)}?check`),
  /// A scan by its key: study:<UID>, idc:<UUID>, or idc-nc: and idc-2: for
  /// the Imaging Data Commons' other buckets.
  scan: (p, key) => {
    const [kind, id] = [key.slice(0, key.indexOf(":")), key.slice(key.indexOf(":") + 1)];
    return `#/projects/${encodeURIComponent(p)}/${kind === "study" ? "studies" : "scans"}/${kind === "study" || kind === "idc" ? encodeURIComponent(id) : key}`;
  },
  /// What a workflow works through: a slide, or a CT series of the archive
  /// by its id there, study:<UID>/<series UID>.
  unit: (p, id) => {
    const [study, series] = id.startsWith("study:") ? id.split("/") : [];
    return series ? `${href.scan(p, study)}?series=${encodeURIComponent(series)}` : href.slide(p, id);
  },
  beside: (p, s, scan) => `${href.slide(p, s)}?with=${encodeURIComponent(scan)}`,
};

/// The classic web viewer, drawn wholly in egui: /app/ is this shell, on a
/// Patina server and on a view-only site alike.
export const classicViewer = () => "/app/classic.html";

/// The address in two: where, and what of it. A link to a scan alone is all
/// query.
function inTwo() {
  if (location.hash.startsWith("#radiology=")) return ["#", location.hash.slice(1), ""];
  const [base, query = ""] = location.hash.split("?");
  return [base, query, "?"];
}

/// A view for the address: no more digits than can be told apart.
const written = (view) => view.map((n, i) => (i < 2 ? Math.round(n) : Number(n.toPrecision(4)))).join(",");

/// Keep the view in the address without a history entry per pan.
export const replaceView = (view) => replaceShown({ view: written(view), note: null, check: null });

/// Genes for the address, with the commas between them left as they are.
const genes = (names) => names.split(",").map(encodeURIComponent).join(",");

/// Keep the genes that the cells are coloured by in the address, or none.
export const replaceGene = (gene) => replaceShown({ gene: gene && genes(gene) });
/// Keep the channels that show in the address, or none.
export const replaceChannels = (channels) => replaceShown({ channels });
/// Keep the slide that this one is compared with in the address, its view
/// and how the two are linked, or none.
export const replaceCompare = (slide, view = null, link = null) =>
  replaceShown({ with: slide && encodeURIComponent(`slide:${slide}`), beside: slide && view && written(view), link: slide && link !== "off" ? link : null });
/// Keep the slice shown of a scan in the address, and the window ([width,
/// centre]) if it was changed. `series`: which of a study's.
export const replaceSlice = ({ slice, window, series = null }) =>
  replaceShown({ series, slice: String(slice), window: window && window.map((n) => Number(n.toPrecision(6))).join(",") });

/// What is on screen of the image, which the address follows: its parts in
/// the order they are written in.
const SHOWN = ["series", "slice", "window", "with", "beside", "link", "view", "gene", "channels"];

/// Put `values` in the address, or take out those that are null.
function replaceShown(values) {
  // Another image was just asked for, and `hashchange` has yet to say so:
  // this is of the one before, and must not hide that.
  if (image() !== shown?.image) return;
  const [base, query, mark] = inTwo();
  // The commas stay as they are: people read and shorten these.
  const parts = query.split("&").filter((p) => p && !(p.split("=")[0] in values));
  for (const [key, value] of Object.entries(values)) if (value) parts.push(`${key}=${value}`);
  const at = (p) => SHOWN.indexOf(p.split("=")[0]);
  parts.sort((a, b) => at(a) - at(b));
  history.replaceState(history.state, "", `${location.pathname}${base}${parts.length ? mark + parts.join("&") : ""}`);
  seen();
}

/// Go to `to` (from `href`).
export const go = (to) => (location.hash = to.replace(/^#/, ""));

/// The same place under another address, without a history entry.
export function readdress(to) {
  history.replaceState(route.list ? { list: route.list } : null, "", location.pathname + location.search + to);
  parse();
  seen();
}

/// Keep the catalog's filters in the address, without a history entry each.
export function replaceQuery(query) {
  const base = location.hash.split("?")[0];
  history.replaceState(null, "", `${location.pathname}${base}${query ? `?${query}` : ""}`);
  parse();
  seen();
}

/// The task the viewer is in (Look, Annotate, ...) is part of where you
/// are, so Back returns to it. It is kept in the history entry, not in the
/// address: a link opens a slide, not somebody's task.
let restore = () => {};
export const onTask = (f) => (restore = f);

/// A person went from one task to another, or opened a task's tray on a phone.
export function pushTask(from, to, fromSheet, toSheet) {
  history.replaceState(
    { ...history.state, task: from, ...(fromSheet !== undefined && { sheet: fromSheet }) },
    "",
  );
  history.pushState(
    {
      task: to,
      ...(toSheet !== undefined && { sheet: toSheet }),
      ...(route.list && { list: route.list }),
    },
    "",
  );
}

/// Which image is on screen: the address without what is shown of it, or
/// the slide compared with, which comes and goes with the task.
function image() {
  const [base, query] = inTwo();
  const q = new URLSearchParams(query);
  for (const key of ["view", "slice", "window", "beside", "link"]) q.delete(key);
  if (besideSlide(q)) q.delete("with");
  return `${base}?${q}`;
}
let shown = null;

addEventListener("popstate", (e) => {
  const task = e.state?.task;
  if (!task) return;
  // Only the task (or phone tray) changes: the slide stays where it is now,
  // not where it was when the task was left.
  const here = image() === shown?.image;
  if (here) history.replaceState(e.state, "", shown.address);
  // A tray that was put away by hand leaves nothing to undo: go on back.
  if (restore(task, e.state?.sheet) === false && here) history.back();
});
addEventListener("hashchange", () => {
  // A sign-in link pasted into the open tab: only a fresh page uses its code.
  if (location.hash.startsWith("#sign-in=")) return location.reload();
  if (shown && location.pathname + location.search + location.hash === shown.address) return;
  const before = { dataset: route.dataset ?? catalogPage(route.project)?.dataset, list: route.name === "catalog" ? shown.address.slice(shown.address.indexOf("#")) : route.list };
  parse();
  // A slide opened from the catalog's list, or from one that was.
  if (!route.list && before.list && route.slide && catalogPage(route.project)?.dataset === before.dataset) {
    route.list = before.list;
    history.replaceState({ ...history.state, list: route.list }, "");
  }
  seen();
});
/// Remember what the address says now.
function seen() {
  shown = { image: image(), address: location.pathname + location.search + location.hash };
  if (route.name === "viewer") left.viewer = location.hash;
  if (route.name === "catalog") left.catalog = location.hash;
  if (route.project && !catalogPage(route.project) && !route.project.startsWith("guide.")) left.project = route.name === "project" ? location.hash : href.project(route.project);
}
parse();
seen();
