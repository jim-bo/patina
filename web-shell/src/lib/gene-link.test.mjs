import assert from "node:assert/strict";
import { test } from "node:test";
import { applyGeneLink } from "./gene-link.js";

test("applyGeneLink applies immediately when the first attempt succeeds", async () => {
  const calls = [];
  await applyGeneLink({
    names: ["PECAM1"],
    hasGene: async () => true,
    apply: async (args) => calls.push(args),
    wait: async () => assert.fail("should not wait"),
  });
  assert.deepEqual(calls, [{ by: "PECAM1" }]);
});

test("applyGeneLink retries a transient failure and colours the cells (#744)", async () => {
  const calls = [];
  const waits = [];
  await applyGeneLink({
    names: ["PECAM1"],
    hasGene: async () => true,
    apply: async (args) => {
      calls.push(args);
      if (calls.length === 1) throw new Error("503 Service Unavailable");
    },
    wait: async (ms) => waits.push(ms),
    delays: [10, 20],
  });
  assert.equal(calls.length, 2);
  assert.deepEqual(waits, [10]);
});

test("applyGeneLink stops retrying when the viewer moves to another slide", async () => {
  let open = true;
  let calls = 0;
  await applyGeneLink({
    names: ["PECAM1"],
    hasGene: async () => true,
    apply: async () => {
      calls += 1;
      open = false;
      throw new Error("transient");
    },
    active: () => open,
    wait: async () => assert.fail("should not wait once inactive"),
    delays: [10, 20],
  }).catch(() => {});
  assert.equal(calls, 1);
});
