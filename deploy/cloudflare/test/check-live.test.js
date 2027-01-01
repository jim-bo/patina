// The check after a deploy (scripts/check-live.mjs), against a stand-in site.
import { test } from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { cpSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const PAGE = '<script src="/app/shell/assets/index-AAAAAAAA.js"></script><link href="/app/patina-0123456789abcdef_bg.wasm"><a id="sign-in"></a>';

/** Runs the check on a site that `answer`s, and a Cloudflare that says `cloudflare`. */
async function check(t, answer, cloudflare = {}) {
  const root = mkdtempSync(join(tmpdir(), "check-live-"));
  mkdirSync(join(root, "public", "app"), { recursive: true });
  cpSync(fileURLToPath(new URL("../scripts/check-live.mjs", import.meta.url)), join(root, "scripts", "check-live.mjs"));
  writeFileSync(join(root, "wrangler.jsonc"), '{\n  "ACCOUNTS_ORIGIN": "https://accounts.example.org"\n}');
  writeFileSync(join(root, "wrangler.generated.json"), '{ "name": "site" }');
  for (const page of ["index.html", "classic.html"]) writeFileSync(join(root, "public", "app", page), PAGE);
  const asked = [];
  const server = createServer((req, res) => {
    asked.push(req.url);
    const api = /^\/cf\/accounts\/acc\/workers\/scripts\/site\/(\w+)$/.exec(req.url)?.[1];
    const [status, headers, body] = api ? [200, {}, JSON.stringify({ result: cloudflare[api] })] : answer(req.url);
    res.writeHead(status, headers).end(body);
  });
  await new Promise((r) => server.listen(0, "127.0.0.1", r));
  const at = `http://127.0.0.1:${server.address().port}`;
  t.after(() => (server.close(), server.closeAllConnections(), rmSync(root, { recursive: true })));
  const run = spawn(process.execPath, [join(root, "scripts", "check-live.mjs"), at], {
    env: { PATH: process.env.PATH, CLOUDFLARE_ACCOUNT_ID: "acc", CLOUDFLARE_API_TOKEN: "t", CLOUDFLARE_API_BASE_URL: `${at}/cf` },
  });
  let log = "";
  run.stdout.on("data", (d) => (log += d));
  run.stderr.on("data", (d) => (log += d));
  const code = await new Promise((r) => run.on("close", r));
  return { code, log, asked };
}

const challenge = () => [403, { "cf-mitigated": "challenge" }, "<!DOCTYPE html>Just a moment"];
const now = (percentage = 100, at = Date.now()) => ({ deployments: [{ created_on: new Date(at).toISOString(), versions: [{ version_id: "v", percentage }] }] });
const secrets = [{ name: "ACCOUNTS_SECRET", type: "secret_text" }];

test("a machine taken for a bot asks Cloudflare, and says what was not seen", { concurrency: true }, async (t) => {
  await Promise.all([
    t.test("a good deploy passes, with a warning", async (t) => {
      const { code, log, asked } = await check(t, challenge, { deployments: now(), secrets });
      assert.equal(code, 0, log);
      assert.match(log, /::warning::The site itself was not checked.*Sign in button/);
      assert.equal(asked.filter((u) => !u.startsWith("/cf/")).length, 1, "it keeps asking a site that turns it away");
    }),
    t.test("a site that lost its secret fails", async (t) => {
      const { code, log } = await check(t, challenge, { deployments: now(), secrets: [] });
      assert.equal(code, 1, log);
      assert.match(log, /::error::.*ACCOUNTS_SECRET/);
    }),
    t.test("an old deploy fails", async (t) => {
      const { code, log } = await check(t, challenge, { deployments: now(100, Date.now() - 3_600_000), secrets });
      assert.equal(code, 1, log);
    }),
  ]);
});

test("a site that answers is looked at itself", async (t) => {
  const json = (x) => [200, { "content-type": "application/json" }, JSON.stringify(x)];
  const { code, log, asked } = await check(t, (url) =>
    url === "/api/v1/server" ? json({ sign_in_url: "/sign-in" })
    : url === "/sign-in" ? [302, { location: "/" }, ""]
    : url === "/catalog-data/datasets.json" ? json({ datasets: [{ id: "x" }] })
    : url === "/api/v1/projects/catalog.x.0/slides" ? json([{}])
    : url.endsWith(".wasm") ? [200, { "cache-control": "public, max-age=31536000, immutable" }, ""]
    : [200, {}, PAGE]);
  assert.equal(code, 0, log);
  assert.match(log, /people can sign in: yes/);
  assert.match(log, /the data catalog is live: yes/);
  assert.match(log, /browsers keep the viewer: yes/);
  assert.ok(!asked.some((u) => u.startsWith("/cf/")) && !log.includes("::warning::"));
});
