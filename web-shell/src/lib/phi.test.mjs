// The browser's PHI chips say what the Mac app's say.
// Run by scripts/runners.test.mjs, so for a change to either side.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { PHI, tagWords, summarizeSheet, PHI_DECIDE_WHERE } from "./phi.js";

test("the browser has the same PHI chips as the Mac app", () => {
  const rust = readFileSync(new URL("../../../crates/patina-core/src/phi_standing.rs", import.meta.url), "utf8");
  const body = rust.split("pub fn chip(self)")[1].split("\n    }\n")[0];
  const chips = {};
  for (const [, name, chip] of body.matchAll(/Self::(\w+) => Some\("([^"]+)"\)/g))
    chips[name.replace(/(?<!^)([A-Z])/g, "_$1").toLowerCase()] = chip;
  assert.ok(Object.keys(chips).length >= 6, "chip() is written another way now: read it anew");
  assert.deepEqual(Object.fromEntries(Object.entries(PHI).map(([k, v]) => [k, v.chip])), chips);
});

test("needs-review says that it is about patient information, as in the Mac app", () => {
  assert.equal(tagWords("Needs-Review"), "Needs-Review (patient information)");
  assert.equal(tagWords("check again"), "check again");
  const rust = readFileSync(new URL("../../../crates/patina-core/src/review.rs", import.meta.url), "utf8");
  assert.ok(rust.split("pub fn tag_words")[1].split("\n}\n")[0].includes('format!("{tag} (patient information)")'));
});

test("summarizeSheet names finding kinds without exposing values or excerpts (#1048)", () => {
  const sheet = {
    items: [
      { section: "metadata", label: "Date", excerpt: "12/0*/2*", value: "12/04/2025" },
      { section: "metadata", label: "Patient", excerpt: "J. S****", value: "Jane Smith" },
      { section: "label", label: "Label text", excerpt: "S2*-0****" },
      { section: "marks", label: "Slide writing", excerpt: "S2*" },
    ],
  };
  const text = summarizeSheet(sheet);
  assert.equal(text, "2 metadata fields, label image, 1 mark on the slide");
  assert.ok(!text.includes("Jane Smith"));
  assert.ok(!text.includes("12/04/2025"));
  assert.ok(!text.includes("S2*"));
  assert.equal(summarizeSheet({ items: [] }), "");
  assert.ok(PHI_DECIDE_WHERE.includes("desktop app"));
});
