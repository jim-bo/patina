// The arithmetic of the site's books (ledger.js keeps them in a Durable
// Object), over any SQL handle, so it is tested without Cloudflare.

import { IDLE_MS, USD_PER_SECOND } from "../tiles/cost.js";

/** Time the Worker may go without asking again for a slide it has a lease
 * on; every lease is this much longer than the server stays up. */
export const LEASE_SLACK_MS = 20_000;
const LEASE_MS = IDLE_MS + LEASE_SLACK_MS;

const month = (now) => new Date(now).toISOString().slice(0, 7);
/** The first moment of the month after `now`'s, UTC. */
export function nextMonth(now) {
  const d = new Date(now);
  return new Date(Date.UTC(d.getUTCFullYear(), d.getUTCMonth() + 1, 1)).toISOString();
}

/** The books themselves, over a SQL handle (`exec(query, ...args)` giving
 * rows), so they can be tested without Cloudflare. */
export class Books {
  constructor(sql, { usd = 10, running = 8 } = {}) {
    this.sql = sql;
    this.usd = usd;
    this.running = running;
    sql.exec("CREATE TABLE IF NOT EXISTS lease (image TEXT PRIMARY KEY, until INTEGER NOT NULL)");
    sql.exec("CREATE TABLE IF NOT EXISTS month (month TEXT PRIMARY KEY, ms INTEGER NOT NULL)");
    sql.exec("CREATE TABLE IF NOT EXISTS slide (image TEXT PRIMARY KEY, bytes INTEGER NOT NULL DEFAULT 0, views REAL NOT NULL DEFAULT 0)");
  }

  used(now) {
    const [row] = [...this.sql.exec("SELECT ms FROM month WHERE month = ?", month(now))];
    return ((row?.ms ?? 0) / 1000) * USD_PER_SECOND;
  }

  /** May `image`'s tile server run from now until it would fall asleep?
   * Its time is charged now, once, however many ask. `paused`: this month's
   * money is spent; `busy`: too many are running. */
  lease(image, now) {
    this.sql.exec("DELETE FROM lease WHERE until <= ?", now);
    const [had] = [...this.sql.exec("SELECT until FROM lease WHERE image = ?", image)];
    const until = now + LEASE_MS;
    const ms = until - (had?.until ?? now);
    if (this.used(now) + (ms / 1000) * USD_PER_SECOND > this.usd) return { ok: false, why: "paused", until: nextMonth(now) };
    if (!had) {
      const [{ n }] = [...this.sql.exec("SELECT COUNT(*) AS n FROM lease")];
      if (n >= this.running) return { ok: false, why: "busy" };
    }
    this.sql.exec("INSERT INTO lease VALUES (?, ?) ON CONFLICT (image) DO UPDATE SET until = excluded.until", image, until);
    this.sql.exec("INSERT INTO month VALUES (?, ?) ON CONFLICT (month) DO UPDATE SET ms = ms + excluded.ms", month(now), ms);
    return { ok: true };
  }

  state(now) {
    const used = this.used(now);
    // Paused when not even one more visit fits.
    return { paused: used + (LEASE_MS / 1000) * USD_PER_SECOND > this.usd, used_usd: used, limit_usd: this.usd, until: nextMonth(now) };
  }

  /** Single tiles of `image` were stored in R2. */
  stored(image, bytes) {
    this.sql.exec("INSERT INTO slide (image, bytes) VALUES (?, ?) ON CONFLICT (image) DO UPDATE SET bytes = bytes + excluded.bytes", image, bytes);
  }

  viewed(image) {
    this.sql.exec("INSERT INTO slide (image, views) VALUES (?, 1) ON CONFLICT (image) DO UPDATE SET views = views + 1", image);
  }

  /** Every slide the books know: `{ image: [bytes of single tiles, views] }`. */
  slides() {
    return Object.fromEntries([...this.sql.exec("SELECT image, bytes, views FROM slide")].map((r) => [r.image, [r.bytes, r.views]]));
  }

  /** After a clean-up: `images`' single tiles are gone, and views fade, by
   * half in two weeks, so what was popular once does not stay for ever. */
  cleaned(images) {
    for (const i of images) this.sql.exec("UPDATE slide SET bytes = 0 WHERE image = ?", i);
    this.sql.exec("UPDATE slide SET views = views * 0.95");
    this.sql.exec("DELETE FROM slide WHERE bytes = 0 AND views < 0.05");
  }
}
