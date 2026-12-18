// Write wrangler.generated.json from wrangler.jsonc for a deploy:
//   node scripts/config.mjs            with the tile server container
//   node scripts/config.mjs --no-tiles without it (rendered and cached
//                                      tiles only, or TILE_ORIGIN)
// Options: --bucket NAME (default patina-public), --name WORKER,
// --domain HOST (serve the site on HOST as a Custom Domain too, such as
// view.patina.bio; the zone must be in the same Cloudflare account).
import { readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = join(dirname(fileURLToPath(import.meta.url)), "..");
const args = process.argv.slice(2);
const opt = (name) => {
  const i = args.indexOf(name);
  return i >= 0 ? args[i + 1] : undefined;
};

// Whole-line `//` comments only; the file keeps to that.
const text = readFileSync(join(here, "wrangler.jsonc"), "utf8")
  .split("\n")
  .filter((l) => !l.trim().startsWith("//"))
  .map((l) => l.replace(/\s+\/\/ .*$/, ""))
  .join("\n");
const config = JSON.parse(text);
delete config.$schema;
if (args.includes("--no-tiles")) {
  delete config.containers;
  delete config.durable_objects;
  delete config.exports;
  config.main = "src/worker.js";
}
const bucket = opt("--bucket");
if (bucket) for (const b of config.r2_buckets) b.bucket_name = bucket;
const name = opt("--name");
if (name) config.name = name;
const domain = opt("--domain");
if (domain) {
  config.routes = [{ pattern: domain, custom_domain: true }];
  config.workers_dev ??= true; // keep the workers.dev address too
}
writeFileSync(join(here, "wrangler.generated.json"), JSON.stringify(config, null, 2) + "\n");
console.log(`wrote wrangler.generated.json (${config.containers ? "with" : "without"} the tile server)`);
