// A small picture of a public scan, made here from one slice near its middle.
// The slice is read straight from the archive that publishes it, as the
// viewer reads it: the site keeps and serves no picture of it.

/// The archive's public buckets, as crates/patina-radiology/src/idc.rs has them.
const BUCKETS = {
  idc: "https://storage.googleapis.com/idc-open-data",
  "idc-nc": "https://storage.googleapis.com/idc-open-cr",
  "idc-2": "https://storage.googleapis.com/idc-open-idc1",
};
/// The files' names say nothing of their order, so this many headers are read,
/// and of those slices the one nearest the middle of their extent is shown.
const SAMPLES = 15;
const HEADER_BYTES = 8 * 1024;
const SIZE = 320;

const LONG = new Set(["OB", "OD", "OF", "OL", "OV", "OW", "SQ", "SV", "UC", "UN", "UR", "UT", "UV"]);
const UNDEFINED = 0xffffffff;
const PIXELS = 0x7fe00010;
const TAGS = {
  0x0020000d: "study", 0x00200052: "frame",
  0x00080060: "modality", 0x00200032: "position", 0x00200037: "orientation", 0x00280002: "samples",
  0x00280004: "photometric", 0x00280010: "rows", 0x00280011: "columns", 0x00280030: "pixel", 0x00280100: "bits",
  0x00280101: "stored", 0x00280103: "signed", 0x00281050: "center", 0x00281051: "width", 0x00281052: "intercept", 0x00281053: "slope",
};
const WORDS = new Set(["study", "frame", "modality", "photometric"]);
const NUMBERS = new Set([0x00280002, 0x00280010, 0x00280011, 0x00280100, 0x00280101, 0x00280103]);

/// What a DICOM file (or the start of one) says of its image: the fields of
/// TAGS that it has and, once the pixels are reached, `pixels`, their place in
/// `buffer`. Null for files stored in a way this can't read (compressed).
export function readSlice(buffer) {
  const v = new DataView(buffer);
  const text = (at, n) => String.fromCharCode(...new Uint8Array(buffer, at, Math.min(n, v.byteLength - at))).replace(/[\0 ]+$/, "");
  if (v.byteLength < 140 || text(128, 4) !== "DICM") return null;
  let little = true;
  let explicit = true;
  /// One element's head: { tag, vr, at (its value), n }.
  const element = (p) => {
    const tag = v.getUint16(p, little) * 0x10000 + v.getUint16(p + 2, little);
    if (tag >= 0xfffe0000 || !explicit) return { tag, vr: "", at: p + 8, n: v.getUint32(p + 4, little) };
    const vr = text(p + 4, 2);
    return LONG.has(vr) ? { tag, vr, at: p + 12, n: v.getUint32(p + 8, little) } : { tag, vr, at: p + 8, n: v.getUint16(p + 6, little) };
  };
  /// Past the items of a sequence, or the elements of an item, of unknown length.
  const skip = (p, end) => {
    for (;;) {
      const e = element(p);
      if (e.tag === end) return e.at;
      p = e.n === UNDEFINED ? skip(e.at, e.tag === 0xfffee000 ? 0xfffee00d : 0xfffee0dd) : e.at + e.n;
    }
  };
  const found = { buffer };
  try {
    let p = 132;
    let syntax = "";
    while (v.getUint16(p, true) === 2) {
      const e = element(p);
      if (e.tag === 0x00020010) syntax = text(e.at, e.n);
      p = e.at + e.n;
    }
    if (!["1.2.840.10008.1.2", "1.2.840.10008.1.2.1", "1.2.840.10008.1.2.2"].includes(syntax)) return null;
    explicit = syntax !== "1.2.840.10008.1.2";
    little = syntax !== "1.2.840.10008.1.2.2";
    while (p < v.byteLength) {
      const e = element(p);
      if (e.tag === PIXELS) {
        if (e.n !== UNDEFINED) Object.assign(found, { pixels: e.at, little });
        break;
      }
      if (e.n === UNDEFINED) {
        p = skip(e.at, 0xfffee0dd);
        continue;
      }
      if (e.at + e.n > v.byteLength) break;
      const name = TAGS[e.tag];
      if (name && e.n) found[name] = NUMBERS.has(e.tag) ? v.getUint16(e.at, little) : WORDS.has(name) ? text(e.at, e.n) : text(e.at, e.n).split("\\").map(Number);
      p = e.at + e.n;
    }
  } catch (e) {
    // The start of a file ends in the middle of something.
    if (!(e instanceof RangeError)) throw e;
  }
  return found;
}

/// How far along its stack a slice lies, in mm.
function along({ position: p, orientation: o }) {
  if (p?.length !== 3 || o?.length !== 6) return null;
  return p[0] * (o[1] * o[5] - o[2] * o[4]) + p[1] * (o[2] * o[3] - o[0] * o[5]) + p[2] * (o[0] * o[4] - o[1] * o[3]);
}

