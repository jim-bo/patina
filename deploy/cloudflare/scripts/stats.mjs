// The site's visit statistics as two files of rows, for a page or a
// spreadsheet: visits.json (Cloudflare Web Analytics, without robots) and
// events.json (src/usage.js: slides opened, buttons used, seconds looking).
//
//   CLOUDFLARE_ACCOUNT_ID=... CLOUDFLARE_API_TOKEN=... \
//     node scripts/stats.mjs OUT_DIR [--days 90] [--since 2027-01-01] [--site https://patina.bio]
//
// The token needs "Account Analytics: Read". --since leaves out everything
// before a day, such as the one from which our own visits stopped counting
// (docs/view-only.md, "Leaving a browser out"). Days are UTC. The files hold
// totals, never a visitor, but are not for publishing.
import { mkdirSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";

const API = "https://api.cloudflare.com/client/v4";
const day = (ms) => new Date(ms).toISOString().slice(0, 10);

/** The first day to report: `days` back, but not before `since`. */
export function firstDay(now, days, since) {
  if (!(days >= 1 && days <= 90)) throw new Error("--days is 1 to 90, how long Cloudflare keeps the counts");
  if (since && !/^\d{4}-\d\d-\d\d$/.test(since)) throw new Error("--since is a day, as 2027-01-01");
  const from = day(now - (days - 1) * 86_400_000);
  return since && since > from ? since : from;
}

/** Every day from `from` to `to`. */
export function daysFrom(from, to) {
  const all = [];
  for (let at = Date.parse(from); at <= Date.parse(to); at += 86_400_000) all.push(day(at));
  return all;
}

/** Web Analytics' answer as rows. */
export const visitRows = (groups, host) =>
  groups.map(({ count, sum, dimensions: d }) => ({
    day: d.date,
    page: d.requestPath,
    country: d.countryName || "Unknown",
    device: d.deviceType || "unknown",
    from: !d.refererHost ? "Direct or unknown" : d.refererHost === host ? "This site" : d.refererHost,
    views: count,
    visits: sum.visits,
  }));

/** The usage rows, with slides' and projects' names where the site has them. */
export const eventRows = (rows, names) =>
  rows.map((r) => ({
    day: r.day.slice(0, 10),
    event: r.event,
    project: names.get(r.project) ?? r.project,
    slide: names.get(`${r.project}/${r.slide}`) ?? r.slide,
    where: r.page,
    device: r.device,
    detail: r.detail,
    count: Number(r.n),
    seconds: r.event === "look" ? Number(r.seconds) : 0,
  }));

async function main() {
  const { values: opt, positionals } = parseArgs({
    allowPositionals: true,
    options: { days: { type: "string", default: "90" }, since: { type: "string" }, site: { type: "string", default: "https://patina.bio" } },
  });
  const [out] = positionals;
  const account = process.env.CLOUDFLARE_ACCOUNT_ID;
  if (!out || !account) throw new Error("needs OUT_DIR, and CLOUDFLARE_ACCOUNT_ID in the environment");
  const from = firstDay(Date.now(), Number(opt.days), opt.since);
  const headers = { "content-type": "application/json" };
  if (process.env.CLOUDFLARE_API_TOKEN) headers.authorization = `Bearer ${process.env.CLOUDFLARE_API_TOKEN}`;
  const post = async (path, body) => {
    const r = await fetch(API + path, { method: "POST", headers, body });
    const text = await r.text();
    if (!r.ok) throw new Error(`Cloudflare answered ${r.status}: ${text.slice(0, 300)}`);
    return JSON.parse(text);
  };

  const host = new URL(opt.site).host;
  const LIMIT = 10_000;
  // Each day on its own: asked about a longer span, Cloudflare may answer
  // from a sample, and small counts come back as tens or nothing.
  const groups = [];
  const all = daysFrom(from, day(Date.now()));
  for (let i = 0; i < all.length; i += 15) {
    const parts = all.slice(i, i + 15).map((d, n) => `d${n}: rumPageloadEventsAdaptiveGroups(limit: 1000, filter: { date: "${d}", requestHost: $host, bot: 0 }) {
      count avg { sampleInterval } sum { visits } dimensions { date requestPath countryName deviceType refererHost } }`);
    const asked = await post("/graphql", JSON.stringify({
      query: `query ($account: string!, $host: string!) { viewer { accounts(filter: { accountTag: $account }) { ${parts.join("\n")} } } }`,
      variables: { account, host },
    }));
    if (asked.errors?.length) throw new Error(asked.errors.map((e) => e.message).join("; "));
    for (const rows of Object.values(asked.data.viewer.accounts[0])) {
      if (rows.length >= 1000) throw new Error("more visits in a day than one answer holds");
      groups.push(...rows);
    }
  }
  const sampled = new Set(groups.filter((g) => g.avg.sampleInterval > 1).map((g) => g.dimensions.date));
  if (sampled.size) console.log(`estimated by Cloudflare from a sample: ${[...sampled].join(", ")}`);

  const { data } = await post(`/accounts/${account}/analytics_engine/sql`, `SELECT toStartOfInterval(timestamp, INTERVAL '1' DAY) AS day,
      blob1 AS event, blob2 AS project, blob3 AS slide, blob4 AS page, blob6 AS device, if(blob1 = 'look', '', blob7) AS detail,
      SUM(_sample_interval) AS n, SUM(double5 * _sample_interval) AS seconds
    FROM patina_usage WHERE timestamp >= toDateTime('${from} 00:00:00')
    GROUP BY day, event, project, slide, page, device, detail ORDER BY day LIMIT ${LIMIT} FORMAT JSON`);
  if (data.length >= LIMIT) throw new Error("more events than one answer holds; ask for fewer --days");

  const names = new Map();
  const get = async (path) => {
    const r = await fetch(`${opt.site}/api/v1/projects${path}`);
    return r.ok ? r.json() : null;
  };
  for (const id of new Set(data.map((r) => r.project).filter(Boolean))) {
    const at = `/${encodeURIComponent(id)}`;
    const project = await get(at);
    const name = project?.name ?? project?.info?.name;
    if (name) names.set(id, name);
    for (const s of (await get(`${at}/slides`)) ?? []) names.set(`${id}/${s.id}`, s.name);
  }

  mkdirSync(out, { recursive: true });
  for (const [name, rows] of [["visits", visitRows(groups, host)], ["events", eventRows(data, names)]]) {
    writeFileSync(join(out, `${name}.json`), JSON.stringify({ rows, meta: [{ label: "From", value: from }] }));
    console.log(`${name}.json: ${rows.length} rows from ${from}`);
  }
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) await main();
