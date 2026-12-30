#!/usr/bin/env node
// Make a Patina server's data folder full of synthetic test data at the
// scale and mess of real use, so layout and function tests need no
// downloads and no S3:
//
//   node scripts/make-synthetic-data.mjs [--force] [--server PATH] [--out DIR]
//
// Built once and cached in test-data/synthetic/ (git-ignored): a second run
// returns at once unless the generator, the slides' code or the plan below
// changed. What it makes, through the server's own API:
//
//   - "Synthetic multiplex cohort": a 100,000 x 70,000, 20-channel 16-bit
//     slide with about 460,000 cells (an ORION-sized table) and 300
//     annotations; a 50,000 x 50,000 H&E-like slide with about 190,000
//     cells and 200 annotations; and 60 smaller slides with long names,
//     tags and metadata columns;
//   - 40 more projects with names and descriptions from one word to well
//     past a line, accents and CJK included, some empty, some with slides;
//   - an administrator `tester` in two groups, and a member `reader` in
//     one of them, who sees about half the projects.
//
// Slides are `patina:synthetic?...` URIs: every pixel is computed, so a
// 100,000-pixel slide costs nothing on disk. Cells sit where the picture
// draws nuclei (crates/patina-core/src/synthetic.rs).
//
// Writes test-data/synthetic/seed.json: the logins, passwords, project and
// slide ids that e2e/layout/run.mjs and other tests use. Tests should copy
// test-data/synthetic/server to a scratch folder before starting a server on
// it, so the cache stays clean (e2e/layout/run.mjs does).
import { spawn, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { freePort } from "../e2e/port.mjs";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const args = process.argv.slice(2);
const opt = (name, dflt) => {
  const i = args.indexOf(name);
  return i >= 0 ? args[i + 1] : dflt;
};
const force = args.includes("--force");
const out = resolve(opt("--out", join(root, "test-data/synthetic")));
const serverBin = resolve(opt("--server", process.env.PATINA_SERVER || join(root, "target/debug/patina-server")));

// ---- the plan: change it and the cache is rebuilt ----
const PLAN_VERSION = 1;
const longText =
  "A deliberately long name that keeps going past the width of any card, list row or header, " +
  "to check that text wraps or is cut with an ellipsis instead of spilling over its neighbours";
const projectNames = [
  "Synthetic multiplex cohort",
  "TMA",
  "Lung adenocarcinoma, neoadjuvant immunotherapy, resections after three cycles (2024-2026)",
  "Ünïcödé naïve café — Zürich pathology",
  "免疫组化 多重荧光 研究项目",
  "x",
  longText,
  "Colorectal liver metastases: margins",
  "Empty project",
  "PHI review: pending sign-off for the March 2026 batch",
  "ORION-like 20-plex",
  "Breast core biopsies",
  "Melanoma sentinel nodes",
  "Kidney transplant biopsies, Banff scoring",
  "Training set for the nuclei model (do not delete)",
  "Pancreas",
  "Prostate needle cores — Gleason second reads",
  "Glioma",
  "Head and neck squamous cell carcinoma, HPV status and immune infiltrate",
  "QC failures",
];
while (projectNames.length < 41) projectNames.push(`Study ${projectNames.length + 1}: ${["H&E", "IHC", "mIF", "frozen"][projectNames.length % 4]} slides`);
const heavy = [
  {
    key: "mif",
    name: "CRC-0001 primary tumour, 20-plex immunofluorescence, whole section (cycle 3 re-stain)",
    uri: "patina:synthetic?size=100000x70000&channels=20",
    annotations: 300,
  },
  {
    key: "he",
    name: "CRC-0001 H&E serial section",
    uri: "patina:synthetic?size=50000x50000",
    annotations: 200,
  },
];
const plan = { PLAN_VERSION, projectNames, heavy, smallSlides: 60 };

// ---- cache check ----
const generatorFiles = [
  "scripts/make-synthetic-data.mjs",
  "crates/patina-core/src/synthetic.rs",
  "crates/patina-core/src/detection.rs",
  "crates/patina-core/examples/synthetic_data.rs",
];
const key = createHash("sha256")
  .update(JSON.stringify(plan))
  .update(generatorFiles.map((f) => readFileSync(join(root, f))).join("\0"))
  .digest("hex")
  .slice(0, 16);
const ready = join(out, "server", ".ready");
if (!force && existsSync(ready) && readFileSync(ready, "utf8").trim() === key && existsSync(join(out, "seed.json"))) {
  console.log(`synthetic data up to date (${key}) in ${out}`);
  process.exit(0);
}
if (!existsSync(serverBin)) {
  console.error(`no ${serverBin}: cargo build -p patina-server --bin patina-server first, or pass --server`);
  process.exit(1);
}

const t0 = Date.now();
const run = (cmd, argv, env = {}) => {
  const r = spawnSync(cmd, argv, { stdio: "inherit", env: { ...process.env, ...env }, cwd: root });
  if (r.status !== 0) throw new Error(`${cmd} ${argv.join(" ")} exited ${r.status}`);
};

// ---- detections and annotations of the heavy slides ----
console.log("== cells and annotations");
run("cargo", ["build", "--release", "-q", "-p", "patina-core", "--example", "synthetic_data"], { CARGO_PROFILE_RELEASE_DEBUG: "0" });
const gen = join(root, "target/release/examples/synthetic_data");
for (const s of heavy) run(gen, [s.uri, join(out, "slides", s.key), "--annotations", String(s.annotations)]);

// ---- a fresh server ----
const data = join(out, "server");
rmSync(data, { recursive: true, force: true });
mkdirSync(data, { recursive: true });
const users = { tester: "tester-password", reader: "reader-password" };
run(serverBin, ["--data", data, "user", "add", "tester", "--name", "Tess Tester", "--admin"], { PATINA_PASSWORD: users.tester });
run(serverBin, ["--data", data, "user", "add", "reader", "--name", "Rae Reader-With-A-Rather-Long-Surname"], { PATINA_PASSWORD: users.reader });
run(serverBin, ["--data", data, "group", "add", "Synthetic lab", "--level", "read-annotate"]);
run(serverBin, ["--data", data, "group", "member", "Synthetic lab", "tester", "--owner"]);
run(serverBin, ["--data", data, "group", "member", "Synthetic lab", "reader"]);
run(serverBin, ["--data", data, "group", "add", "Other lab", "--level", "read-only"]);
run(serverBin, ["--data", data, "group", "member", "Other lab", "tester", "--owner"]);

const port = await freePort();
const origin = `http://127.0.0.1:${port}`;
const server = spawn(serverBin, ["--data", data, "--addr", `127.0.0.1:${port}`, "--no-docs", "--name", "Synthetic Lab"], {
  stdio: ["ignore", "pipe", "inherit"],
});
await new Promise((ok, fail) => {
  let buf = "";
  server.stdout.on("data", (d) => {
    buf += d;
    if (buf.includes("Patina server on")) ok();
  });
  server.on("exit", (c) => fail(new Error(`patina-server exited ${c}`)));
  setTimeout(() => fail(new Error("patina-server did not start")), 60000);
});

try {
  const login = async (user) =>
    (await req("POST", "/auth/login", { login: user, password: users[user], client: "synthetic-seed" }, null)).token;
  async function req(method, path, body, token, raw) {
    const headers = token ? { authorization: `Bearer ${token}` } : {};
    if (body !== undefined && !raw) headers["content-type"] = "application/json";
    if (raw) headers["content-type"] = "application/octet-stream";
    const r = await fetch(origin + "/api/v1" + path, { method, headers, body: raw ? body : body && JSON.stringify(body) });
    if (!r.ok) throw new Error(`${method} ${path}: ${r.status} ${await r.text()}`);
    return r.status === 204 ? null : r.json().catch(() => null);
  }
  const token = await login("tester");
  const api = (m, p, b) => req(m, p, b, token);
  const seed = { origin_note: "start a server on a copy of server/", users, projects: [] };

  console.log("== projects");
  for (const [i, name] of projectNames.entries()) {
    const description =
      i % 3 === 0 ? "" : i % 3 === 1 ? "Short note." : `${longText}. Second sentence for good measure, with a URL https://example.org/a/very/long/path/that/does/not/break.`;
    const p = await api("POST", "/projects", { name, description, group: i % 2 === 0 && i > 0 ? "Other lab" : "Synthetic lab" });
    seed.projects.push({ id: p.id ?? p.info?.id, name, slides: [] });
  }
  const main = seed.projects[0];

  console.log("== slides with cells and annotations");
  for (const s of heavy) {
    const id = (await api("POST", `/projects/${main.id}/slides`, { name: s.name, uri: s.uri })).id;
    const dir = join(out, "slides", s.key);
    await req("PUT", `/projects/${main.id}/slides/${id}/detections`, readFileSync(join(dir, "detections.bin")), token, true);
    await api("PUT", `/projects/${main.id}/slides/${id}/annotations`, {
      features: JSON.parse(readFileSync(join(dir, "annotations.json"), "utf8")),
      base_revision: 0,
    });
    main.slides.push({ id, key: s.key, name: s.name, uri: s.uri });
  }

  console.log("== many small slides, tags and metadata");
  const organs = ["Colon", "Lung", "Breast", "Liver", "Skin", "Kidney"];
  const small = [];
  for (let i = 0; i < plan.smallSlides; i++) {
    const w = 8000 + ((i * 7919) % 40000);
    const h = 6000 + ((i * 104729) % 30000);
    const ch = i % 5 === 0 ? `&channels=${4 + (i % 13)}` : "";
    const name =
      i % 10 === 3
        ? `S${String(i).padStart(4, "0")}-${organs[i % 6]}-${longText.slice(0, 60 + (i % 40))}.ome.tiff`
        : `S${String(i).padStart(4, "0")}-${organs[i % 6]}-block-${(i % 4) + 1}${ch ? ".ome.tiff" : ".svs"}`;
    const id = (await api("POST", `/projects/${main.id}/slides`, { name, uri: `patina:synthetic?size=${w}x${h}${ch}` })).id;
    small.push(id);
    main.slides.push({ id, name });
  }
  const all = [...main.slides.map((s) => s.id)];
  await api("POST", `/projects/${main.id}/tags/apply`, { slides: all.filter((_, i) => i % 3 === 0), add: ["needs review"] });
  await api("POST", `/projects/${main.id}/tags/apply`, { slides: all.filter((_, i) => i % 4 === 1), add: ["tumour-rich", "batch 2026-03 re-scan requested by the reviewing pathologist"] });
  for (const [i, id] of all.entries()) {
    await api("POST", `/projects/${main.id}/metadata/set`, {
      slides: [id],
      source: "synthetic",
      pairs: [
        ["Patient", `P-${1000 + (i % 23)}`],
        ["Organ", organs[i % 6]],
        ["Stain", i % 5 === 0 ? "mIF" : "H&E"],
        ["Grade", String(1 + (i % 3))],
        ["Ki-67 index (%)", String((i * 37) % 100)],
        ["Clinical note", i % 7 === 0 ? longText : "—"],
      ],
    });
  }

  // A few slides in the other projects, so cards differ.
  for (const [i, p] of seed.projects.slice(1).entries()) {
    if (p.name === "Empty project" || i % 4 === 3) continue;
    for (let k = 0; k < 1 + (i % 5); k++) {
      const id = (await api("POST", `/projects/${p.id}/slides`, { name: `${p.name.slice(0, 30)} slide ${k + 1}`, uri: `patina:synthetic?size=${20000 + k * 5000}x${15000 + i * 500}` })).id;
      p.slides.push({ id });
    }
  }

  seed.main = { project: main.id, mif: main.slides[0].id, he: main.slides[1].id };
  writeFileSync(join(out, "seed.json"), JSON.stringify(seed, null, 2));
} finally {
  server.kill("SIGTERM");
  await new Promise((r) => server.on("exit", r));
}
writeFileSync(ready, key + "\n");
console.log(`synthetic data ready (${key}) in ${out}, ${((Date.now() - t0) / 1000).toFixed(0)} s`);
