// Where people look (public/track.js): areas, and what is and isn't added up.
import { test } from "node:test";
import assert from "node:assert/strict";
import { LookTally, MAX_AREAS, areaOf } from "../public/track.js";

test("areas are tile sized at the zoom on screen", () => {
  assert.deepEqual(areaOf(1000, 600, 1), [0, 1, 1]);
  assert.deepEqual(areaOf(1000, 600, 2), [0, 1, 1]); // closer than scanned
  assert.deepEqual(areaOf(1000, 600, 0.5), [1, 0, 0]);
  assert.deepEqual(areaOf(9000, 5000, 0.2), [2, 4, 2]);
});

function run(steps) {
  const sent = [];
  const tally = new LookTally((d) => sent.push(d));
  let now = 0;
  let touched = -Infinity;
  let acted = -Infinity;
  for (const [n, v, how] of steps) {
    if (how) touched = now + 1;
    if (how === "act") acted = now + 1;
    for (let i = 0; i < n; i++) tally.tick(v, (now += 1000), touched, acted);
  }
  return { sent, tally };
}
const at = (x, y, scale = 1, slide = "s") => ({ project: "p", slide, x, y, scale });

test("the opening view, a moving view and an idle page are not counted", () => {
  const open = run([[5, at(100, 100)], [5, at(100, 100), "mouse"], [3, at(120, 100)]]);
  open.tally.flush();
  assert.deepEqual(open.sent, []);
  const { sent, tally } = run([[3, at(100, 100)], [1, at(600, 100), "act"], [1, at(700, 100)], [100, at(5000, 100)]]);
  tally.flush();
  const seconds = sent.flatMap((s) => s.areas).reduce((n, a) => n + a[3], 0);
  assert.ok(seconds > 20 && seconds < 30, `${seconds} s`);
  assert.deepEqual([...new Set(sent.flatMap((s) => s.areas.map((a) => a.slice(0, 3).join())))], ["0,9,0"]);
});

test("totals are per area, without the order; a new slide sends the last one's", () => {
  const { sent } = run([[2, at(0, 0)], [4, at(5000, 0), "act"], [3, at(600, 0), "act"], [2, at(5000, 0), "act"], [1, at(0, 0, 1, "t")]]);
  assert.deepEqual(sent, [{ project: "p", slide: "s", areas: [[0, 1, 0, 2, ""], [0, 9, 0, 4, ""]] }]);
});

test("a report never holds more areas than the Worker takes", () => {
  const steps = [[2, at(0, 0)]];
  for (let i = 1; i < 100; i++) steps.push([2, at(i * 512, 0, 1), "act"]);
  const { sent } = run(steps);
  assert.ok(sent.length > 1);
  assert.ok(sent.every((s) => s.areas.length <= MAX_AREAS && JSON.stringify(s).length < 4000));
});
