// Prepare the Xenium and Visium HD runs in ../xenium.tsv and ../visium-hd.tsv
// for the view-only site (docs/view-only.md, "Xenium and Visium HD runs").
// Started by hand only.
//
//   node scripts/prepare-xenium.mjs --bucket NAME [options]
//
//   --run           do it. Otherwise it says what is missing and stops
//   --dataset NAME  only this dataset (e.g. xenium-10x, visium-hd-10x); may repeat
//   --series NAME   only this run; may be given more than once
//   --redo          make the runs again even if R2 has them
//   --keep DIR      write the files to DIR and upload nothing
//   --server PATH   patina-server (default ../../target/release/patina-server)
//
// `patina-server pack-tiles` fetches each run from its publisher, makes its
// tiles, cells and gene counts, and deletes the download. The two files of a
// run are uploaded, the cells last, so that the site never shows cells
// without an image. Needs scripts/r2.mjs's settings, unless --keep is given.
import { spawn } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { createInterface } from "node:readline";
import { fileURLToPath, pathToFileURL } from "node:url";
import { parseArgs } from "node:util";
import { cellsKey } from "../src/cells.js";
import { packKey } from "../src/packs.js";
import { r2 } from "./r2.mjs";
import { imageId, version, whole } from "./warm-catalog.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const LISTS = ["../xenium.tsv", "../visium-hd.tsv"];

const table = (path) => {
  const [head, ...lines] = readFileSync(path, "utf8").split("\n").filter((l) => l && !l.startsWith("#")).map((l) => l.split("\t"));
  return lines.map((l) => Object.fromEntries(head.map((h, i) => [h, l[i]])));
};

/** The runs the site shows: `[{ dataset, series, uri, size }]`. */
export function listed() {
  return LISTS.map((p) => join(here, p))
    .filter((p) => existsSync(p))
    .flatMap((p) =>
      table(p).map(({ dataset, series }) => {
        const row = table(join(here, `../../../catalog/tables/${dataset}.tsv`)).find((r) => r.series === series);
        if (!row) throw new Error(`${dataset} has no run ${series}`);
        return { dataset, series, uri: row.url, size: Number(row.size) };
      }),
    );
}

/** The runs to prepare, with where their two files go: those of which `have`
 * (a set of keys) lacks either. */
export function planned(rows, have) {
  return rows
    .map((r) => ({ ...r, image: imageId(r.uri), pack: packKey("overview", version(r.uri), imageId(r.uri)), cells: cellsKey(imageId(r.uri)) }))
    .filter((r) => !have.has(r.pack) || !have.has(r.cells));
}

async function main() {
  const { values: o } = parseArgs({
    options: {
      bucket: { type: "string" },
      run: { type: "boolean" },
      dataset: { type: "string", multiple: true },
      series: { type: "string", multiple: true },
      redo: { type: "boolean" },
      keep: { type: "string" },
      server: { type: "string", default: join(here, "../../../target/release/patina-server") },
    },
  });
  if (!o.bucket && !o.keep) throw new Error("give --bucket NAME, or --keep DIR");
  const store = o.keep ? null : r2(o.bucket);
  const have = new Set(store && !o.redo ? [...(await store.list("packs/cells/")), ...(await store.list("packs/overview/"))].map((h) => h.key) : []);
  const all = listed();
  const unknownDataset = o.dataset?.filter((d) => !all.some((r) => r.dataset === d)) ?? [];
  if (unknownDataset.length) throw new Error(`not in xenium.tsv or visium-hd.tsv: ${unknownDataset.join(", ")}`);
  const unknownSeries = o.series?.filter((s) => !all.some((r) => r.series === s)) ?? [];
  if (unknownSeries.length) throw new Error(`not in xenium.tsv or visium-hd.tsv: ${unknownSeries.join(", ")}`);
  const wanted = all.filter((r) => (!o.dataset || o.dataset.includes(r.dataset)) && (!o.series || o.series.includes(r.series)));
  const todo = planned(wanted, have);
  console.log(`${todo.length} of ${wanted.length} runs to prepare, ${(todo.reduce((n, r) => n + r.size, 0) / 1e9).toFixed(1)} GB to download`);
  for (const r of todo) console.log(`- ${r.dataset}\t${r.series}`);
  if (!o.run || !todo.length) return;

  const out = o.keep ? resolve(o.keep) : mkdtempSync(join(tmpdir(), "spatial-runs-"));
  mkdirSync(out, { recursive: true });
  const packer = spawn(resolve(o.server), ["pack-tiles", "--out", out, "--slides", "1"], { stdio: ["pipe", "pipe", "inherit"] });
  const ended = new Promise((ok, fail) => packer.on("error", fail).on("close", ok));
  packer.stdin.end(todo.map((r) => `${r.uri}\n`).join(""));
  let failed = todo.length;
  for await (const line of createInterface({ input: packer.stdout })) {
    const made = JSON.parse(line);
    const r = todo.find((t) => t.image === made.image);
    try {
      if (made.error) throw new Error(made.error);
      if (made.damaged) throw new Error(`${made.damaged} tiles could not be read`);
      if (!whole(made.file)) throw new Error("the tile pack is not whole");
      if (store) {
        await store.put(r.pack, made.file);
        await store.put(r.cells, made.cells.file);
        rmSync(made.file);
        rmSync(made.cells.file);
      }
      failed--;
      const uncounted = made.cells.uncounted_outlines ? ` (${made.cells.uncounted_outlines} uncounted)` : "";
      console.log(`${r.series}: ${made.cells.cells} cells${uncounted}, ${made.cells.genes} genes, image ${(made.bytes / 1e6).toFixed(0)} MB, cells ${(made.cells.bytes / 1e6).toFixed(1)} MB, ${Math.round(made.ms / 1000)} s`);
    } catch (e) {
      console.log(`${r?.series ?? made.uri}: ${e.message}`);
    }
  }
  await ended;
  if (!o.keep) rmSync(out, { recursive: true, force: true });
  if (failed) throw new Error(`${failed} runs were not prepared`);
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? "").href) {
  main().catch((e) => {
    console.error(e.message);
    process.exit(1);
  });
}
