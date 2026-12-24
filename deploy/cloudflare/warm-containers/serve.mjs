// Inside the container: slides in, packs out.
//
//   GET /health
//   GET /pack?uri=...  the slide's pack; how it went is in X-Report (JSON).
//                      422 with that JSON when it cannot be made
//   GET /stats         processor seconds and most memory used so far
//
// One `patina-server pack-tiles` makes them all. A pack is deleted once it is
// sent, and nothing of the slides is kept.
import { spawn } from "node:child_process";
import { createReadStream, mkdtempSync, readFileSync, rmSync, statSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";

const tmp = mkdtempSync(join(tmpdir(), "warm-"));
process.on("exit", () => rmSync(tmp, { recursive: true, force: true }));
for (const s of ["SIGINT", "SIGTERM"]) process.on(s, () => process.exit(0));

const maker = spawn("patina-server", ["pack-tiles", "--out", join(tmp, "packs"), "--slides", process.env.SLIDES ?? "12"], {
  stdio: ["pipe", "pipe", "inherit"],
  env: { ...process.env, PATINA_STREAM_CACHE: "off", PATINA_CONFIG_DIR: join(tmp, "config"), RUST_LOG: "off" },
});
process.on("exit", () => maker.kill());
// Without it this machine is of no use: end, and a new one is started.
for (const e of ["error", "close"]) maker.on(e, (x) => (console.error("pack-tiles ended", x), process.exit(1)));

/** Address -> what waits for its report. */
const waiting = new Map();
createInterface({ input: maker.stdout }).on("line", (line) => {
  const r = JSON.parse(line);
  waiting.get(r.uri)?.(r);
  waiting.delete(r.uri);
});

function stats() {
  const status = readFileSync(`/proc/${maker.pid}/status`, "utf8");
  const f = readFileSync(`/proc/${maker.pid}/stat`, "utf8").split(") ")[1].split(" ");
  return { cpu_seconds: (Number(f[11]) + Number(f[12])) / 100, peak_mb: Math.round(Number(status.match(/VmHWM:\s*(\d+)/)?.[1] ?? 0) / 1000) };
}

async function pack(uri, res) {
  if (!uri || /\s/.test(uri)) return void res.writeHead(400).end();
  // Asked again after a lost connection, while it is still being made.
  if (waiting.has(uri)) return void res.writeHead(409).end();
  const { file, ...report } = await new Promise((done) => {
    waiting.set(uri, done);
    maker.stdin.write(`${uri}\n`);
  });
  if (report.error) return void res.writeHead(422, { "content-type": "application/json" }).end(JSON.stringify(report));
  const gone = () => rmSync(file, { force: true });
  res.on("close", gone);
  if (res.destroyed) return gone();
  res.writeHead(200, { "content-length": statSync(file).size, "x-report": JSON.stringify(report) });
  createReadStream(file).on("error", () => res.destroy()).pipe(res);
}

createServer((req, res) => {
  const url = new URL(req.url, "http://container");
  if (url.pathname === "/health") res.end("ok");
  else if (url.pathname === "/stats") res.end(JSON.stringify(stats()));
  else if (url.pathname === "/pack") pack(url.searchParams.get("uri"), res).catch(() => res.destroy());
  else res.writeHead(404).end();
}).listen(Number(process.env.PORT ?? 8080), "0.0.0.0");
