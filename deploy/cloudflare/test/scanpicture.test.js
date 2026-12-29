// The small pictures of public scans (web-shell/src/lib/scanpicture.js):
// what is read of a DICOM file, with Node alone.
import { test } from "node:test";
import assert from "node:assert/strict";
import { greys, nearestMiddle, readSlice } from "../../../web-shell/src/lib/scanpicture.js";
import { sameExam, sameLevels } from "../../../web-shell/src/lib/exam.js";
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

test("the slice shown is from the middle of the scan, wherever most of those read lie", () => {
  // Nine slices of a whole-body PET/CT's CT: five of them of the head and neck.
  const at = [-897, -958, -890, -1155, -911, -965, -1315, -1438, -1237].map((along) => ({ along }));
  assert.equal(nearestMiddle(at).along, -1155);
  assert.equal(nearestMiddle([{ along: null, name: "a" }]).name, "a");
  assert.equal(nearestMiddle([]), null);
});

test("scans are of one examination by study or frame of reference, never by guess", () => {
  const axial = [0, 0, 1];
  const ct = { study: "1.1", frame: "9.1", normal: axial };
  assert.ok(sameExam(ct, { study: "1.1", frame: "9.2" }));
  // A PET/CT kept as two studies.
  assert.ok(sameExam(ct, { study: "1.2", frame: "9.1" }));
  assert.ok(!sameExam(ct, { study: "1.2", frame: "9.2" }));
  for (const nothing of [null, {}, { study: "", frame: "" }]) {
    assert.ok(!sameExam(ct, nothing));
    assert.ok(!sameExam(nothing, nothing));
  }
  assert.ok(sameLevels(ct, { study: "1.2", frame: "9.1", normal: axial }));
  assert.ok(!sameLevels(ct, { study: "1.1", frame: "9.2", normal: axial }), "another frame");
  assert.ok(!sameLevels(ct, { ...ct, normal: [0, 1, 0] }), "coronal");
  assert.ok(!sameLevels(ct, { ...ct, normal: null }));
});
