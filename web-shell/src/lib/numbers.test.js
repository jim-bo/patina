import test from "node:test";
import assert from "node:assert/strict";
import { measuredText, publishedText } from "./numbers.js";

test("a measured number is rounded, and nothing else is touched", () => {
  for (const [from, to] of [
    ["39.23076923076923", "39.2"],
    ["12.340000000000001", "12.3"],
    ["1.23456789", "1.23"],
    ["0.012345678", "0.0123"],
    ["12345.678901", "12,345.7"],
    ["-0.30000000000000004", "-0.3"],
    ["1.2345e-7", "1.23e-7"],
    // As it was.
    ["12", "12"], ["12.34", "12.34"], ["1.0", "1.0"], ["", ""],
    ["1.2.826.0.1.3680043", "1.2.826.0.1.3680043"], ["v0.123456", "v0.123456"], ["yes", "yes"], ["2026-12-31", "2026-12-31"],
  ]) assert.equal(measuredText(from), to, from);
});

test("a published number loses only what arithmetic left behind", () => {
  for (const [from, to] of [
    ["12.340000000000001", "12.34"],
    ["0.30000000000000004", "0.3"],
    ["2.6999999999999997", "2.7"],
    // Published with as many: theirs to round.
    ["3.141592653589793", "3.141592653589793"],
    ["1.23456789", "1.23456789"], ["1.50", "1.50"], ["III", "III"], ["1.2.826.0.1", "1.2.826.0.1"],
  ]) assert.equal(publishedText(from), to, from);
});
