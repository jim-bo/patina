// The data catalog on a view-only site: static lists made when the site was
// deployed (deploy/cloudflare/scripts/catalog.py). A Patina server has none,
// and then nothing about the catalog shows.
import { viewOnly } from "./session.svelte.js";

const LISTS = "/catalog-data/";

/// `{ page, slides, datasets }` once read; null while unknown or absent.
export const catalog = $state({ data: null, asked: false });

export async function loadCatalog() {
  if (catalog.asked || !viewOnly()) return;
  catalog.asked = true;
  catalog.data = await list("datasets.json").catch(() => null);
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

export const cover = (image) => `/api/v1/images/${image}/thumbnail`;
