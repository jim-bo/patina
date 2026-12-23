// Fill a scratch patina-server with the showcase in showcase.tsv, over its
// REST API: one project per name, each row's slides loaded from the public
// data catalog with their annotation layers (contours, nuclei, cell tables),
// each row's own annotations file, if it has one, added to its slides, and
// multiplex slides given the quick look's channels (nuclei, epithelium,
// immune cells, stroma) as their saved display, rather than all at once.
// Brightfield slides get slide QC's outlines, so visitors can black out the
// background.
//
//   node scripts/showcase.mjs URL TOKEN showcase.tsv
//
// showcase.sh runs this between starting the server and publishing.

import { readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { linkProblems, readRows } from "./showcase-rows.mjs";
import { channelRange, decodeChannels, isRgb, multiplexLook } from "../public/look/look.js";

const [url, token, tsv] = process.argv.slice(2);
if (!url || !token || !tsv) {
  console.error("usage: showcase.mjs URL TOKEN showcase.tsv");
  process.exit(2);
}
const base = dirname(resolve(tsv));
const enc = encodeURIComponent;

async function api(method, path, body) {
  const r = await fetch(url + path, {
    method,
    headers: { authorization: `Bearer ${token}`, "content-type": "application/json" },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  const text = await r.text();
  if (!r.ok) throw new Error(`${method} ${path}: ${r.status} ${text}`);
  return text ? JSON.parse(text) : null;
}

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

async function finished(job) {
  let last = "";
  for (;;) {
    const j = await api("GET", `/api/v1/jobs/${enc(job.id)}`);
    const line = `  ${j.state} ${j.done}/${j.total} ${j.message ?? ""}`;
    if (line !== last) console.log(line);
    last = line;
    if (["done", "failed", "cancelled"].includes(j.state)) return j;
    await sleep(2000);
  }
}

const projects = new Map();
async function project({ id, project: name, description }) {
  if (projects.has(id)) return id;
  const list = await api("GET", "/api/v1/projects");
  // Made with the id in showcase.tsv, so links to it outlive this server.
  if (!list.some((x) => x.id === id)) await api("POST", "/api/v1/projects", { id, name, description });
  projects.set(id, name);
  return id;
}

const PALETTE = [[255, 0, 0], [0, 255, 0], [0, 0, 255], [255, 255, 0], [0, 255, 255], [255, 0, 255]];

/** A multiplex slide's display: the quick look's channels and levels. */
async function display(p, s) {
  const image = /\/api\/v1\/images\/([0-9a-f]{20})/.exec(s.uri ?? "")?.[1];
  if (!image) return;
  const info = await api("GET", `/api/v1/images/${image}/info`);
  if (isRgb(info)) {
    if (!brightfield.has(p)) brightfield.set(p, new Set());
    brightfield.get(p).add(s.id);
    return;
  }
  const look = await multiplexLook(url, image, info, { authorization: `Bearer ${token}` });
  const all = info.channels.Multi.channels;
  // Every channel gets levels from the coarsest tile, so one switched on
  // later is not blown out; only the quick look's are on.
  const level = info.levels.length - 1;
  const r = await fetch(`${url}/api/v1/images/${image}/tiles/${level}/0/0`, { headers: { authorization: `Bearer ${token}` } });
  if (!r.ok) throw new Error(`channel tile: ${r.status}`);
  const tile = decodeChannels(await r.arrayBuffer());
  const channels = all.map((_, i) => {
    const k = look.picks.findIndex((x) => x.index === i);
    const at = tile.channels.indexOf(i);
    const [min, max] = at < 0 ? [0, 65535] : channelRange(tile.planes[at]);
    return k < 0
      ? { color: PALETTE[i % PALETTE.length], min, max, gamma: 1, visible: false }
      : { color: look.picks[k].color, min: look.ranges[k][0], max: look.ranges[k][1], gamma: 1, visible: true };
  });
  // Keep what the load saved with the display (channel views from the
  // publisher's Minerva story).
  const had = await api("GET", `/api/v1/projects/${enc(p)}/slides/${enc(s.id)}/display`);
  await api("PUT", `/api/v1/projects/${enc(p)}/display`, {
    slides: [s.id],
    settings: { adjust: { brightness: 0, contrast: 1, gamma: 1 }, channels, views: had?.views ?? [] },
  });
  console.log(`  display of ${s.name}: ${look.names.join(", ")}${had?.views?.length ? `; views ${had.views.map((v) => v.name).join(", ")}` : ""}`);
}

/** Slide QC on a project's brightfield slides: outlines of the tissue and of
 * what spoils it, so the viewer can black out the background. */
async function slideQc(p, slides) {
  const w = await api("POST", `/api/v1/projects/${enc(p)}/workflows`, { name: "Slide QC", template: "slide-qc" });
  const id = w.id ?? w.workflow?.id;
  const { jobs } = await api("POST", `/api/v1/projects/${enc(p)}/workflows/${enc(id)}/run`, { slides });
  const measured = [];
  for (const j of jobs) {
    const done = await finished(j);
    if (done.state !== "done") throw new Error(`slide QC: ${done.error ?? done.state}`);
    measured.push(...(done.result?.slides ?? []));
  }
  for (const s of slides) {
    const m = measured.find((x) => x.slide === s);
    if (!m || m.error) {
      console.error(`  slide QC of slide ${s}: ${m?.error ?? "not measured"}`);
      failures += 1;
    } else console.log(`  slide QC of slide ${s}: ${JSON.stringify(m)}`);
  }
}

const brightfield = new Map(); // project id -> its RGB slides' ids
const rows = readRows(readFileSync(tsv, "utf8"));
let failures = 0;
for (const row of rows) {
  const p = await project(row);
  console.log(`${row.dataset} ${row.filter} -> ${row.project}`);
  const body = { filter: row.filter };
  // Blank: every layer the dataset has; "none": just the slides; else ids.
  if (row.layers === "none") body.layers = [];
  else if (row.layers) body.layers = row.layers.split(",").map((s) => s.trim());
  const job = await finished(await api("POST", `/api/v1/projects/${enc(p)}/catalog/${enc(row.dataset)}/load`, body));
  const r = job.result ?? {};
  console.log(`  added ${r.added ?? 0}, existing ${r.existing ?? 0}, failed ${r.failed ?? 0}`);
  for (const l of r.layers ?? []) {
    console.log(`  layer ${l.layer}: ${l.shapes} on ${l.slides} slide(s)${l.failed?.length ? `, failed ${JSON.stringify(l.failed)}` : ""}`);
    failures += l.failed?.length ?? 0;
  }
  if (r.views) console.log(`  channel views: ${r.views.error ?? `${r.views.views.join(", ")} on ${r.views.slides} slide(s)`}`);
  if (job.state !== "done" || r.failed) {
    console.error(`  ${job.state}: ${job.error ?? JSON.stringify(r.errors ?? [])}`);
    failures += 1;
  }
  const slides = (await api("GET", `/api/v1/projects/${enc(p)}/slides`)).filter((s) => s.name.includes(row.filter));
  for (const s of slides) await display(p, s);
  if (!row.annotations) continue;
  const fc = JSON.parse(readFileSync(resolve(base, row.annotations), "utf8"));
  const ids = new Set(fc.features.map((f) => f.id));
  for (const s of slides) {
    const path = `/api/v1/projects/${enc(p)}/slides/${enc(s.id)}/annotations`;
    const have = await api("GET", path);
    const kept = (have.features?.features ?? []).filter((f) => !ids.has(f.id));
    await api("PUT", path, {
      features: { type: "FeatureCollection", features: [...kept, ...fc.features] },
      base_revision: have.revision ?? 0,
    });
    console.log(`  ${fc.features.length} annotations from ${row.annotations} on ${s.name}`);
  }
}
// Not where the showcase draws its own annotations: the tour shows those.
const drawn = new Set(rows.filter((r) => r.annotations).map((r) => r.id));
for (const [p, slides] of brightfield) {
  if (drawn.has(p)) continue;
  console.log(`slide QC -> ${projects.get(p)}`);
  await slideQc(p, [...slides]);
}
for (const [id, name] of projects) {
  for (const problem of linkProblems(rows.filter((r) => r.id === id), await api("GET", `/api/v1/projects/${enc(id)}/slides`))) {
    console.error(`${name}: ${problem}`);
    failures += 1;
  }
}
if (failures) {
  console.error(`${failures} problem(s); see above`);
  process.exit(1);
}
