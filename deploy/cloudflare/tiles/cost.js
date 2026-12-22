// What the tile server costs while it runs, for the site's monthly limit
// (../src/ledger.js). Beside container.js because the two must agree.

/** Asleep after this long without a request; the next one waits a few
 * seconds while it starts. Every visit to a slide pays for this tail. */
export const IDLE_MS = 3 * 60 * 1000;

/** US dollars a second for a `standard-1` instance (TILE_INSTANCE in
 * wrangler.jsonc): 4 GiB of memory, 8 GB of disk and, as if it were busy
 * the whole time, half a vCPU. Cloudflare Containers pricing, December
 * 2026; the plan's included hours are left out, so this errs high. */
export const USD_PER_SECOND = 4 * 0.0000025 + 8 * 0.00000007 + 0.5 * 0.00002;
