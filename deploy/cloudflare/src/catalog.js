// The data catalog's slides on the view-only site (docs/view-only.md, "The
// catalog"). Nothing about them is published to R2: the lists are static
// files made at deploy time (scripts/catalog.py), and the viewer's requests
// are answered from those and from a slide's tile pack.
//
// To the viewer a page of a dataset is a read-only project, with the id
// `catalog.<dataset>.<page>`, and a slide's id is its image id.

import { outlines } from "./outlines.js";

const LISTS = "/catalog-data/";
const PROJECT = /^catalog\.([a-z0-9][a-z0-9-]*)\.(\d{1,4})$/;
/** Lists kept in one isolate. */
const KEEP = 64;
const lists = new Map();

/** For tests. */
export const forgetLists = () => lists.clear();

/** A list file, parsed; null when there is none. */
export async function list(env, name, folder = LISTS) {
  const path = folder + name;
  if (lists.has(path)) return lists.get(path);
  const res = await env.ASSETS.fetch(new Request(`https://assets${path}`));
  // Asked for a missing file, the assets may answer with a page.
  const found = res.ok && (res.headers.get("content-type") ?? "").includes("json") ? await res.json() : null;
  if (found) {
    if (lists.size >= KEEP) lists.delete(lists.keys().next().value);
    lists.set(path, found);
  }
  return found;
}

/** `{ dataset, page, uri }` of a catalog slide, or null when `image` is not
 * one this site may show. */
export async function catalogImage(env, image) {
  const at = (await list(env, `images/${image.slice(0, 2)}.json`))?.[image];
  return at ? { dataset: at[0], page: at[1], uri: at[2] } : null;
}

/** The dataset page behind a project id: `{ id, dataset, page, slides }`. */
export async function catalogProject(env, id) {
  const m = id.match(PROJECT);
  if (!m) return null;
  const slides = await list(env, `${m[1]}/${m[2]}.json`);
  const dataset = (await list(env, "datasets.json"))?.datasets.find((d) => d.id === m[1]);
  return slides && dataset ? { id, dataset, page: Number(m[2]), slides } : null;
}

/** Whether this is the address of a Xenium or Visium HD run: archives and
 * files to take from them (crates/patina-catalog/src/runs.rs). */
export const isRun = (uri) => /^https:.*\}$/.test(uri ?? "");

/** What a project of someone's own keeps of a catalog slide: `{ dataset, uri,
 * name, case, metadata, outlines }`; null when it is not one this site may
 * show. `outlines()` reads those published with it, as `catalogOutlines`. */
export async function catalogSource(env, image) {
  const at = await catalogImage(env, image);
  const p = at && (await catalogProject(env, `catalog.${at.dataset}.${at.page}`));
  const s = p?.slides.find((x) => x.image === image);
  if (!s) return null;
  return { dataset: at.dataset, uri: at.uri, name: s.name, case: s.case, metadata: facts(p, s), outlines: () => published(env, p, s) };
}

/** What a project of someone's own keeps of a dataset's scans: `{ set, scans }`,
 * the dataset with who to credit and its scans by series, as the server's
 * `ScanSet` has them; null when this site offers none of it. */
export async function catalogScans(env, id) {
  if (!/^[a-z0-9][a-z0-9-]*$/.test(id)) return null;
  const dataset = (await list(env, "datasets.json"))?.datasets.find((d) => d.id === id);
  const cases = dataset && (await list(env, `${id}/scans.json`));
  if (!cases) return null;
  const scans = Object.entries(cases).flatMap(([of, found]) => found.map(([series, modality, name, , images, kind = "idc"]) => [series, { key: `${kind}:${series}`, case: of, name, modality, images }]));
  return { set: { catalog: id, title: dataset.title, licence: dataset.licence, citation: dataset.citation || dataset.homepage || "" }, scans: new Map(scans) };
}

const ACCESS = { user: "", owner: "catalog", group: "catalog", level: "read-only", role: "member", admin: false };
const details = { created_by: "catalog", created_at: "2026-12-22T00:00:00Z", updated_at: "2026-12-22T00:00:00Z" };

function project(p) {
  return {
    id: p.id,
    name: p.dataset.pages > 1 ? `${p.dataset.title} (page ${p.page + 1} of ${p.dataset.pages})` : p.dataset.title,
    description: p.dataset.description,
    details,
    group: { id: 0, name: "catalog", description: "", level: "read-only" },
    owner: "catalog",
    access: ACCESS,
  };
}

