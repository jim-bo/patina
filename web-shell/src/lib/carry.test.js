import { test } from "node:test";
import assert from "node:assert/strict";
import { canStart, dated, interval, inTime, targets } from "./carry.js";

const ct = (key, date, label = "CT") => ({ key: `study:${key}`, label, date });
const on = (s, more = {}) => ({ on: "scan", scan: s.key, ...more });

test("a scan is named by how long before or after it was taken", () => {
  const a = ct("a", "20241230");
  assert.equal(interval(a, ct("b", "20250324")), "84 days later");
  assert.equal(interval(a, ct("b", "20241229")), "1 day earlier");
  assert.equal(interval(a, ct("b", "20241230")), "the same day");
  assert.equal(interval(a, ct("b", null)), null);
});

test("the next CT comes first, and what can't be looked on is left out", () => {
  const [a, b, c, d, e] = [ct("a", "20240101"), ct("b", "20240601"), ct("c", "20240301"), ct("d", "20230101"), ct("e", null)];
  const pet = ct("p", "20240201", "PET"), petct = ct("q", "20240701", "CT/PET"), outside = { key: "idc:x", label: "CT", date: "20240202" };
  const keys = (f, from) => targets(f, from, [a, b, c, d, e, pet, petct, outside]).map((s) => s.key.slice(6));
  assert.deepEqual(keys({ marks: [on(a)] }, a), ["c", "b", "q", "d", "e"]);
  assert.deepEqual(keys({ marks: [on(a), on(c)] }, a), ["b", "q", "d", "e"]);
  assert.deepEqual(keys({ marks: [on(outside)] }, outside), []);
});

test("a proposed place, a slide's place and an outline on a slide are no start", () => {
  const a = ct("a", "20240101");
  assert.ok(canStart(on(a)));
  assert.ok(!canStart(on(a, { carried: { checked: true } })));
  assert.ok(!canStart(on(a, { slide: "s1" })));
  assert.ok(!canStart({ on: "slide", slide: "s1" }));
  assert.ok(!canStart({ on: "scan", scan: "idc:x" }));
});

test("the oldest scan comes first, and only dates that differ give a number by date", () => {
  const [new_, old, none, same] = [ct("n", "20240701"), ct("o", "20240101"), ct("x", null), ct("s", "20240101")];
  assert.deepEqual(inTime([none, new_, old]), [old, new_, none]);
  assert.ok(dated([old, new_]));
  assert.ok(!dated([old, new_, none]));
  assert.ok(!dated([old, same]));
});
