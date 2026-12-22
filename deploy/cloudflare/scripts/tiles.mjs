// Deploy the tile server (tiles/, the patina-tiles Worker), but only when
// it changed: a deploy restarts it, and zoomed-in tiles nobody has viewed
// yet fail until it is back. What is live is told by its FINGERPRINT
// variable, a hash of the server image and of the files in tiles/.
//
//   node scripts/tiles.mjs          deploy it if it changed
//   node scripts/tiles.mjs --force  deploy it anyway
//
// Needs Docker, and CLOUDFLARE_API_TOKEN and CLOUDFLARE_ACCOUNT_ID.
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { readdirSync, readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const folder = join(dirname(fileURLToPath(import.meta.url)), "..", "tiles");
const NAME = "patina-tiles";

/** `files`: name -> text. */
export function fingerprint(image, files) {
  const h = createHash("sha256").update(image);
  for (const name of Object.keys(files).sort()) h.update(`\0${name}\0${files[name]}`);
  return h.digest("hex").slice(0, 20);
}

/** The fingerprint of the tile server that is live; null when there is none. */
async function live(account, token) {
  const r = await fetch(`https://api.cloudflare.com/client/v4/accounts/${account}/workers/scripts/${NAME}/settings`, {
    headers: { authorization: `Bearer ${token}` },
  });
  if (r.status === 404) return null;
  // Not "changed": a failing API must not restart the tile server.
  if (!r.ok) throw new Error(`could not read ${NAME}'s settings: ${r.status} ${await r.text()}`);
  const { result } = await r.json();
  return result.bindings?.find((b) => b.name === "FINGERPRINT")?.text ?? null;
}

async function main() {
  const { CLOUDFLARE_ACCOUNT_ID: account, CLOUDFLARE_API_TOKEN: token } = process.env;
  if (!account || !token) throw new Error("set CLOUDFLARE_ACCOUNT_ID and CLOUDFLARE_API_TOKEN");
  const files = Object.fromEntries(readdirSync(folder).map((f) => [f, readFileSync(join(folder, f), "utf8")]));
  const from = /^FROM\s+(\S+)/m.exec(files.Dockerfile)[1];
  const image = execFileSync("docker", ["buildx", "imagetools", "inspect", from, "--format", "{{.Manifest.Digest}}"], { encoding: "utf8" }).trim();
  const want = fingerprint(image, files);
  const have = await live(account, token);
  if (want === have && !process.argv.includes("--force")) {
    console.log(`the tile server is unchanged (${want}); left running`);
    return;
  }
  console.log(`deploying the tile server: ${have ?? "none"} -> ${want}, image ${image}`);
  execFileSync("npx", ["--yes", "wrangler", "deploy", "--config", join(folder, "wrangler.jsonc"), "--var", `FINGERPRINT:${want}`], { stdio: "inherit" });
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? "").href) await main();
