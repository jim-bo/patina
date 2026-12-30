// The browser's PHI chips say what the Mac app's say.
// Run by scripts/runners.test.mjs, so for a change to either side.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { PHI } from "./phi.js";

test("the browser has the same PHI chips as the Mac app", () => {
  const rust = readFileSync(new URL("../../../crates/patina-core/src/phi_standing.rs", import.meta.url), "utf8");
  const body = rust.split("pub fn chip(self)")[1].split("\n    }\n")[0];
  const chips = {};
  for (const [, name, chip] of body.matchAll(/Self::(\w+) => Some\("([^"]+)"\)/g))
    chips[name.replace(/(?<!^)([A-Z])/g, "_$1").toLowerCase()] = chip;
  assert.ok(Object.keys(chips).length >= 6, "chip() is written another way now: read it anew");
  assert.deepEqual(Object.fromEntries(Object.entries(PHI).map(([k, v]) => [k, v.chip])), chips);
});
