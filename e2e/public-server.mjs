#!/usr/bin/env node
// The setup for a public server (deploy/docker-compose.yml) counts each
// visitor under their own address, and not all of them under the tunnel's:
//
//   node e2e/public-server.mjs [--image NAME] [--keep]
//
// Both containers run as the file lays them out, with curl in the place of
// cloudflared: it sends what cloudflared would, from where cloudflared is, to
// the address docs/deploy.md gives the tunnel. Two guests a day are let in
// from each address. Needs Docker with compose; takes half a minute.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { chmodSync, cpSync, mkdirSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const args = process.argv.slice(2);
const image = args.includes("--image") ? args[args.indexOf("--image") + 1] : "ghcr.io/jim-bo/patina-server:latest";

const service = /Service: `(http:[^`]+)`/.exec(readFileSync(join(ROOT, "docs/deploy.md"), "utf8"))?.[1];
assert.ok(service, "docs/deploy.md names the tunnel's service");
const proxy = /^trusted_proxy = .*$/m.exec(readFileSync(join(ROOT, "deploy/server.toml"), "utf8"))?.[0];
assert.ok(proxy, "deploy/server.toml says that the server is behind Cloudflare");

const dir = mkdtempSync(join(tmpdir(), "patina-public-"));
cpSync(join(ROOT, "deploy/docker-compose.yml"), join(dir, "docker-compose.yml"));
mkdirSync(join(dir, "data"));
// The server in the image is not root.
chmodSync(join(dir, "data"), 0o777);
writeFileSync(join(dir, "data/server.toml"), `[server]\n${proxy}\n[guests]\nenabled = true\nper_hour = 100\nper_address_per_day = 2\n`);
writeFileSync(
  join(dir, "docker-compose.override.yml"),
  JSON.stringify({
    services: {
      patina: { image, restart: "no" },
      cloudflared: { image: "curlimages/curl:latest", restart: "no", entrypoint: ["sleep"], command: ["600"] },
    },
  }),
);
const env = { ...process.env, TUNNEL_TOKEN: "none", COMPOSE_PROJECT_NAME: dir.split("-").pop().toLowerCase() + "-public" };
const compose = (...argv) => execFileSync("docker", ["compose", ...argv], { cwd: dir, env, encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] }).trim();
/// What the server answers to a request that cloudflared passes on.
const ask = (path, visitor, ...more) =>
  Number(compose("exec", "-T", "cloudflared", "curl", "-s", "-o", "/dev/null", "-w", "%{http_code}",
    "-H", `CF-Connecting-IP: ${visitor}`, ...more, `${service}/api/v1${path}`));
const guest = (visitor) => ask("/auth/session", visitor, "-H", "content-type: application/json", "-H", "x-patina-csrf: 1", "-d", '{"guest":true,"client":"e2e"}');

try {
  compose("up", "-d");
  // Only this one is tried again: curl would wait an hour after a refusal.
  assert.equal(ask("/server", "203.0.113.1", "--retry", "20", "--retry-connrefused", "--retry-delay", "1"), 200, "the tunnel reaches the server");
  const seen = ["203.0.113.1", "203.0.113.1", "203.0.113.1", "203.0.113.2", "203.0.113.2"].map((v) => guest(v) < 300);
  assert.deepEqual(seen, [true, true, false, true, true], "two guests a day from each address, whoever else came");
  console.log("public server: each visitor is counted under their own address");
} catch (e) {
  if (e.stderr) console.error(String(e.stderr));
  try { console.error(compose("logs", "--no-color", "--tail", "40")); } catch {}
  throw e;
} finally {
  if (args.includes("--keep")) console.log(`kept in ${dir}`);
  else {
    compose("down", "--timeout", "3");
  }
}
