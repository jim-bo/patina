// The tile server container behind the view-only site: `patina-server
// tiles-only` (docs/view-only.md), one instance per image id, asleep when
// idle. The Worker asks it only for tiles that are in neither cache.

import { DurableObject } from "cloudflare:workers";

const PORT = 8080;
// Asleep after this long without a request; the next one waits a few
// seconds while it starts.
const IDLE_MS = 10 * 60 * 1000;

export class TileServer extends DurableObject {
  async ready() {
    const container = this.ctx.container;
    if (!container.running) {
      container.start({
        image: container.images.base,
        instance: this.env.TILE_INSTANCE || "standard-1",
        // It streams slides from the public datasets' buckets.
        enableInternet: true,
      });
    }
    container.setInactivityTimeout(IDLE_MS);
    const port = container.getTcpPort(PORT);
    for (let i = 0; i < 150; i++) {
      try {
        const r = await port.fetch("http://container/health");
        if (r.ok) return port;
      } catch {
        // Not listening yet.
      }
      await new Promise((r) => setTimeout(r, 200));
    }
    throw new Error("the tile server did not start");
  }

  async fetch(request) {
    const port = await this.ready();
    const url = new URL(request.url);
    const headers = new Headers(request.headers);
    headers.delete("host");
    return port.fetch(new Request(`http://container${url.pathname}${url.search}`, { headers }));
  }
}
