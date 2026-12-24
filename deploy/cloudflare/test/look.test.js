// The quick look's arithmetic (public/look/look.js), with Node alone.
import { test } from "node:test";
import assert from "node:assert/strict";
import { cleanNames, imageId, isRgb, pickLevel, visibleTiles, scaleBar, tissueCentre, isMarker, viewLook, slideOverlay } from "../public/look/look.js";

const info = {
  tile_size: 512,
  levels: [
    { width: 4000, height: 3000, downsample: 1 },
    { width: 1000, height: 750, downsample: 4 },
    { width: 250, height: 188, downsample: 16 },
  ],
};

test("image ids come from slide URIs", () => {
  assert.equal(imageId("/api/v1/images/0123456789abcdef0123"), "0123456789abcdef0123");
  assert.equal(imageId("https://x.test/api/v1/images/0123456789abcdef0123/info"), "0123456789abcdef0123");
  assert.equal(imageId("s3://bucket/slide.svs"), null);
  assert.equal(imageId("/api/v1/images/0123456789abcdef01234"), null);
  assert.equal(imageId(undefined), null);
});

test("RGB and multiplex", () => {
  assert.ok(isRgb({ channels: "Rgb" }));
  assert.ok(isRgb({}));
  assert.ok(!isRgb({ channels: { Multi: { pixel_type: "U16", channels: [] } } }));
});

test("the level is the coarsest still as sharp as the screen", () => {
  assert.equal(pickLevel(info.levels, 1), 0);
  assert.equal(pickLevel(info.levels, 2), 0);
  assert.equal(pickLevel(info.levels, 0.5), 0);
  assert.equal(pickLevel(info.levels, 0.25), 1);
  assert.equal(pickLevel(info.levels, 0.1), 1);
  assert.equal(pickLevel(info.levels, 0.01), 2);
});

test("visible tiles stay inside the level", () => {
  assert.deepEqual(visibleTiles(info, 2, { x: -100, y: -100, w: 1e6, h: 1e6 }), [[0, 0]]);
  assert.deepEqual(visibleTiles(info, 0, { x: 0, y: 0, w: 600, h: 100 }), [[0, 0], [1, 0]]);
  // Level 1 is 2 by 2 tiles; a view of level 0's lower right corner.
  assert.deepEqual(visibleTiles(info, 1, { x: 3000, y: 2500, w: 900, h: 400 }), [[1, 1]]);
});

test("scale bars round to 1, 2 or 5", () => {
  assert.equal(scaleBar(1).microns, 50);
  assert.equal(scaleBar(0.25).label, "20 µm");
  assert.equal(scaleBar(20).label, "1 mm");
  assert.ok(scaleBar(3).px <= 90);
});

test("the tissue centre ignores glass", () => {
  const w = 10;
  const h = 4;
  const px = new Uint8ClampedArray(w * h * 4).fill(245);
  // Pink tissue in columns 6 to 8 of rows 1 and 2.
  for (const y of [1, 2]) {
    for (const x of [6, 7, 8]) px.set([180, 80, 160, 255], (y * w + x) * 4);
  }
  assert.deepEqual(tissueCentre(px, w, h), [7, 1.5]);
  assert.equal(tissueCentre(new Uint8ClampedArray(w * h * 4).fill(245), w, h), null);
});

test("multiplex tiles decode, and channels are picked by name", async () => {
  const { decodeChannels, pickChannels, channelRange, composite } = await import("../public/look/look.js");
  // PCH1, u16, 2 x 1 pixels, 2 channels (3 and 7).
  const head = [0x50, 0x43, 0x48, 0x31, 1, 2, 0, 0, 0, 1, 0, 0, 0, 2, 0, 0, 0, 3, 0, 0, 0, 7, 0, 0, 0];
  const planes = [10, 0, 0xe8, 0x03, 0, 0, 255, 0]; // [10, 1000] and [0, 255], little-endian
  const tile = decodeChannels(new Uint8Array([...head, ...planes]).buffer);
  assert.deepEqual([tile.width, tile.height, tile.channels], [2, 1, [3, 7]]);
  assert.deepEqual([...tile.planes[0]], [10, 1000]);
  assert.throws(() => decodeChannels(new Uint8Array([...head, 1]).buffer), /length/);

  const picks = pickChannels(["AF1", "01_Hoechst", "CD31", "05_CD45_Argo555L", "11_CD45RO", "19_Pan-CK"]);
  assert.deepEqual(picks.map((p) => p.index), [1, 5, 3, 2]);
  assert.deepEqual(pickChannels(["a", "b", "c", "d"]).map((p) => p.index), [0, 1, 2]);

  assert.deepEqual(channelRange(Uint16Array.from([0, 0, 5, 6, 7, 8]), 0, 0.999), [5, 8]);
  const rgba = composite(tile, [{ index: 3, color: [0, 0, 200] }, { index: 7, color: [100, 0, 0] }], [[10, 1000], [0, 255]]);
  assert.deepEqual([...rgba], [0, 0, 0, 255, 100, 0, 200, 255]);
});


