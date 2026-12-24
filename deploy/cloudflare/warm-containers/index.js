// The patina-warm Worker (docs/view-only.md, "On Cloudflare"): machines that
// prepare catalog slides and put their packs in the bucket PACKS. Put up for
// one run by .github/workflows/view-only-catalog.yml, which deletes it after.
//
//   POST /machine/N/work   { slides: [{ key, uri }], at_once } -> a line of
//                          JSON per slide, as each is stored
//   GET  /machine/N/health   start the machine
//   GET  /machine/N/stats
//   POST /machine/N/stop
//
// Every request needs the run's own TOKEN: this Worker costs money and writes.
import { DurableObject } from "cloudflare:workers";

const PORT = 8080;
const START_MS = 90 * 1000;
/** A machine nobody asks for this long goes away, also when the run that
 * started it is gone. */
const IDLE_MS = 2 * 60 * 1000;
const KEY = /^packs\/overview\/\d+\/([0-9a-f]{20})\.pack$/;
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

export class Machine extends DurableObject {
  /** The container's port, once it answers. */
  ready() {
    this.starting ??= this.start().finally(() => (this.starting = undefined));
    return this.starting;
  }

  async start() {
    const { container } = this.ctx;
    if (!container.running) {
      container.start({ image: container.images.base, instance: this.env.INSTANCE, enableInternet: true });
    }
    const until = Date.now() + START_MS;
    while (Date.now() < until) {
      try {
        const port = container.getTcpPort(PORT);
        if ((await port.fetch("http://container/health", { signal: AbortSignal.timeout(2000) })).ok) {
          container.setInactivityTimeout(IDLE_MS);
          return port;
        }
      } catch {
        // Not listening yet.
      }
      await sleep(300);
    }
    if (container.running) await container.destroy();
    throw new Error("the machine did not start");
  }

  /** Make one slide's pack and store it; what is told of it. */
  async one({ key, uri }) {
    const image = key.match(KEY)[1];
    try {
      const port = await this.ready();
      const r = await port.fetch(`http://container/pack?uri=${encodeURIComponent(uri)}`);
      if (r.status === 422) return await r.json();
      if (!r.ok) throw new Error(`the machine answered ${r.status}`);
      const report = JSON.parse(r.headers.get("x-report"));
      const size = Number(r.headers.get("content-length"));
      if (report.image !== image) throw new Error(`asked for ${image}, got ${report.image}`);
      const began = Date.now();
      // Of a known length, so R2 refuses one that is cut short.
      const stored = await this.env.PACKS.put(key, r.body.pipeThrough(new FixedLengthStream(size)));
      if (stored?.size !== size) throw new Error("not stored whole");
      return { ...report, size, storing_ms: Date.now() - began };
    } catch (e) {
      // `again`: not about the slide itself.
      return { image, uri, error: String(e?.message ?? e), again: true };
    }
  }

  work({ slides, at_once }) {
    const { readable, writable } = new TransformStream();
    const out = writable.getWriter();
    const text = new TextEncoder();
    let next = 0;
    let gone = false;
    const lane = async () => {
      while (!gone && next < slides.length) {
        const report = await this.one(slides[next++]);
        // The run was stopped: start no more slides.
        await out.write(text.encode(`${JSON.stringify(report)}\n`)).catch(() => (gone = true));
      }
    };
    this.ctx.waitUntil(Promise.all(Array.from({ length: at_once }, lane)).then(() => out.close()).catch(() => {}));
    return new Response(readable, { headers: { "content-type": "application/x-ndjson" } });
  }

  async fetch(request) {
    const what = new URL(request.url).pathname.split("/")[3];
    if (what === "work") return this.work(await request.json());
    if (what === "stop") {
      if (this.ctx.container.running) await this.ctx.container.destroy();
      return new Response("stopped");
    }
    try {
      const port = await this.ready();
      return port.fetch(`http://container/${what}`);
    } catch (e) {
      return new Response(String(e?.message ?? e), { status: 503 });
    }
  }
}

/** Compared by hash, so the time taken tells nothing. */
async function allowed(request, token) {
  if (!token) return false;
  const hash = async (s) => new Uint8Array(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(s)));
  const [a, b] = await Promise.all([hash(request.headers.get("authorization") ?? ""), hash(`Bearer ${token}`)]);
  return a.reduce((d, x, i) => d | (x ^ b[i]), 0) === 0;
}

export default {
  async fetch(request, env) {
    if (!(await allowed(request, env.TOKEN))) return new Response("not found", { status: 404 });
    const [, n, what] = new URL(request.url).pathname.match(/^\/machine\/(\d{1,3})\/(work|health|stats|stop)$/) ?? [];
    if (!what || (request.method === "POST") !== ["work", "stop"].includes(what)) return new Response("not found", { status: 404 });
    if (what === "work") {
      const { slides, at_once } = await request.clone().json();
      if (!(at_once >= 1 && at_once <= 6) || !slides?.length || slides.length > 500 || !slides.every((s) => KEY.test(s.key))) {
        return new Response("not a list of slides", { status: 400 });
      }
    }
    // Beside the slides, which are in Virginia.
    const machine = env.MACHINE.get(env.MACHINE.idFromName(n), { locationHint: "enam" });
    return machine.fetch(request);
  },
};
