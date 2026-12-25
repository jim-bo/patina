// The visit statistics' rows (scripts/stats.mjs).
import { test } from "node:test";
import assert from "node:assert/strict";
import { daysFrom, eventRows, firstDay, visitRows } from "../scripts/stats.mjs";

test("the report starts so many days back, or on the day our visits stopped counting", () => {
  const now = Date.parse("2027-01-10T12:00:00Z");
  assert.equal(firstDay(now, 7), "2027-01-04");
  assert.equal(firstDay(now, 90, "2027-01-02"), "2027-01-02");
  assert.equal(firstDay(now, 7, "2026-12-01"), "2027-01-04");
  assert.throws(() => firstDay(now, 91));
  assert.throws(() => firstDay(now, 7, "'; DROP"));
});

test("every day is asked for, over a new year too", () => {
  assert.deepEqual(daysFrom("2026-12-30", "2027-01-01"), ["2026-12-30", "2026-12-31", "2027-01-01"]);
});

test("visits say where people came from; slides have their names", () => {
  const d = { date: "2027-01-02", requestPath: "/", countryName: "US", deviceType: "desktop" };
  const rows = visitRows([{ count: 3, sum: { visits: 1 }, dimensions: { ...d, refererHost: "patina.bio" } }, { count: 1, sum: { visits: 1 }, dimensions: { ...d, refererHost: "" } }], "patina.bio");
  assert.deepEqual(rows.map((r) => [r.from, r.views, r.visits]), [["This site", 3, 1], ["Direct or unknown", 1, 1]]);
  const event = { day: "2027-01-02 00:00:00", event: "viewer_open", project: "p", slide: "1", page: "app", device: "phone", detail: "", n: "4", seconds: 0 };
  const [known, unknown] = eventRows([event, { ...event, event: "look", slide: "2", seconds: 9 }], new Map([["p", "Project"], ["p/1", "Slide one"]]));
  assert.deepEqual([known.day, known.project, known.slide, known.count, known.seconds], ["2027-01-02", "Project", "Slide one", 4, 0]);
  assert.deepEqual([unknown.slide, unknown.seconds], ["2", 9]);
});
