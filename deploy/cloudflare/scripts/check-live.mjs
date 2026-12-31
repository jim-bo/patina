// After a deploy: is the new site live, and do tiles work? Waits up to two
// minutes for each.
//
//   node scripts/check-live.mjs https://patina.bio [--tiles]
//
// Compares the live /app/ page with public/app/index.html, which names this
// build's files, and asks that a site set up for accounts (ACCOUNTS_ORIGIN in
// wrangler.jsonc) lets people sign in, from its front page too. --tiles also asks for a full-resolution tile at a random
// place of a published slide, so most likely one the tile server must make.
//
// Cloudflare may take the machine this runs on for a bot, and answer every
// request itself with a challenge. The site can't be seen from there then, so
// Cloudflare is asked instead (CLOUDFLARE_ACCOUNT_ID, CLOUDFLARE_API_TOKEN)
// whether the Worker deployed just now serves everyone, with its secret.
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const site = process.argv[2].replace(/\/$/, "");
const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const built = join(root, "public", "app");
const tiles = process.argv.includes("--tiles");
const accounts = /^\s*"ACCOUNTS_ORIGIN":\s*"http/m.test(readFileSync(join(root, "wrangler.jsonc"), "utf8"));
const get = (path) => fetch(site + path, { headers: { "cache-control": "no-cache" }, signal: AbortSignal.timeout(60_000) });
/** Cloudflare's own mark on an answer that never reached the site. */
const challenged = (r) => r.headers.get("cf-mitigated") === "challenge";
const getJson = async (path) => {
  const r = await get(path);
  const text = await r.text();
  try {
    return JSON.parse(text);
  } catch {
    throw new Error(`${path} is not JSON: ${about(r, text)}`);
  }
};
const start = Date.now();
/** What came, for the log: which answer it was and where it was made. */
const about = (r, text) => `${r.status}, ${text.length} characters, ${[...r.headers].filter(([k]) => k.startsWith("cf-") || k === "age").map(([k, v]) => `${k}: ${v}`).join(", ")}`;

const fail = (why) => {
  console.log(`::error::${why}`);
  process.exitCode = 1;
};

async function until(what, check, seconds = 120) {
  const deadline = Date.now() + seconds * 1000;
  for (;;) {
    let why;
    try {
      why = await check();
    } catch (e) {
      why = String(e);
    }
    if (!why) return console.log(`${what}: yes, after ${Math.round((Date.now() - start) / 1000)} s`);
    // The other questions are still asked, so that one failure hides none.
    if (Date.now() > deadline) return fail(`${what}: no (${why})`);
    console.log(`${what}: not yet (${why})`);
    await new Promise((r) => setTimeout(r, 3000));
  }
}

if (await get("/app/").then(challenged, () => false)) await askCloudflare();
else await askSite();

/** What can be known of the deploy without seeing the site. */
async function askCloudflare() {
  const { CLOUDFLARE_ACCOUNT_ID: account, CLOUDFLARE_API_TOKEN: token, CLOUDFLARE_API_BASE_URL: base = "https://api.cloudflare.com/client/v4" } = process.env;
  const { name } = JSON.parse(readFileSync(join(root, "wrangler.generated.json"), "utf8"));
  if (!account || !token) return fail(`Cloudflare's bot check answers in place of ${site}, and there is no CLOUDFLARE_ACCOUNT_ID and CLOUDFLARE_API_TOKEN to ask Cloudflare instead`);
  const ask = async (what) => {
    const r = await fetch(`${base}/accounts/${account}/workers/scripts/${name}/${what}`, { headers: { authorization: `Bearer ${token}` }, signal: AbortSignal.timeout(60_000) });
    if (!r.ok) throw new Error(`${r.status} for ${name}'s ${what}`);
    return (await r.json()).result;
  };
  await until(`${name} was deployed just now and serves everyone`, async () => {
    const { deployments } = await ask("deployments");
    const last = deployments.reduce((a, b) => (Date.parse(a.created_on) > Date.parse(b.created_on) ? a : b));
    if (last.versions.length !== 1 || last.versions[0].percentage !== 100) return `the last deploy serves ${last.versions.map((v) => `${v.percentage}%`).join(" and ")}`;
    // This runs right after the deploy, on another clock.
    const minutes = (Date.now() - Date.parse(last.created_on)) / 60_000;
    return minutes > 15 ? `the last deploy was at ${last.created_on}` : null;
  }, 10);
  // Without it the site offers no sign-in, and nothing else says so.
  if (accounts) await until("the secret for accounts is set", async () => ((await ask("secrets")).some((s) => s.name === "ACCOUNTS_SECRET") ? null : `${name} has no ACCOUNTS_SECRET, so nobody can sign in`), 10);
  const unseen = ["the new pages", accounts && "sign-in and the front page's Sign in button", "the data catalog", tiles && "tiles"].filter(Boolean);
  console.log(`::warning::The site itself was not checked: Cloudflare takes this machine for a bot and answers in place of ${site}. Not seen: ${unseen.join(", ")}. Look at them in a browser.`);
}

async function askSite() {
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

  // They keep the viewer between visits (public/_headers).
  const viewer = readFileSync(join(built, "classic.html"), "utf8").match(/\/app\/patina-\w+\.wasm/)[0];
  await until("browsers keep the viewer", async () => {
    const kept = (await fetch(site + viewer, { method: "HEAD", signal: AbortSignal.timeout(60_000) })).headers.get("cache-control");
    return /immutable/.test(kept) ? null : `${viewer} has cache-control: ${kept}`;
  });

  if (accounts) {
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

  if (!tiles) return;
  let tile;
  await until("the tile server makes tiles", async () => {
    tile ??= await someTile();
    const r = await get(tile);
    if (r.ok) return void (await r.arrayBuffer());
    return `${r.status} ${await r.text()}`;
  });
}

/** The address of a full-resolution tile, the same one at every try. */
async function someTile() {
  const images = [];
  for (const p of await getJson("/api/v1/projects")) {
    for (const s of await getJson(`/api/v1/projects/${p.id}/slides`)) {
      const id = /\/images\/([0-9a-f]{20})/.exec(s.uri ?? "")?.[1];
      if (id) images.push(id);
    }
  }
  if (!images.length) throw new Error("no published slide to ask a tile of");
  const id = images[Math.floor(Math.random() * images.length)];
  const info = await getJson(`/api/v1/images/${id}/info`);
  const { width, height } = info.levels[0];
  // The middle half, away from the slide's edges.
  const at = (n) => Math.floor((n / info.tile_size) * (0.25 + Math.random() / 2));
  return `/api/v1/images/${id}/tiles/0/${at(width)}/${at(height)}?enc=view`;
}
