// Entry point of the tile server's own Worker, patina-tiles. It has no
// address: the site's Worker (../src/worker.js) reaches TileServer through
// its TILE_SERVER binding.
export { TileServer } from "./container.js";

export default {
  fetch() {
    return new Response("not found", { status: 404 });
  },
};
