// The view-only site (patina.bio) on this machine: the real Worker over a
// published snapshot in a folder, with /app/ laid out by
// deploy/cloudflare/scripts/app.sh. For the browser checks beside this file.
import { execFileSync } from "node:child_process";
import { cpSync, existsSync, mkdtempSync, readFileSync, statSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { extname, join, resolve } from "node:path";
import { pathToFileURL } from "node:url";

/// Serve `snap` with the web build in `dist`: { origin, work (a scratch
/// folder), close }.
export async function serveSnapshot(snap, dist) {
  const work = mkdtempSync(join(tmpdir(), "patina-radiology-site-"));
  const site = join(work, "site");
  cpSync("deploy/cloudflare/public", site, { recursive: true });
  execFileSync("deploy/cloudflare/scripts/app.sh", [dist, join(site, "app")], { stdio: "inherit" });
  const file = (dir, path) => {
    const p = resolve(dir, "." + path);
    return p.startsWith(resolve(dir) + "/") && existsSync(p) && statSync(p).isFile() ? readFileSync(p) : null;
  };
  const bucket = {
    async get(key) {
      const b = file(snap, "/" + key);
      return b && {
        httpMetadata: {},
        arrayBuffer: async () => b.buffer.slice(b.byteOffset, b.byteOffset + b.length),
        text: async () => b.toString("utf8"),
        body: new Blob([b]).stream(),
      };
    },
    async put() {},
  };
  const TYPES = { ".html": "text/html", ".js": "text/javascript", ".css": "text/css", ".wasm": "application/wasm", ".svg": "image/svg+xml", ".jpg": "image/jpeg", ".png": "image/png", ".json": "application/json" };
  const env = {
    SNAPSHOT: bucket,
    TILES: bucket,
    ASSETS: {
      async fetch(request) {
        let path = decodeURIComponent(new URL(request.url).pathname);
        if (path.endsWith("/")) path += "index.html";
        const b = file(site, path);
        return b
          ? new Response(b, { headers: { "content-type": TYPES[extname(path)] ?? "application/octet-stream" } })
          : new Response("not found", { status: 404 });
      },
    },
  };
  const worker = (await import(pathToFileURL(resolve("deploy/cloudflare/src/worker.js")).href)).default;
  const http = createServer(async (req, res) => {
    try {
      const body = req.method === "GET" || req.method === "HEAD" ? undefined : req;
      const request = new Request(origin + req.url, { method: req.method, headers: req.headers, body, duplex: "half" });
      const r = await worker.fetch(request, env, { waitUntil: (p) => p?.catch?.(() => {}) });
      res.writeHead(r.status, Object.fromEntries(r.headers));
      res.end(Buffer.from(await r.arrayBuffer()));
    } catch (e) {
      res.writeHead(500).end(String(e));
    }
  });
  await new Promise((ok) => http.listen(0, "127.0.0.1", ok));
  const origin = `http://127.0.0.1:${http.address().port}`;
  return { origin, work, close: () => http.close() };
}
