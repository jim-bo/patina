// After a deploy: is the new site live, and do tiles work? Waits up to two
// minutes for each.
//
//   node scripts/check-live.mjs https://patina.bio [--tiles]
//
// Compares the live /app/ page with public/app/index.html, which names this
// build's files, and asks that a site set up for accounts (ACCOUNTS_ORIGIN in
// wrangler.jsonc) lets people sign in, from its front page too. --tiles also asks for a full-resolution tile at a random
// place of a published slide, so most likely one the tile server must make.
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const site = process.argv[2].replace(/\/$/, "");
const built = join(dirname(fileURLToPath(import.meta.url)), "..", "public", "app");
const get = (path) => fetch(site + path, { headers: { "cache-control": "no-cache" }, signal: AbortSignal.timeout(60_000) });
const getJson = async (path) => (await get(path)).json();
const start = Date.now();
/** What came, for the log: which answer it was and where it was made. */
const about = (r, text) => `${r.status}, ${text.length} characters, ${[...r.headers].filter(([k]) => k.startsWith("cf-") || k === "age").map(([k, v]) => `${k}: ${v}`).join(", ")}`;

async function until(what, check) {
  const deadline = Date.now() + 120_000;
  for (;;) {
    let why;
    try {
      why = await check();
    } catch (e) {
      why = String(e);
    }
    if (!why) return console.log(`${what}: yes, after ${Math.round((Date.now() - start) / 1000)} s`);
    if (Date.now() > deadline) {
      console.log(`::error::${what}: no (${why})`);
      // The other questions are still asked, so that one failure hides none.
      process.exitCode = 1;
      return;
    }
    console.log(`${what}: not yet (${why})`);
    await new Promise((r) => setTimeout(r, 3000));
  }
}

// Cloudflare may add its analytics beacon to the pages it serves, so look
// for the files each page names rather than compare the text.
for (const page of ["index.html", "classic.html"]) {
  const names = readFileSync(join(built, page), "utf8").match(/[\w./-]+-[\w-]{8,}\.(js|css)/g) ?? [];
  await until(`this build's /app/${page} is live`, async () => {
    const r = await get(`/app/${page === "index.html" ? "" : page}`);
    const live = await r.text();
    const missing = names.filter((n) => !live.includes(n));
    return missing.length ? `no ${missing[0]}; ${about(r, live)}` : null;
  });
}

// Browsers keep the viewer between visits (public/_headers).
const viewer = readFileSync(join(built, "classic.html"), "utf8").match(/\/app\/patina-\w+\.wasm/)[0];
await until("browsers keep the viewer", async () => {
  const kept = (await fetch(site + viewer, { method: "HEAD", signal: AbortSignal.timeout(60_000) })).headers.get("cache-control");
  return /immutable/.test(kept) ? null : `${viewer} has cache-control: ${kept}`;
});

if (/^\s*"ACCOUNTS_ORIGIN":\s*"http/m.test(readFileSync(join(built, "..", "..", "wrangler.jsonc"), "utf8"))) {
  await until("people can sign in", async () => {
    const { sign_in_url } = await getJson("/api/v1/server");
    if (!sign_in_url) return "/api/v1/server has no sign_in_url: is the Worker's secret ACCOUNTS_SECRET set?";
    const r = await fetch(site + sign_in_url, { redirect: "manual", signal: AbortSignal.timeout(60_000) });
    if (!(r.status >= 300 && r.status < 400)) return `${sign_in_url} answers ${r.status}`;
    return (await (await get("/")).text()).includes('id="sign-in"') ? null : "the front page has no place for Sign in";
  });
}

await until("the data catalog is live", async () => {
  const { datasets } = await getJson("/catalog-data/datasets.json");
  const r = await get(`/api/v1/projects/catalog.${datasets[0].id}.0/slides`);
  return r.ok && (await r.json()).length ? null : `${r.status} for ${datasets[0].id}`;
});

if (process.argv.includes("--tiles")) {
  const images = [];
  for (const p of await getJson("/api/v1/projects")) {
    for (const s of await getJson(`/api/v1/projects/${p.id}/slides`)) {
      const id = /\/images\/([0-9a-f]{20})/.exec(s.uri ?? "")?.[1];
      if (id) images.push(id);
    }
  }
  const id = images[Math.floor(Math.random() * images.length)];
  const info = await getJson(`/api/v1/images/${id}/info`);
  const { width, height } = info.levels[0];
  // The middle half, away from the slide's edges.
  const at = (n) => Math.floor((n / info.tile_size) * (0.25 + Math.random() / 2));
  await until("the tile server makes tiles", async () => {
    const r = await get(`/api/v1/images/${id}/tiles/0/${at(width)}/${at(height)}?enc=view`);
    if (r.ok) return void (await r.arrayBuffer());
    return `${r.status} ${await r.text()}`;
  });
}
