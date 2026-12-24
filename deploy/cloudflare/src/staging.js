// What a staging copy of the site runs (docs/view-only.md, "Staging"): the
// site's own Worker, with patina.bio's bucket open for reading only. A copy
// shows the real slides, and nothing it does can change or delete them.
import worker from "./worker.js";

/** An R2 bucket whose writes do nothing. */
export function readOnly(bucket) {
  return {
    get: (...args) => bucket.get(...args),
    head: (...args) => bucket.head(...args),
    list: (...args) => bucket.list(...args),
    put: async () => null,
    delete: async () => {},
  };
}

export default {
  fetch: (request, env, ctx) =>
    worker.fetch(request, { ...env, SNAPSHOT: readOnly(env.SNAPSHOT), TILES: readOnly(env.TILES) }, ctx),
};
