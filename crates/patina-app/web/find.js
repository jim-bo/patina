// Finding a published slide or scan, for an agent on a view-only site
// (patina.bio): the showcase projects, the scans beside them, and the data
// catalog's lists. patina.js offers both tools beside the viewer's; the
// site's front page, which has no viewer, offers find_slides alone.

const MOST = 50;

export const FIND = {
  name: "find_slides",
  title: "Find slides and scans",
  description:
    "Find public pathology slides and CT, MRI or PET scans on this site, by words such as an organ, a stain, a disease or a case. " +
    "Without dataset it searches the examples (picked slides and scans, many with published outlines or cells) and the data catalog's datasets, and gives everything when there is no query. " +
    "With dataset (an id from the first answer) it lists that dataset's slides, a page at a time. " +
    "Datasets under desktop_app_only don't open on this site: their link says why and how to get them. " +
    "Open one with open_slide or, where that tool is not offered, by going to its link: the viewer there has tools to move, zoom, change channels, compare and read what is shown.",
  inputSchema: {
    type: "object",
    properties: {
      query: { type: "string", description: "Words to look for; what has the most of them comes back" },
      dataset: { type: "string", description: "List this catalog dataset's slides" },
      limit: { type: "integer", minimum: 1, maximum: MOST, description: "Most datasets or slides to return (default 20)" },
      offset: { type: "integer", minimum: 0, description: "Datasets or slides to skip" },
    },
  },
  annotations: { readOnlyHint: true },
};

export const OPEN = {
  name: "open_slide",
  title: "Open a slide or scan",
  description:
    "Open a slide (project and slide) or a scan, as find_slides lists them, on the person's screen. " +
    "Unless they let you move their screen, a card asks them first and this waits up to 50 seconds for the answer, so tell them to look at Patina. moved: false means that nothing opened.",
  inputSchema: {
    type: "object",
    properties: {
      project: { type: "string", description: "The slide's project; the open one if left out" },
      slide: { type: "string", description: "The slide's id" },
      scan: { type: "string", description: "Or a scan, idc:<UUID>" },
    },
  },
  annotations: { readOnlyHint: false },
};

export const INSTRUCTIONS =
  "Patina is a viewer for cancer imaging: pathology slides and radiology scans. This site shows public ones to anyone, and nothing can be changed or saved here. " +
  "find_slides finds something to look at and open_slide opens it. " +
  "Coordinates are level-0 slide pixels (x right, y down); state_get gives the slide's size, pixel size and the region on screen. " +
  "view_set moves the view and screenshot looks; with region, screenshot sees a part of the slide without moving the person's view. " +
  "The person's screen is theirs: until they choose Keep following, opening something puts a card on their screen and waits for their answer, and view_set only draws a box where you are looking (moved: false). " +
  "The series_* tools read a scan slice by slice; outlines you give series_marks are not saved.";

const read = (path) => fetch(path).then((r) => (r.ok && (r.headers.get("content-type") ?? "").includes("json") ? r.json() : Promise.reject(new Error(`could not read ${path} (${r.status})`))));

/// Kept once read; asked again after a failure.
const kept = new Map();
function once(key, f) {
  if (!kept.has(key)) {
    const p = f();
    kept.set(key, p);
    p.catch(() => kept.delete(key));
  }
  return kept.get(key);
}

/// Where a slide or scan opens.
export function link({ project, slide, scan }) {
  const what = scan ? `scans/${encodeURIComponent(scan.replace(/^idc:/, ""))}` : `slides/${encodeURIComponent(slide)}`;
  return `${location.origin}/app/#/projects/${encodeURIComponent(project)}/${what}`;
}

const studies = () => once("studies", async () => (await read("/radiology/studies.json")).studies ?? []);

const scans = async () =>
  (await studies().catch(() => [])).flatMap((st) =>
    st.series.map((s) => ({
      kind: "scan",
      name: `${st.title}: ${s.label}`,
      description: st.description,
      project: st.project,
      scan: `idc:${s.id}`,
      open: { source: `idc:${s.id}`, index: `/radiology/${s.id}.json`, ...(s.slice != null && { slice: s.slice }) },
    })),
  );

/// The site's scan with this key, and what series.open takes for it.
export const scan = async (key) => (await scans()).find((s) => s.scan === key) ?? null;

const examples = () =>
  once("examples", async () => {
    const projects = await read("/api/v1/projects");
    const slides = await Promise.all(
      projects.map(async (p) =>
        (await read(`/api/v1/projects/${encodeURIComponent(p.id)}/slides`)).map((s) => ({
          kind: "slide",
          name: `${p.name}: ${s.name}`,
          description: p.description,
          project: p.id,
          slide: String(s.id),
        })),
      ),
    );
    return [...slides.flat(), ...(await scans())];
  });