/** What is known of a slide, and who to credit. */
function facts(p, s) {
  const all = { ...s.fields, Dataset: p.dataset.title, Licence: p.dataset.licence, Source: p.dataset.citation || p.dataset.homepage };
  return Object.fromEntries(Object.entries(all).filter(([, value]) => value));
}

function record(p, s) {
  const metadata = { ...(s.case && { Case: s.case }), ...facts(p, s) };
  return {
    id: s.image,
    name: s.name,
    description: "",
    uri: `/api/v1/images/${s.image}`,
    reader: null,
    series: null,
    pixel_size: null,
    pixel_size_overridden: false,
    channel_names: [],
    datasets: [],
    tags: [],
    metadata: Object.entries(metadata)
      .filter(([, value]) => value)
      .map(([key, value]) => ({ key, value, source: `catalog:${p.dataset.id}` })),
    annotation_counts: {},
    has_thumbnail: true,
    details,
  };
}

/** What the viewer asks about a catalog project or slide: a JSON value, or
 * undefined for "nothing yet" (204), or null when it is not here (404).
 * `rest` is the path after the project, such as `/slides/ID/display`. Info
 * and thumbnails are the Worker's, as they come from the tile pack. */
export function catalogAnswer(p, rest) {
  switch (rest) {
    case "":
      return project(p);
    case "/access":
      return ACCESS;
    case "/slides":
      return p.slides.map((s) => ({ id: s.image, name: s.name, uri: `/api/v1/images/${s.image}`, stain: s.fields.Stain }));
    case "/slides/query":
      return p.slides.map((s) => record(p, s));
    case "/phi":
      return p.slides.map((s) => ({ slide: s.image, name: s.name, phi: "public_source", set_by: "catalog", set_at: details.created_at }));
    case "/datasets":
    case "/tags":
    case "/workflows":
      return [];
  }
  const m = rest.match(/^\/slides\/([0-9a-f]{20})(?:\/(display|annotations|detections|notes|notes\/rev))?$/);
  const slide = m && p.slides.find((s) => s.image === m[1]);
  if (!slide) return null;
  switch (m[2]) {
    case undefined:
      return record(p, slide);
    case "display":
      return JSON_NULL;
    case "annotations":
      return { revision: 0, features: { type: "FeatureCollection", features: [] } };
    case "notes/rev":
      return { rev: 0 };
    default:
      return undefined;
  }
}

/** The outlines published with a catalog slide, as the viewer reads a
 * slide's annotations; undefined when it has none, null when they cannot be
 * read now. */
export async function catalogOutlines(env, p, rest) {
  const image = rest.match(/^\/slides\/([0-9a-f]{20})\/annotations$/)?.[1];
  const features = image && (await published(env, p, p.slides.find((s) => s.image === image)));
  return features && { revision: 1, features };
}

/** A slide's outlines as a FeatureCollection; undefined and null as above. */
async function published(env, p, slide) {
  const layer = slide?.outlines && (await list(env, `${p.dataset.id}/outlines.json`));
  return layer ? outlines(layer, slide) : undefined;
}

const MADE = { manual: "drawn by hand", semiautomatic: "drawn with software help", automatic: "made by software", unstated: "" };

/** The outlines published for a scan of the Imaging Data Commons, as the
 * server's `/api/v1/catalog/outlines/{scan}` gives them (`of_scan` in
 * crates/patina-catalog/src/outlines.rs; test/catalog.test.js holds both to
 * one answer). */
export async function scanOutlines(env, scan) {
  const rows = (await list(env, `outlines/${scan.slice(0, 2)}.json`))?.[scan] ?? [];
  const sets = rows.length ? await list(env, "outlines/sets.json") : {};
  const outlines = rows.map(([series, set, made, title]) => {
    const { name, note, software_note, doi, licence } = sets[set];
    const software = made === "automatic";
    const says = (software && software_note) || note;
    return { source: `idc:${series}`, set: name, made: MADE[made] ?? "drawn partly by hand, partly by software", software, ...(title && { title }), ...(says && { note: says }), doi, licence };
  });
  return { outlines };
}

/** `null` as the answer itself, not as "not here". */
export const JSON_NULL = Symbol("null");
