import assert from "node:assert/strict";
import test from "node:test";
import { placeOf, startView, tilesAt } from "./still.js";

const info = { tile_size: 512, levels: [1, 2, 4, 8].map((d) => ({ width: 4096 / d, height: 2048 / d, downsample: d })) };
const size = [4096, 2048];
const none = { left: 0, right: 0, top: 0, bottom: 0 };

test("a slide starts whole, in the middle of the part nothing covers", () => {
  // The numbers of fit_clear_centres_in_the_uncovered_part in viewport.rs.
  const stage = { w: 800, h: 600 };
  const p = placeOf(size, stage, startView(size, stage, { ...none, left: 300, bottom: 100 }));
  assert.ok(Math.abs(p.left + p.width / 2 - 550) < 1e-6 && Math.abs(p.top + p.height / 2 - 250) < 1e-6);
  assert.ok(Math.abs(p.width - 475) < 1e-6);
});

test("a link's view is kept", () => {
  assert.deepEqual(startView(size, { w: 800, h: 600 }, none, [1000, 900, 2]), [1000, 900, 2]);
});

test("tiles fill the window at the link's view, and no more than that", () => {
  const stage = { w: 800, h: 600 };
  const tiles = tilesAt(info, stage, [2048, 1024, 1]);
  assert.ok(tiles.every((t) => t.level === 0));
  assert.deepEqual([...new Set(tiles.map((t) => t.col))], [3, 4]);
  assert.deepEqual([...new Set(tiles.map((t) => t.row))], [1, 2]);
  assert.deepEqual([tiles[0].left, tiles[0].top, tiles[0].width], [400 - 512, 300 - 512, 512]);
});

test("a whole slide comes from a coarse level, cut off at its edge", () => {
  const stage = { w: 800, h: 600 };
  const odd = { tile_size: 512, levels: [{ width: 4000, height: 2000, downsample: 1 }, { width: 1000, height: 500, downsample: 4 }] };
  const tiles = tilesAt(odd, stage, startView([4000, 2000], stage, none));
  assert.deepEqual(tiles.map((t) => [t.level, t.col, t.row]), [[1, 0, 0], [1, 1, 0]]);
  const right = tiles[1].left + tiles[1].width;
  assert.ok(Math.abs(right - 780) < 1e-6);
});

test("a large window takes a coarser level instead of many tiles", () => {
  assert.ok(tilesAt({ tile_size: 128, levels: info.levels }, { w: 4000, h: 2000 }, [2048, 1024, 1]).length <= 24);
});

test("a view beside the slide has no tiles", () => {
  assert.deepEqual(tilesAt(info, { w: 800, h: 600 }, [90000, 0, 1]), []);
});