/// The `items` with the most of the query's words in `text(item)`.
function best(items, query, text) {
  const words = [...new Set((query ?? "").toLowerCase().split(/[\s,]+/).filter(Boolean))];
  if (!words.length) return { found: items, all: true };
  const scored = items.map((item) => {
    const t = text(item).toLowerCase();
    return { item, n: words.filter((w) => t.includes(w)).length };
  });
  const most = scored.reduce((m, s) => Math.max(m, s.n), 0);
  return { found: most ? scored.filter((s) => s.n === most).map((s) => s.item) : [], all: most === words.length };
}

const SOME = "Nothing has every word; these have the most of them.";

/// A dataset whose slides open only in the desktop app, and its page here.
const elsewhere = (d) => ({
  dataset: d.id,
  title: d.title,
  slides: d.slides,
  bytes: d.bytes,
  organs: d.organs,
  stains: d.stains,
  licence: d.licence,
  opens: d.needs === "download" ? "only in the Patina desktop app, after a download" : "only in the Patina desktop app",
  link: `${location.origin}/app/#/catalog/${encodeURIComponent(d.id)}`,
});

export async function findSlides({ query, dataset, limit = 20, offset = 0 } = {}) {
  limit = Math.min(MOST, Math.max(1, Math.trunc(limit) || 20));
  offset = Math.max(0, Math.trunc(offset) || 0);
  // A Patina server has no such lists, only projects.
  const catalog = await once("catalog", () => read("/catalog-data/datasets.json")).catch(() => ({ page: 60, datasets: [] }));
  if (dataset) {
    const d = catalog.datasets.find((d) => d.id === dataset);
    const away = !d && catalog.elsewhere?.find((d) => d.id === dataset);
    if (away) return { ...elsewhere(away), description: away.description, citation: away.citation, homepage: away.homepage };
    if (!d) throw new Error(`there is no dataset ${dataset}; find_slides without dataset lists them`);
    const rows = await once(`slides ${dataset}`, async () => {
      const r = await fetch(`/catalog-data/${encodeURIComponent(dataset)}/all.tsv`);
      if (!r.ok) throw new Error(`the slides of ${dataset} could not be read (${r.status})`);
      const [head, ...lines] = (await r.text()).trimEnd().split("\n");
      const names = head.split("\t");
      // Its project in the viewer is a page of the list.
      return lines.map((l, i) => ({ at: i, ...Object.fromEntries(l.split("\t").map((v, k) => [names[k], v])) }));
    });
    const { found, all } = best(rows, query, (r) => [r.case, r.slide, r.stain, r.organ, r.stains, r.organs, r.marks].join(" "));
    return {
      dataset: d.id,
      title: d.title,
      licence: d.licence,
      citation: d.citation,
      total: found.length,
      ...(!all && found.length && { note: SOME }),
      slides: found.slice(offset, offset + limit).map((r) => {
        const at = { project: `catalog.${d.id}.${Math.floor(r.at / catalog.page)}`, slide: r.image };
        const known = { name: r.slide, case: r.case, stain: r.stain, organ: r.organ, marks: r.marks };
        return { ...Object.fromEntries(Object.entries(known).filter(([, v]) => v)), ...at, link: link(at) };
      }),
    };
  }
  const picked = best(await examples(), query, (e) => `${e.kind} ${e.name} ${e.description}`);
  const words = (d) => [d.id, d.title, d.description, ...d.organs, ...d.stains, ...d.modalities, ...d.contents].join(" ");
  const sets = best(catalog.datasets, query, words);
  const away = best(catalog.elsewhere ?? [], query, words);
  // One list may hold every word where the other holds some.
  const shown = (list) => (list.all || !(picked.all || sets.all) ? list.found : []);
  const datasets = shown(sets);
  return {
    ...(!picked.all && !sets.all && { note: picked.found.length || sets.found.length || away.found.length ? SOME : "Nothing here has any of these words." }),
    examples: shown(picked).slice(0, MOST).map(({ open, ...e }) => ({ ...e, link: link(e) })),
    datasets: datasets.slice(offset, offset + limit).map((d) => ({ dataset: d.id, title: d.title, slides: d.slides, organs: d.organs, stains: d.stains, contents: d.contents, licence: d.licence })),
    datasets_total: datasets.length,
    // These can't be opened here; with no query there is only their number.
    ...(query && shown(away).length && { desktop_app_only: shown(away).slice(0, limit).map(elsewhere) }),
    desktop_app_only_total: shown(away).length,
  };
}

/// Offer find_slides alone, on a page without the viewer.
export const offer = (modelContext) => modelContext.registerTool({ ...FIND, execute: async (args) => findSlides(args ?? {}).then(JSON.stringify, (e) => `Failed: ${e?.message || e}`) });
