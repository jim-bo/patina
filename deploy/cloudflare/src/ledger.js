// The site's books: one Durable Object that knows how long tile servers
// have run this month, how much each slide keeps in R2 and how often each is
// opened. The Worker asks it before starting a tile server, so the monthly
// limit holds; the daily clean-up (cleanup.js) asks it what to delete.
//
// Nothing here is about a visitor: it counts slides.

import { DurableObject } from "cloudflare:workers";
import { Books } from "./books.js";

export class Ledger extends DurableObject {
  constructor(ctx, env) {
    super(ctx, env);
    this.books = new Books(ctx.storage.sql, { usd: Number(env.RENDER_USD || 10), running: Number(env.RENDER_AT_ONCE || 8) });
  }
  lease(image) {
    return this.books.lease(image, Date.now());
  }
  state() {
    return this.books.state(Date.now());
  }
  stored(image, bytes) {
    this.books.stored(image, bytes);
  }
  viewed(image) {
    this.books.viewed(image);
  }
  slides() {
    return this.books.slides();
  }
  cleaned(images) {
    this.books.cleaned(images);
  }
}
