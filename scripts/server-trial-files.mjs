// The files that several copies of a server share, for scripts/gcp-server-trial.mjs:
// scans sent over DICOMweb, a model, and a slide with its de-identified copy.
// The scan and the slide are made here, of noise, and are about nobody.
import { randomBytes } from "node:crypto";
import { percentile } from "./gcp-tile-test.mjs";
import { sleep } from "./gcp.mjs";

const MODEL = "stardist-he";
const DATE = "tiff/ifd[0]/tag 270/aperio/Date";
const TILE = 256;

const must = (ok, what) => {
  if (!ok) throw new Error(`WRONG: ${what}`);
};

/** An uncompressed slide of noise with a made-up date in its description. */
export function noiseSlide(width) {
  const across = width / TILE;
  const count = across * across;
  const size = TILE * TILE * 3;
  const words = Buffer.from("Aperio Image Library v1.0|MPP = 0.5|Date = 12/01/26\0");
  const ascii = 2, short = 3, long = 4;
  const tags = [
    [256, long, [width]], [257, long, [width]], [258, short, [8, 8, 8]], [259, short, [1]], [262, short, [2]],
    [270, ascii, words], [277, short, [3]], [322, long, [TILE]], [323, long, [TILE]],
    [324, long, null], [325, long, Array(count).fill(size)],
  ];
  // The header, the list of tags, the values that do not fit in it, the tiles.
  let at = 8 + 2 + tags.length * 12 + 4;
  const bytes = (type, n) => n * { [ascii]: 1, [short]: 2, [long]: 4 }[type];
  const places = tags.map(([, type, v]) => {
    const n = bytes(type, v?.length ?? count);
    const place = n > 4 ? at : null;
    if (n > 4) at += n + (n % 2);
    return place;
  });
  tags.find((t) => t[0] === 324)[2] = Array.from({ length: count }, (_, i) => at + i * size);
  const head = Buffer.alloc(at);
  head.write("II*\0", "latin1");
  head.writeUInt32LE(8, 4);
  head.writeUInt16LE(tags.length, 8);
  tags.forEach(([tag, type, v], i) => {
    const e = 10 + i * 12;
    head.writeUInt16LE(tag, e);
    head.writeUInt16LE(type, e + 2);
    head.writeUInt32LE(v.length, e + 4);
    if (places[i] !== null) head.writeUInt32LE(places[i], e + 8);
    let p = places[i] ?? e + 8;
    for (const x of v) {
      if (type === ascii) head.writeUInt8(x, p);
      else if (type === short) head.writeUInt16LE(x, p);
      else head.writeUInt32LE(x, p);
      p += bytes(type, 1);
    }
  });
  return Buffer.concat([head, randomBytes(count * size)]);
}

/** A CT series of noise: `count` slices, each a DICOM file. */
export function noiseScan(count, width = 512) {
  const root = `1.2.826.0.1.3680043.10.${randomBytes(6).readUIntBE(0, 6)}`;
  const ct = "1.2.840.10008.5.1.4.1.1.2";
  const element = (group, id, vr, value) => {
    let v = typeof value === "number" ? Buffer.from(Uint16Array.of(value).buffer) : Buffer.from(value);
    if (v.length % 2) v = Buffer.concat([v, Buffer.from(vr === "UI" ? "\0" : " ")]);
    const big = vr === "OW" || vr === "OB";
    const h = Buffer.alloc(big ? 12 : 8);
    h.writeUInt16LE(group, 0);
    h.writeUInt16LE(id, 2);
    h.write(vr, 4, "latin1");
    if (big) h.writeUInt32LE(v.length, 8);
    else h.writeUInt16LE(v.length, 6);
    return Buffer.concat([h, v]);
  };
  const files = Array.from({ length: count }, (_, i) => {
    const sop = `${root}.1.${i + 1}`;
    const meta = Buffer.concat([
      element(2, 1, "OB", [0, 1]), element(2, 2, "UI", ct), element(2, 3, "UI", sop),
      element(2, 0x10, "UI", "1.2.840.10008.1.2.1"), element(2, 0x12, "UI", root),
    ]);
    const length = Buffer.alloc(4);
    length.writeUInt32LE(meta.length);
    return Buffer.concat([
      Buffer.alloc(128), Buffer.from("DICM"), element(2, 0, "UL", length), meta,
      element(8, 0x16, "UI", ct), element(8, 0x18, "UI", sop), element(8, 0x60, "CS", "CT"),
      element(0x10, 0x10, "PN", "Trial^Nobody"), element(0x10, 0x20, "LO", "TRIAL"),
      element(0x20, 0x0d, "UI", root), element(0x20, 0x0e, "UI", `${root}.1`),
      element(0x20, 0x11, "IS", "1"), element(0x20, 0x13, "IS", String(i + 1)),
      element(0x28, 2, "US", 1), element(0x28, 4, "CS", "MONOCHROME2"), element(0x28, 0x10, "US", width), element(0x28, 0x11, "US", width),
      element(0x28, 0x100, "US", 16), element(0x28, 0x101, "US", 16), element(0x28, 0x102, "US", 15), element(0x28, 0x103, "US", 0),
      element(0x7fe0, 0x10, "OW", randomBytes(width * width * 2)),
    ]);
  });
  return { study: root, series: `${root}.1`, files };
}

