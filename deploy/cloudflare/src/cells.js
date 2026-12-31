// The cells and gene counts of a Xenium or Visium HD run (docs/view-only.md,
// "Xenium and Visium HD runs"): one R2 object per run, written by
// `patina-server pack-tiles` beside its tile pack
// (crates/patina-server/src/cell_packs.rs describes the file).
//
//   packs/cells/<version>/<image>.cells
//
// Each part is gzipped in the file and passed on as it is, so a gene costs
// one range request and no work.

/** Raise it with a change to what the parts hold; then prepare the runs
 * again (scripts/prepare-xenium.mjs). */
export const CELLS = 1;
/** Read first: the whole header, also of a whole-transcriptome Visium HD run
 * (~18,000 genes). */
const FIRST = 128 * 1024;
/** Headers kept in one isolate. */
const KEEP = 64;
const MISSING_MS = 60_000;
const kept = new Map(); // image -> { pack, until }

/** For tests. */
export const forgetCells = () => kept.clear();

export const cellsKey = (image) => `packs/cells/${CELLS}/${image}.cells`;

/** Where a run's parts are: `{ key, etag, outlines, values, genes, counts }`,
 * each part as `[offset, length]`; null when the image has no cells. */
export async function openCells(bucket, image) {
  const had = kept.get(image);
  if (had && had.until > Date.now()) return had.pack;
  const pack = await read(bucket, cellsKey(image));
  if (kept.size >= KEEP) kept.delete(kept.keys().next().value);
  kept.set(image, { pack, until: pack ? Infinity : Date.now() + MISSING_MS });
  return pack;
}

async function read(bucket, key) {
  const obj = await bucket.get(key, { range: { offset: 0, length: FIRST } });
  if (!obj) return null;
  let bytes = new Uint8Array(await obj.arrayBuffer());
  if (String.fromCharCode(...bytes.subarray(0, 4)) !== "PCP1") throw new Error(`${key} does not hold a run's cells`);
  let at = 8 + new DataView(bytes.buffer, bytes.byteOffset).getUint32(4, true);
  if (at > bytes.length) bytes = new Uint8Array(await (await bucket.get(key, { range: { offset: 0, length: at } })).arrayBuffer());
  const header = JSON.parse(new TextDecoder().decode(bytes.subarray(8, at)));
  const part = (length) => {
    at += length;
    return [at - length, length];
  };
  const [outlines, values, genes] = [header.outlines, header.values, header.genes].map(part);
  return { key, etag: obj.etag, outlines, values, genes, counts: header.counts.map(part) };
}

/** Which part of a run's cells a request is for, `rest` being the path after
 * the project; null when it is for none. */
export function cellsPart(rest, search) {
  const m = rest.match(/^\/slides\/([0-9a-f]{20})\/(detections|genes(?:\/(\d{1,6}))?)$/);
  if (!m) return null;
  const [, image, what, gene] = m;
  if (what !== "detections") return { image, of: (p) => (gene === undefined ? p.genes : p.counts[Number(gene)]) };
  const part = search.get("part");
  // The viewer asks a read-only project for these two, and never for both
  // in one.
  return part === "outlines" || part === "values" ? { image, of: (p) => p[part] } : null;
}

/** The answer to it: undefined when the slide has no cells, null when it has
 * no such part. */
export async function cellsAnswer(request, bucket, { image, of }) {
  const pack = await openCells(bucket, image);
  if (!pack) return undefined;
  const part = of(pack);
  if (!part) return null;
  const headers = {
    "content-type": "application/octet-stream",
    // A run never changes at its source, but its preparation can.
    "cache-control": "public, max-age=3600",
    vary: "accept-encoding",
  };
  if (request.method === "HEAD") return new Response(null, { headers });
  const [offset, length] = part;
  const obj = await bucket.get(pack.key, { range: { offset, length }, ...(pack.etag ? { onlyIf: { etagMatches: pack.etag } } : {}) });
  if (!obj?.body) {
    kept.delete(image); // replaced since it was opened
    throw new Error("the cells of this run are being replaced; open the slide again");
  }
  const zip = /\bgzip\b/.test(request.headers.get("accept-encoding") ?? "");
  if (!zip) return new Response(obj.body.pipeThrough(new DecompressionStream("gzip")), { headers });
  // Already compressed: the runtime must not do it again.
  return new Response(obj.body, { headers: { ...headers, "content-encoding": "gzip" }, encodeBody: "manual" });
}
