// The guided demos a visitor can click through (docs/view-only.md, "Tours"):
// their slides, as read-only projects with the id `guide.<demo>`. All of it
// is static files, made by scripts/guides.py from guides/ when the site is
// deployed, so nothing is asked of R2 or the tile server.
//
//   /guides/tours/<demo>.json   the demo, its slides and prepared results
//   /guides/tours/images.json   the ids of every demo's images
//   /guides/packs/<image>.pack  a slide's tiles, all levels (src/packs.js)

import { list } from "./catalog.js";

const TOURS = "/guides/tours/";
const PROJECT = /^guide\.([a-z0-9][a-z0-9-]*)$/;

/** Stands for the address of a demo's slide, which has none of its own. */
export const GUIDE = "guide:";

export const isGuideProject = (id) => PROJECT.test(id);
export const guidePack = (image) => `guides/packs/${image}.pack`;

export const isGuideImage = async (env, image) => !!(await list(env, "images.json", TOURS))?.includes(image);

/** A demo as `catalogAnswer` takes a catalog page; null when there is none. */
export async function guideProject(env, id) {
  const m = id.match(PROJECT);
  const g = m && (await list(env, `${m[1]}.json`, TOURS));
  if (!g) return null;
  const dataset = { id, title: g.title, description: g.about, licence: "CC BY 4.0", citation: g.credit, pages: 1 };
  return { id, dataset, page: 0, slides: g.slides.map((s) => ({ image: s.image, name: s.name, case: null, fields: {} })) };
}

/** The static files as the part of an R2 bucket that src/packs.js reads. */
export const assetBucket = (env) => ({
  async get(key, { range } = {}) {
    const res = await env.ASSETS.fetch(new Request(`https://assets/${key}`));
    // Asked for a missing file, the assets may answer with a page.
    if (!res.ok || (res.headers.get("content-type") ?? "").includes("html")) return null;
    const all = await res.arrayBuffer();
    const part = range ? all.slice(range.offset, range.offset + range.length) : all;
    return { size: all.byteLength, arrayBuffer: async () => part };
  },
});