/** `ask` a few times, as each answer may come from another copy. */
async function everywhere(ask) {
  const ms = [];
  for (let i = 0; i < 12; i++) {
    const start = performance.now();
    await ask();
    ms.push(performance.now() - start);
  }
  ms.sort((a, b) => a - b);
  return { p50_ms: Math.round(percentile(ms, 0.5)), p95_ms: Math.round(percentile(ms, 0.95)) };
}

/** Tiles from all over a slide, each read for the first time. */
async function tiles(who, uri) {
  const info = await who.raw("GET", `${uri}/info`);
  must(info.status === 200, `a slide in the shared folder does not open: ${info.status}`);
  const { levels, tile_size } = JSON.parse(info.bytes);
  const across = levels[0].width / tile_size;
  let n = 0;
  const times = await everywhere(async () => {
    const x = (n * 7) % across;
    const y = (n++ * 5) % across;
    const r = await who.raw("GET", `${uri}/tiles/0/${x}/${y}`);
    must(r.status === 200, `a tile in the shared folder: ${r.status}`);
  });
  return { open_ms: Math.round(info.ms), ...times };
}

/** Store the files through whichever copy answers. `slide` is the path of a
 * [`noiseSlide`] that the server can open. */
export async function shareFiles(scene, slide, scan) {
  const { admin, alice, project } = scene;
  const out = {};
  const at = `/projects/${project}`;
  const boundary = "trial-files";
  const part = Buffer.from(`--${boundary}\r\nContent-Type: application/dicom\r\n\r\n`);
  const body = Buffer.concat([...scan.files.flatMap((f) => [part, f, Buffer.from("\r\n")]), Buffer.from(`--${boundary}--\r\n`)]);
  const sent = await alice.raw("POST", `/api/v1${at}/dicomweb/studies`, body, `multipart/related; type="application/dicom"; boundary=${boundary}`);
  must(sent.status === 200, `sending a scan: ${sent.status} ${sent.bytes.toString().slice(0, 300)}`);
  out.store_scan = { slices: scan.files.length, ms: Math.round(sent.ms) };

  let job = await admin.ask("POST", "/analysis/models/download", { models: [MODEL] });
  for (const until = Date.now() + 180_000; job.state === "queued" || job.state === "running"; ) {
    must(Date.now() < until, "the model was not downloaded in 3 minutes");
    await sleep(500);
    job = await admin.ask("GET", `/jobs/${job.id}`);
  }
  must(job.state === "done", `downloading a model: ${JSON.stringify(job)}`);

  const added = await admin.ask("POST", `${at}/slides`, { name: "noise", uri: slide });
  const slides = [typeof added === "string" ? added : added.id];
  const report = { checked_at: "2026-12-24T00:00:00Z", regions: [], findings: [{ location: DATE, kind: "date", severity: "high", excerpt: "12/0*/2*" }] };
  const set = (source, key, value) => alice.ask("POST", `${at}/metadata/set`, { slides, source, pairs: [[key, JSON.stringify(value)]] });
  await set("phi", "PHI report", report);
  await alice.ask("POST", `${at}/review/answer`, { slide: slides[0], key: `field:${DATE}`, answer: "strip" });
  await alice.ask("POST", `${at}/review/sign-off`, { slide: slides[0] });
  const start = performance.now();
  const made = await alice.ask("POST", `${at}/review/copy`, { slide: slides[0] });
  out.deidentified_copy_ms = Math.round(performance.now() - start);
  scene.files = { scan, copy: made.slide };
  scene.slides = await alice.ask("GET", scene.at);
  Object.assign(out, await filesThere(scene));
  return out;
}

/** Every copy of the server has every file. */
export async function filesThere(scene) {
  const { alice, project } = scene;
  const { scan, copy } = scene.files;
  const web = `/api/v1/projects/${project}/dicomweb/studies`;
  const found = await everywhere(async () => {
    const list = await alice.raw("GET", `${web}/${scan.study}/instances`);
    const n = list.status === 200 ? JSON.parse(list.bytes).length : 0;
    must(n === scan.files.length, `${n} slices instead of ${scan.files.length} (${list.status})`);
  });
  let i = 0;
  const slices = await everywhere(async () => {
    const n = i++ % scan.files.length;
    const r = await alice.raw("GET", `${web}/${scan.study}/series/${scan.series}/instances/${scan.study}.1.${n + 1}`);
    must(r.status === 200 && r.bytes.includes(scan.files[n]), `slice ${n + 1} is not the one that was sent (${r.status})`);
  });
  await everywhere(async () => {
    const { detectors } = await alice.ask("GET", "/analysis/detectors");
    must(detectors.some((d) => d.id === MODEL), "a copy of the server does not have the model");
  });
  const slide = scene.slides.find((s) => s.id === copy);
  must(slide, "the de-identified copy is not in the project");
  return { search_scan: found, get_slice: slices, deidentified_slide: await tiles(alice, slide.uri) };
}
