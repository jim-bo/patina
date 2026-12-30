// The data catalog on a view-only site: static lists made when the site was
// deployed (deploy/cloudflare/scripts/catalog.py). A Patina server has none,
// and then nothing about the catalog shows.
import { publicSite } from "./session.svelte.js";

const LISTS = "/catalog-data/";

/// `data`: `{ page, slides, datasets }`, null while unknown or absent; `read`
/// says that the answer is in.
export const catalog = $state({ data: null, asked: false, read: false });

export async function loadCatalog() {
  if (catalog.asked || !publicSite()) return;
  catalog.asked = true;
  catalog.data = await list("datasets.json").catch(() => null);
  catalog.read = true;
}

/// A list file; throws when it is not there.
export async function list(path) {
  const r = await fetch(LISTS + path);
  if (!r.ok || !(r.headers.get("content-type") ?? "").includes("json")) throw new Error("this list is not on this site");
  return r.json();
}

/// Every slide of a dataset in short, in page order.
export async function allSlides(dataset) {
  const r = await fetch(`${LISTS}${encodeURIComponent(dataset)}/all.tsv`);
  if (!r.ok) throw new Error("the slide list could not be read");
  const [head, ...rows] = (await r.text()).trimEnd().split("\n");
  const names = head.split("\t");
  return rows.map((l) => Object.fromEntries(l.split("\t").map((v, i) => [names[i], v])));
}

export const KIND = { CT: "CT", MR: "MRI", PET: "PET" };

/// The scans this site offers of the patients of `images` (image ids of one
/// dataset): `{ dataset, patients: [{ case, scans }] }`, in the order of the
/// slides. A scan is `{ series, kind, name, part, images }`.
export async function scansOf(images) {
  const at = await Promise.all(images.map(async (i) => (await list(`images/${i.slice(0, 2)}.json`))[i]));
  const dataset = at.find(Boolean)?.[0];
  const known = (catalog.data ?? (await list("datasets.json"))).datasets.find((d) => d.id === dataset);
  if (!known?.scans?.length) return { dataset, patients: [] };
  const pages = [...new Set(at.filter(Boolean).map((a) => a[1]))];
  const [found, ...slides] = await Promise.all([list(`${dataset}/scans.json`), ...pages.map((p) => list(`${dataset}/${p}.json`))]);
  const cases = new Map(slides.flat().map((s) => [s.image, s.case]));
  return {
    dataset,
    patients: [...new Set(images.map((i) => cases.get(i)))]
      .filter((c) => found[c])
      .map((c) => ({ case: c, scans: found[c].map(([series, kind, name, part, n]) => ({ series, kind: KIND[kind] ?? kind, name, part, images: n })) })),
  };
}

/// Whether the catalog lists the slide with this image id.
export async function inCatalog(image) {
  const ids = await list(`images/${image.slice(0, 2)}.json`).catch(() => ({}));
  return image in ids;
}

export const cover = (image) => `/api/v1/images/${image}/thumbnail`;
