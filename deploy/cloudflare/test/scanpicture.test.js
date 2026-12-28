// The small pictures of public scans (web-shell/src/lib/scanpicture.js):
// what is read of a DICOM file, with Node alone.
import { test } from "node:test";
import assert from "node:assert/strict";
import { greys, readSlice } from "../../../web-shell/src/lib/scanpicture.js";
import { dicom } from "./fixtures/dicom.js";

const bytes = (b) => b.buffer.slice(b.byteOffset, b.byteOffset + b.byteLength);

test("a slice is read however its elements are stored", () => {
  for (const syntax of ["1.2.840.10008.1.2", "1.2.840.10008.1.2.1", "1.2.840.10008.1.2.2"]) {
    const s = readSlice(bytes(dicom({ syntax, values: [-1000, -160, 40, 240, 3000, 40] })));
    assert.deepEqual([s.rows, s.columns, s.position, s.modality], [2, 3, [0, 0, 7], "CT"], syntax);
    // Air black, bone white, and the window's middle in the middle.
    assert.deepEqual([...greys(s)], [0, 0, 127, 255, 255, 127], syntax);
  }
});

test("PET and slices without a window go by their own values", () => {
  const values = [0, 100, 200, 400, 0, 0];
  for (const like of [{ modality: "PT" }, { window: null }]) {
    const g = greys(readSlice(bytes(dicom({ values, ...like }))));
    assert.deepEqual([g[0], g[3]], [0, 255]);
    assert.ok(g[1] > 0 && g[1] < g[2] && g[2] < 255);
  }
});

test("a file's start gives its place, and what can't be read gives nothing", () => {
  const whole = dicom({ values: [0, 0, 0, 0, 0, 0] });
  const start = readSlice(bytes(whole.subarray(0, whole.length - 6)));
  assert.deepEqual(start.position, [0, 0, 7]);
  assert.equal(greys(start), null);
  assert.equal(greys(readSlice(bytes(whole.subarray(0, 200)))), null);
  assert.equal(readSlice(bytes(dicom({ syntax: "1.2.840.10008.1.2.4.70", values: [] }))), null);
  assert.equal(readSlice(new ArrayBuffer(10)), null);
});
