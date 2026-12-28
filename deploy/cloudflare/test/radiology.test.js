// The radiology half of the showcase: every series a card links to has its
// kept headers and picture, and every patient's slide is in showcase.tsv.

import { test } from "node:test";
import assert from "node:assert/strict";
import { existsSync, readFileSync, readdirSync } from "node:fs";
import { readRows } from "../scripts/showcase-rows.mjs";

const at = (name) => new URL(`../public/radiology/${name}`, import.meta.url);
const { studies } = JSON.parse(readFileSync(at("studies.json"), "utf8"));

test("every scan has its headers, from its own folder, and a picture", () => {
  assert.ok(studies.length > 0);
  for (const s of studies.flatMap((c) => c.series)) {
    const headers = JSON.parse(readFileSync(at(`${s.id}.json`), "utf8"));
    assert.equal(headers.length, s.slices, s.id);
    assert.ok(s.slice >= 0 && s.slice < s.slices, s.id);
    if (s.window) assert.ok(s.window.length === 2 && s.window[0] > 0, s.id);
    const own = `https://storage.googleapis.com/idc-open-data/${s.id}/`;
    for (const h of headers) {
      assert.ok(h.key.startsWith(own) && h.key.endsWith(".dcm"), h.key);
      assert.equal(h.series, headers[0].series);
    }
    assert.ok(existsSync(at(`${s.id}.jpg`)), s.id);
  }
});

test("nothing is kept that no card uses", () => {
  const used = new Set(studies.flatMap((c) => c.series.map((s) => s.id)));
  for (const f of readdirSync(at(""))) {
    if (f !== "studies.json") assert.ok(used.has(f.replace(/\.\w+$/, "")), f);
  }
});

test("kept headers say nothing about the patient", () => {
  const allowed = new Set([
    "key", "sop_class", "sop_instance", "series", "study", "modality", "description", "body_part", "instance",
    "rows", "cols", "samples", "frames", "bits_allocated", "bits_stored", "signed", "photometric", "position",
    "orientation", "pixel_spacing", "thickness", "slope", "intercept", "units", "window",
  ]);
  for (const s of studies.flatMap((c) => c.series)) {
    for (const h of JSON.parse(readFileSync(at(`${s.id}.json`), "utf8"))) {
      for (const k of Object.keys(h)) assert.ok(allowed.has(k), k);
    }
  }
});

test("each patient's slide is published, and licensed for reuse", () => {
  const rows = readRows(readFileSync(new URL("../showcase.tsv", import.meta.url), "utf8"));
  for (const c of studies) {
    const row = rows.find((r) => r.id === c.project);
    assert.ok(row, c.title);
    assert.equal(row.filter, c.source.case);
    assert.ok(row.links.some((l) => l.id === c.slide && l.name.startsWith(c.source.case)), c.title);
    assert.match(c.source.licence, /^CC BY \d\.0$/);
    assert.ok(c.source.doi && c.source.slideDoi, c.title);
  }
});
