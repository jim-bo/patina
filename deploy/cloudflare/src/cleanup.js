// The daily clean-up that keeps R2 within its limits (docs/view-only.md,
// "Limits"): the zoomed-out packs within OVERVIEW_GB, and what is kept for
// close-ups (full packs and single tiles) within CLOSEUP_GB. What has been
// looked at least goes first. The site's own example slides are never
// deleted, nor counted.

const GB = 1e9;
/** Clean down to this share of a limit, so it is not at it again tomorrow. */
const DOWN_TO = 0.9;
/** R2 calls one run may make; the rest waits for tomorrow. */
const CALLS = 5000;

/** What to delete, least viewed first, to bring `items` ({ size, views })
 * within `limit` bytes. */
export function coldest(items, limit) {
  let total = items.reduce((n, i) => n + i.size, 0);
  if (total <= limit) return [];
  const out = [];
  for (const i of [...items].sort((a, b) => a.views - b.views || b.size - a.size)) {
    if (total <= limit * DOWN_TO) break;
    out.push(i);
    total -= i.size;
  }
  return out;
}

async function* listed(bucket, prefix, calls) {
  let cursor;
  do {
    if (calls.left-- <= 0) return;
    const page = await bucket.list({ prefix, cursor });
    yield* page.objects;
    cursor = page.truncated ? page.cursor : undefined;
  } while (cursor);
}

/** The packs of one kind, newest version of each slide; `old` are versions
 * that a newer one replaced. */
async function packs(bucket, kind, calls) {
  const now = new Map();
  const old = [];
  for await (const o of listed(bucket, `packs/${kind}/`, calls)) {
    const m = o.key.match(/^packs\/\w+\/(\d+)\/([0-9a-f]{20})\.pack$/);
    if (!m) continue;
    const p = { key: o.key, image: m[2], version: Number(m[1]), size: o.size };
    const had = now.get(p.image);
    if (had) old.push(had.version < p.version ? had : p);
    if (!had || had.version < p.version) now.set(p.image, p);
  }
  return { now: [...now.values()], old };
}

/** The Xenium runs, which nothing can make again when somebody asks
 * (cells.js). There are few. */
async function runs(bucket, calls) {
  const out = [];
  for await (const o of listed(bucket, "packs/cells/", calls)) out.push(o.key.match(/([0-9a-f]{20})\.cells$/)?.[1]);
  return out;
}

/** `keep`: the example slides' image ids. Returns what was done, for the
 * log. */
export async function cleanup({ bucket, ledger, keep, overviewGb, closeupGb }) {
  const calls = { left: CALLS };
  keep = new Set([...keep, ...(await runs(bucket, calls))]);
  const slides = await ledger.slides();
  const views = (image) => slides[image]?.[1] ?? 0;
  const count = (list) => list.filter((p) => !keep.has(p.image)).map((p) => ({ ...p, views: views(p.image) }));

  const overview = await packs(bucket, "overview", calls);
  const full = await packs(bucket, "full", calls);
  const single = Object.entries(slides)
    .filter(([image, [bytes]]) => bytes > 0 && !keep.has(image))
    .map(([image, [size, views]]) => ({ image, size, views, single: true }));

  const drop = [
    ...overview.old,
    ...full.old,
    ...coldest(count(overview.now), overviewGb * GB),
    ...coldest([...count(full.now), ...single], closeupGb * GB),
  ];
  const keys = drop.filter((d) => d.key).map((d) => d.key);
  for (let i = 0; i < keys.length && calls.left-- > 0; i += 1000) await bucket.delete(keys.slice(i, i + 1000));

  const emptied = [];
  for (const { image } of drop.filter((d) => d.single)) {
    // Every version's tiles: `tiles/` and `tiles-r2/`, `tiles-r3/`, ...
    const found = [];
    for (const prefix of await versionsHeld(bucket, calls)) {
      for await (const o of listed(bucket, `${prefix}${image}/`, calls)) found.push(o.key);
    }
    for (let i = 0; i < found.length && calls.left-- > 0; i += 1000) await bucket.delete(found.slice(i, i + 1000));
    // Out of calls part way: the books still count it, so it is first
    // again tomorrow.
    if (calls.left <= 0) break;
    emptied.push(image);
  }
  await ledger.cleaned(emptied);
  const sum = (l) => Math.round(l.reduce((n, i) => n + i.size, 0) / 1e6);
  return {
    overview_mb: sum(overview.now),
    closeup_mb: sum(full.now) + sum(single),
    deleted_packs: keys.length,
    deleted_slides_tiles: emptied.length,
  };
}

let prefixes = null;
async function versionsHeld(bucket, calls) {
  if (prefixes) return prefixes;
  calls.left--;
  const page = await bucket.list({ prefix: "tiles", delimiter: "/" });
  return (prefixes = page.delimitedPrefixes);
}
