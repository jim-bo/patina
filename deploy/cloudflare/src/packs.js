// Tile packs (docs/view-only.md, "Tile packs"): one R2 object per slide
// with its tiles, written by `patina-server pack-tiles`
// (crates/patina-server/src/packs.rs describes the format).
//
//   packs/overview/<renderer>/<image>.pack   the zoomed-out levels
//   packs/full/<renderer>/<image>.pack       every level, for popular slides

const ENTRY = 12;
/** Read first: the header and, for most packs, the whole index. */
const FIRST = 64 * 1024;
/** Packs up to this size are read whole and kept: a zoomed-out view of a
 * slide with small tiles is over a hundred of them. */
const WHOLE = 8 * 1024 * 1024;
/** Bytes of packs kept in one isolate (it has 128 MB in all). */
const KEEP = 40 * 1024 * 1024;
/** How long a slide without a pack is remembered as such. */
const MISSING_MS = 60_000;

const kept = new Map(); // key -> { pack, bytes, until }, oldest first
let keptBytes = 0;
const opening = new Map(); // key -> promise, so a view's tiles share a read

/** For tests. */
export function forgetPacks() {
  kept.clear();
  opening.clear();
  keptBytes = 0;
}

function keep(key, pack, bytes, until = Infinity) {
  drop(key);
  kept.set(key, { pack, bytes, until });
  keptBytes += bytes;
  for (const old of kept.keys()) {
    if (keptBytes <= KEEP || old === key) break;
    drop(old);
  }
}

function drop(key) {
  const had = kept.get(key);
  if (!had) return;
  keptBytes -= had.bytes;
  kept.delete(key);
}

export const packKey = (kind, renderer, image) => `packs/${kind}/${renderer}/${image}.pack`;

/** The pack at `key`, or null when there is none. */
export async function openPack(bucket, key) {
  const had = kept.get(key);
  if (had && had.until > Date.now()) {
    kept.delete(key);
    kept.set(key, had); // the newest now
    return had.pack;
  }
  if (!opening.has(key)) opening.set(key, read(bucket, key).finally(() => opening.delete(key)));
  return opening.get(key);
}

async function read(bucket, key) {
  const obj = await bucket.get(key, { range: { offset: 0, length: FIRST } });
  if (!obj) {
    keep(key, null, 0, Date.now() + MISSING_MS);
    return null;
  }
  const { size, etag } = obj;
  let bytes = new Uint8Array(await obj.arrayBuffer());
  const view = new DataView(bytes.buffer);
  if (String.fromCharCode(...bytes.subarray(0, 4)) !== "PTP1") throw new Error(`${key} is not a tile pack`);
  const indexAt = 8 + view.getUint32(4, true);
  const more = async (length) => new Uint8Array(await (await bucket.get(key, { range: { offset: 0, length } })).arrayBuffer());
  if (size <= WHOLE) {
    if (bytes.length < size) bytes = await more(size);
  } else if (bytes.length < indexAt) {
    bytes = await more(indexAt);
  }
  const header = JSON.parse(new TextDecoder().decode(bytes.subarray(8, indexAt)));
  const pack = { key, etag, size, header, indexAt, bytes };
  keep(key, pack, bytes.length);
  return pack;
}

async function range(bucket, pack, offset, length) {
  if (offset + length <= pack.bytes.length) return pack.bytes.subarray(offset, offset + length);
  const obj = await bucket.get(pack.key, { range: { offset, length }, ...(pack.etag ? { onlyIf: { etagMatches: pack.etag } } : {}) });
  if (!obj?.arrayBuffer) {
    drop(pack.key); // replaced or deleted since it was opened
    return null;
  }
  return new Uint8Array(await obj.arrayBuffer());
}

async function entry(bucket, pack, n) {
  const e = await range(bucket, pack, pack.indexAt + n * ENTRY, ENTRY);
  if (!e) return null;
  const v = new DataView(e.buffer, e.byteOffset, ENTRY);
  return range(bucket, pack, Number(v.getBigUint64(0, true)), v.getUint32(8, true));
}

/** A tile's index entry; null when the pack does not hold its level, or
 * the tile is not one the slide has. `channel` is null for an RGB slide. */
export function tileEntry(header, level, col, row, channel) {
  const l = header.levels.find((l) => l.level === level);
  if (!l || col >= l.cols || row >= l.rows) return null;
  const multi = header.info.channels !== "Rgb";
  if (multi !== (channel !== null) || (channel ?? 0) >= header.per_tile) return null;
  return l.first + (row * l.cols + col) * header.per_tile + (channel ?? 0);
}

/** The tile's bytes from the pack, or null. */
export async function packTile(bucket, pack, level, col, row, channel) {
  const n = tileEntry(pack.header, level, col, row, channel);
  return n === null ? null : entry(bucket, pack, n);
}

/** The slide's thumbnail (JPEG), or null. */
export async function packThumbnail(bucket, pack) {
  return pack.header.thumbnail ? entry(bucket, pack, pack.header.tiles) : null;
}
