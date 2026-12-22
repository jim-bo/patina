// scripts/warm.mjs: which tiles it makes, and what it does when some fail.

import { test } from "node:test";
import assert from "node:assert/strict";
import { fetchTile, tiles, warm } from "../scripts/warm.mjs";

const IMG = "0123456789abcdef0123";
const levels = [{ width: 1025, height: 512 }, { width: 513, height: 256 }];

test("every tile of every level, coarsest first, under the Worker's names", () => {
  const rgb = [...tiles(IMG, { tile_size: 512, levels, channels: "Rgb" })];
  assert.deepEqual(rgb.map((t) => t.key), ["1/0/0", "1/1/0", "0/0/0", "0/1/0", "0/2/0"].map((k) => `tiles/${IMG}/${k}`));
  const multi = [...tiles(IMG, { tile_size: 512, levels, channels: { Multi: { channels: [{}, {}] } } })];
  assert.equal(multi.length, 10);
  assert.deepEqual(multi[1], { key: `tiles/${IMG}/1/0/0.c1.view`, path: `/api/v1/images/${IMG}/tiles/1/0/0?c=1&enc=view` });
});

test("a failing tile is tried again, with the slide's address", async () => {
  let n = 0;
  const get = async (_, { headers }) => {
    assert.equal(headers["x-patina-uri"], "s3://b/k");
    return ++n < 3 ? new Response("busy", { status: 500 }) : new Response("tile");
  };
  assert.equal((await fetchTile("http://t/", "s3://b/k", { wait: 1, get })).length, 4);
  n = -10;
  await assert.rejects(fetchTile("http://t/", "s3://b/k", { wait: 1, get }), /500 busy/);
});

const todo = Array.from({ length: 25 }, (_, i) => ({ key: String(i) }));

test("tiles are stored in batches; a failed one does not lose the rest", async () => {
  const batches = [];
  const make = async (t) => {
    if (t.key === "7") throw new Error("no");
    return new Uint8Array(1);
  };
  const failed = await warm(todo, make, async (made) => void batches.push(made.length), { batch: 10, jobs: 3 });
  assert.deepEqual(failed, ["7: no"]);
  assert.deepEqual(batches, [9, 10, 5]);
});

test("it stops when the tile server is down, and when storing fails", async () => {
  let asked = 0;
  const down = async () => {
    asked++;
    throw new Error("down");
  };
  await assert.rejects(warm(todo, down, async () => {}, { batch: 10, jobs: 1, maxFailed: 3 }), /gave up after 4/);
  assert.equal(asked, 4);
  const full = async () => {
    throw new Error("bucket");
  };
  await assert.rejects(warm(todo, async () => new Uint8Array(1), full, { batch: 10 }), /bucket/);
});