test("channel views find ORION's channels by marker", () => {
  const names = ["01_Hoechst", "AF1", "04_CD31_Argo515", "05_CD45_Argo555L", "08_CD4_Argo572", "11_CD45RO_Argo624", "20_SMA_Argo875"];
  assert.ok(isMarker("05_CD45_Argo555L", "CD45"));
  assert.ok(!isMarker("05_CD45_Argo555L", "CD4"));
  assert.ok(!isMarker("11_CD45RO_Argo624", "CD45"));
  assert.ok(isMarker("20_SMA_Argo875", "α-SMA"));
  assert.ok(isMarker("AF1", "Autofluorescence"));
  const view = { name: "Overview", channels: [
    { marker: "Hoechst", color: [255, 255, 255] }, { marker: "CD31", color: [255, 255, 0] },
    { marker: "CD45", color: [255, 0, 255] }, { marker: "Pan-CK", color: [0, 255, 0] }, { marker: "α-SMA", color: [255, 0, 0] }] };
  const display = { channels: names.map((_, i) => ({ min: 10 * i, max: 100 + 10 * i })) };
  const look = viewLook(view, names, display, null);
  assert.deepEqual(look.picks.map((p) => p.index), [0, 2, 3, 6]);
  assert.equal(look.query, "?c=0,2,3,6");
  assert.deepEqual(look.ranges[1], [20, 120]);
  assert.deepEqual(look.picks[1].color, [255, 255, 0]);
  assert.equal(look.view, "Overview");
  // The story's H&E group is no view of these channels.
  assert.equal(viewLook({ name: "H&E", channels: [{ marker: "Hematoxylin", color: [0, 0, 0] }, { marker: "Eosin", color: [0, 0, 0] }] }, names, display, null), null);
});

test("a slide's mapping gives published channel names their clean ones", () => {
  const names = ["01_Hoechst", "06_CD68_Argo535", "14_CD3e_Argo686", "Other"];
  const value = JSON.stringify({ dataset: "orion-crc@2023.1", channels: [
    { published: "01_Hoechst", label: "Hoechst" }, { published: "06_CD68_Argo535", label: "CD68" }, { published: "14_CD3e_Argo686", label: "CD3" }] });
  const slide = { metadata: [{ source: "mapping", key: "Channel mapping", value }] };
  const clean = cleanNames(slide, names);
  assert.deepEqual(clean, ["Hoechst", "CD68", "CD3", "Other"]);
  assert.deepEqual(cleanNames({}, names), names);
  assert.deepEqual(cleanNames({ metadata: [{ source: "mapping", key: "Channel mapping", value: "{" }] }, names), names);
  const view = { name: "T cells", channels: [{ marker: "Hoechst", color: [255, 255, 255] }, { marker: "CD3", color: [0, 0, 255] }] };
  assert.deepEqual(viewLook(view, clean, null, null).picks.map((p) => p.index), [0, 2]);
});

test("the quick look leaves out what slide QC outlined", async (t) => {
  const f = (id, properties) => ({ type: "Feature", id, geometry: { type: "Polygon", coordinates: [] }, properties });
  const answer = (features) => t.mock.method(globalThis, "fetch", async () => Response.json({ revision: 1, features: { type: "FeatureCollection", features } }));
  const qc = f("qc-ignored-0", { objectType: "annotation", qc: true });
  answer([f("drawn", { objectType: "annotation" }), qc]);
  assert.deepEqual((await slideOverlay("", "p", "1")).features.map((x) => x.id), ["drawn"]);
  answer([qc]);
  assert.equal(await slideOverlay("", "p", "1"), null);
});
