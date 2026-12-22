// The tile server container behind the view-only site: `patina-server
// tiles-only` (docs/view-only.md), one instance per image id, asleep when
// idle. The Worker asks it only for tiles that are in neither cache.

import { DurableObject } from "cloudflare:workers";

const PORT = 8080;
// Asleep after this long without a request; the next one waits a few
// seconds while it starts.
const IDLE_MS = 10 * 60 * 1000;
// A container that says it is running but has not answered for this long is
// stopped and started again. Longer than a cold start takes.
const STUCK_MS = 20 * 1000;
const START_MS = 30 * 1000;
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

export class TileServer extends DurableObject {
  /** The container's port, once it answers. Requests that arrive together
   * wait for the same start. */
  ready() {
    this.starting ??= this.start().finally(() => (this.starting = undefined));
    return this.starting;
  }

  async start() {
    const container = this.ctx.container;
    if (container.running) {
      const port = await this.answering(STUCK_MS);
      if (port) return port;
      console.warn("the tile server is running but does not answer; restarting it");
      await container.destroy();
    }
    container.start({
      image: container.images.base,
      instance: this.env.TILE_INSTANCE || "standard-1",
      // It streams slides from the public datasets' buckets.
      enableInternet: true,
    });
    const port = await this.answering(START_MS);
    if (!port) throw new Error("the tile server did not start");
    return port;
  }

  /** The port when the container answers within `ms`, else null. */
  async answering(ms) {
    const container = this.ctx.container;
    const until = Date.now() + ms;
    while (Date.now() < until) {
      try {
        const port = container.getTcpPort(PORT);
        const r = await port.fetch("http://container/health", { signal: AbortSignal.timeout(2000) });
        if (r.ok) return port;
      } catch {
        // Not listening yet.
      }
      await sleep(200);
    }
    return null;
  }

  async fetch(request) {
    const url = new URL(request.url);
    const headers = new Headers(request.headers);
    headers.delete("host");
    const ask = async () => {
      const port = await this.ready();
      this.ctx.container.setInactivityTimeout(IDLE_MS);
      return port.fetch(new Request(`http://container${url.pathname}${url.search}`, { headers }));
    };
    // A connection lost on the way (the container just went to sleep or
    // restarted) is tried once more; tiles are only read, so that is safe.
    try {
      return await ask();
    } catch (e) {
      console.warn(`asking the tile server again: ${e}`);
      return ask();
    }
  }
}
