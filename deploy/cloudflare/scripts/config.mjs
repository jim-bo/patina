// Write wrangler.generated.json from wrangler.jsonc for a deploy:
//   node scripts/config.mjs            using the tile server (tiles/,
//                                    deployed first: scripts/tiles.mjs)
//   node scripts/config.mjs --no-tiles without it (rendered and cached
//                                      tiles only, or TILE_ORIGIN)
// Options: --bucket NAME (default patina-public), --name WORKER,
// --domain HOST[,HOST...] (serve the site on each HOST as a Custom Domain
// too, such as patina.bio,view.patina.bio; the zones must be in the same
// Cloudflare account).
//   node scripts/config.mjs --staging  for `wrangler preview` instead: the
//                                      staging copies (src/staging.js);
// with --accounts URL, people sign in there on the accounts server at URL.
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
let config = JSON.parse(text);
delete config.$schema;
if (args.includes("--no-tiles")) {
  const d = config.durable_objects;
  d.bindings = d.bindings.filter((b) => b.name !== "TILE_SERVER");
}
const bucket = opt("--bucket");
if (bucket) for (const b of config.r2_buckets) b.bucket_name = bucket;
const name = opt("--name");
if (name) config.name = name;
const domain = opt("--domain");
const hosts = (domain ?? "").split(",").map((h) => h.trim()).filter(Boolean);
if (hosts.length) {
  config.routes = hosts.map((pattern) => ({ pattern, custom_domain: true }));
  // One address: what is set up for the domain (HTTPS, rules) would not hold
  // on a second one.
  config.workers_dev ??= false;
}
if (args.includes("--staging")) config = staging(config, opt("--accounts"));
writeFileSync(join(here, "wrangler.generated.json"), JSON.stringify(config, null, 2) + "\n");
const what = args.includes("--staging") ? "for staging" : args.includes("--no-tiles") ? "without the tile server" : "with the tile server";
console.log(`wrote wrangler.generated.json (${what})`);

/** The settings of a staging copy: a preview of a Worker of its own,
 * patina-staging, which is never deployed itself. Everything the site's
 * Worker is bound to goes under `previews`, so the live site, its tile
 * server, its books and its usage counts are out of reach. So are the live
 * site's accounts: a copy has none, or those of a server for staging. */
function staging(site, accounts = "") {
  const { compatibility_date, assets, exports, observability } = site;
  return {
    name: "patina-staging",
    main: "src/staging-index.js",
    compatibility_date,
    assets,
    // Each copy gets books of its own.
    exports: { Ledger: exports.Ledger },
    observability,
    workers_dev: false,
    preview_urls: true,
    previews: {
      r2_buckets: site.r2_buckets,
      durable_objects: { bindings: site.durable_objects.bindings.filter((b) => b.name === "LEDGER") },
      // Counted apart from the live site's visitors.
      ratelimits: site.ratelimits.map((r) => ({ ...r, namespace_id: `${r.namespace_id}9` })),
      // Tiles nobody has made yet come from the live site, which makes them
      // within its own monthly limit and keeps them.
      vars: { ...site.vars, TILE_ORIGIN: "https://patina.bio", ACCOUNTS_ORIGIN: accounts },
    },
  };
}