/// The slice's grey levels, 0 to 255, shown with the window it asks for; PET,
/// whose window seldom fits one slice, up to its brightest hundredth.
export function greys(s) {
  const n = s.rows * s.columns;
  const bytes = s.bits / 8;
  if (!s.pixels || !n || (s.samples ?? 1) !== 1 || ![1, 2].includes(bytes) || s.pixels + n * bytes > s.buffer.byteLength) return null;
  const v = new DataView(s.buffer, s.pixels);
  const unused = 32 - (s.stored || s.bits);
  const slope = s.slope?.[0] || 1;
  const intercept = s.intercept?.[0] || 0;
  const values = new Float32Array(n);
  for (let i = 0; i < n; i++) {
    const raw = (bytes === 1 ? v.getUint8(i) : v.getUint16(2 * i, s.little)) << unused;
    values[i] = (s.signed ? raw >> unused : raw >>> unused) * slope + intercept;
  }
  let [low, high] = [s.center?.[0] - s.width?.[0] / 2, s.center?.[0] + s.width?.[0] / 2];
  if (s.modality === "PT" || !(high > low)) {
    const sorted = values.slice().sort();
    [low, high] = [sorted[Math.floor(n / 100)], sorted[Math.floor(n * 0.99)]];
    if (!(high > low)) high = sorted[n - 1];
  }
  const out = new Uint8ClampedArray(n);
  const scale = 255 / (high - low || 1);
  const inverted = s.photometric === "MONOCHROME1";
  for (let i = 0; i < n; i++) {
    const g = (values[i] - low) * scale;
    out[i] = inverted ? 255 - g : g;
  }
  return out;
}

async function read(url, first) {
  const r = await fetch(url, first ? { headers: { Range: `bytes=0-${first - 1}` } } : {});
  if (!r.ok) throw new Error(`${r.status}`);
  return r;
}

/// Of slices with their place `along` the stack, the one nearest the middle.
export function nearestMiddle(slices) {
  const placed = slices.filter((s) => s.along != null);
  if (!placed.length) return slices[slices.length >> 1] ?? null;
  const places = placed.map((s) => s.along);
  const middle = (Math.min(...places) + Math.max(...places)) / 2;
  return placed.reduce((a, b) => (Math.abs(b.along - middle) < Math.abs(a.along - middle) ? b : a));
}

/// The header of one of a series' files, whichever is listed first: what it
/// says of the series, not of a slice. Null where it can't be read.
export async function firstHead(key) {
  const [kind, uuid] = key.split(":");
  const bucket = BUCKETS[kind];
  if (!bucket) return null;
  const listed = await (await read(`${bucket}?prefix=${encodeURIComponent(uuid)}/&max-keys=1`)).text();
  const name = listed.match(/<Key>([^<]+)<\/Key>/)?.[1];
  return name ? readSlice(await (await read(`${bucket}/${name}`, HEADER_BYTES)).arrayBuffer()) : null;
}

async function middle(key) {
  const [kind, uuid] = key.split(":");
  const bucket = BUCKETS[kind];
  if (!bucket) return null;
  const listed = await (await read(`${bucket}?prefix=${encodeURIComponent(uuid)}/`)).text();
  const names = [...listed.matchAll(/<Key>([^<]+)<\/Key>/g)].map((m) => m[1]);
  const some = names.length <= SAMPLES ? names : Array.from({ length: SAMPLES }, (_, i) => names[Math.floor(((i + 0.5) * names.length) / SAMPLES)]);
  const heads = await Promise.all(
    some.map(async (name) => {
      const at = readSlice(await (await read(`${bucket}/${name}`, HEADER_BYTES)).arrayBuffer());
      return { name, along: at && along(at) };
    }),
  );
  const name = nearestMiddle(heads)?.name;
  return name ? readSlice(await (await read(`${bucket}/${name}`)).arrayBuffer()) : null;
}

async function draw(slice) {
  const grey = slice && greys(slice);
  if (!grey) return null;
  const { rows, columns } = slice;
  const full = new OffscreenCanvas(columns, rows);
  const image = new ImageData(columns, rows);
  const rgba = new Uint32Array(image.data.buffer);
  for (let i = 0; i < grey.length; i++) rgba[i] = 0xff000000 | (grey[i] * 0x010101);
  full.getContext("2d").putImageData(image, 0, 0);
  const [down, across] = slice.pixel?.length === 2 && slice.pixel.every((x) => x > 0) ? slice.pixel : [1, 1];
  const scale = Math.min(1, SIZE / Math.max(columns * across, rows * down) * Math.min(across, down));
  const [w, h] = [(columns * across) / Math.min(across, down), (rows * down) / Math.min(across, down)].map((x) => Math.max(1, Math.round(x * scale)));
  const small = new OffscreenCanvas(w, h);
  const c = small.getContext("2d");
  c.imageSmoothingQuality = "high";
  c.drawImage(full, 0, 0, w, h);
  return URL.createObjectURL(await small.convertToBlob({ type: "image/jpeg", quality: 0.8 }));
}

/// Pictures being made at once: each is about fifteen requests.
const AT_ONCE = 3;
let busy = 0;
const waiting = [];

/// The address of a picture of the scan with this key, or null.
export async function scanPicture(key) {
  if (busy >= AT_ONCE) await new Promise((go) => waiting.push(go));
  else busy++;
  try {
    return await draw(await middle(key));
  } finally {
    if (waiting.length) waiting.shift()();
    else busy--;
  }
}
