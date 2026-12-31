import test from "node:test";
import assert from "node:assert/strict";
import { CASE_KEY, caseState, knownCases, pairValue, planCaseChange, scanTitle } from "./cases.js";

test("pairValue follows Slide::value precedence: user > imported/catalog > reader", () => {
  const slide = {
    metadata: [
      { source: "reader", key: "Case", value: "READER-1" },
      { source: "catalog:tcga", key: "Case", value: "TCGA-01" },
      { source: "user", key: "case", value: "P-99" },
    ],
  };
  assert.equal(pairValue(slide, "case"), "P-99");
  assert.equal(
    pairValue({ metadata: slide.metadata.slice(0, 2) }, "case"),
    "TCGA-01",
  );
  assert.equal(
    pairValue({ metadata: slide.metadata.slice(0, 1) }, "case"),
    "READER-1",
  );
  assert.equal(pairValue({ metadata: [{ source: "user", key: "Case", value: "   " }] }, "case"), null);
});

test("caseState distinguishes none, shared, and mixed slide cases", () => {
  assert.deepEqual(caseState([{ case: null }, { case: null }]), { same: null, mixed: false, any: false });
  assert.deepEqual(caseState([{ case: "P-01" }, { case: "P-01" }]), { same: "P-01", mixed: false, any: true });
  assert.deepEqual(caseState([{ case: "P-01" }, { case: "P-02" }]), { same: null, mixed: true, any: true });
  assert.deepEqual(caseState([{ case: "P-01" }, { case: null }]), { same: null, mixed: true, any: true });
});

test("knownCases deduplicates case-insensitively, skips unnamed scan groups, and sorts naturally", () => {
  const slides = [{ case: "P-10" }, { case: "P-2" }, { case: "p-2" }, { case: null }];
  const patients = [
    { key: "p-1", name: "P-1" },
    { key: "scan s1", name: "CT Chest" },
    { key: "", name: null },
  ];
  assert.deepEqual(knownCases(slides, patients), ["P-1", "P-2", "P-10"]);
});

test("planCaseChange sets user Case and undoes by restoring prior user value or revealing imported source", () => {
  const slides = [
    { id: "s1", case: null, metadata: [] },
    { id: "s2", case: "TCGA-01", metadata: [{ source: "catalog:tcga", key: "Case", value: "TCGA-01" }] },
    { id: "s3", case: "OLD", metadata: [{ source: "user", key: "Case", value: "OLD" }] },
    { id: "s4", case: "P-42", metadata: [{ source: "user", key: "Case", value: "P-42" }] },
  ];
  const plan = planCaseChange(slides, " P-42 ");
  assert.deepEqual(plan.forward, [
    { path: "/metadata/set", body: { slides: ["s1", "s2", "s3"], source: "user", pairs: [[CASE_KEY, "P-42"]] } },
  ]);
  assert.deepEqual(plan.undo, [
    { path: "/metadata/set", body: { slides: ["s3"], source: "user", pairs: [[CASE_KEY, "OLD"]] } },
    { path: "/metadata/remove", body: { slides: ["s1", "s2"], source: "user", keys: [CASE_KEY] } },
  ]);
});

test("planCaseChange writes the new case before removing an older key spelling", () => {
  const slides = [
    { id: "s1", case: "OLD", metadata: [{ source: "user", key: "case", value: "OLD" }] },
  ];
  const plan = planCaseChange(slides, "P-42");
  assert.deepEqual(plan.forward, [
    { path: "/metadata/set", body: { slides: ["s1"], source: "user", pairs: [[CASE_KEY, "P-42"]] } },
    { path: "/metadata/remove", body: { slides: ["s1"], source: "user", keys: ["case"] } },
  ]);
  assert.deepEqual(plan.undo, [
    { path: "/metadata/set", body: { slides: ["s1"], source: "user", pairs: [["case", "OLD"]] } },
    { path: "/metadata/remove", body: { slides: ["s1"], source: "user", keys: [CASE_KEY] } },
  ]);
});

test("planCaseChange removes Case from every source and undoes by restoring exact (source, key, value)", () => {
  const slides = [
    {
      id: "s1",
      case: "P-01",
      metadata: [
        { source: "catalog:tcga", key: "Case", value: "TCGA-01" },
        { source: "user", key: "case", value: "P-01" },
      ],
    },
    { id: "s2", case: null, metadata: [] },
  ];
  const plan = planCaseChange(slides, "");
  assert.deepEqual(plan.forward, [
    { path: "/metadata/remove", body: { slides: ["s1"], keys: ["Case", "case"] } },
  ]);
  assert.deepEqual(plan.undo, [
    { path: "/metadata/set", body: { slides: ["s1"], source: "catalog:tcga", pairs: [["Case", "TCGA-01"]] } },
    { path: "/metadata/set", body: { slides: ["s1"], source: "user", pairs: [["case", "P-01"]] } },
  ]);
});

// #1121: two patients' CTs were both titled "Phantom study".
test("scanTitle names the patient and the kind of scan, once each", () => {
  const ct = (name) => ({ label: "CT", name });
  assert.equal(scanTitle(ct("Phantom study"), "PHANTOM-001"), "PHANTOM-001 CT · Phantom study");
  assert.equal(scanTitle(ct("Phantom study"), "PHANTOM-001", "Phantom study (2nd with this name)"), "PHANTOM-001 CT · Phantom study (2nd with this name)");
  assert.equal(scanTitle(ct("CT Chest"), "P-1"), "P-1 · CT Chest");
  assert.equal(scanTitle(ct("Doctor's study"), "P-1"), "P-1 CT · Doctor's study");
  assert.equal(scanTitle(ct("P-1 CT chest"), "P-1"), "P-1 CT chest");
  assert.equal(scanTitle(ct("P-10 CT chest"), "P-1"), "P-1 · P-10 CT chest");
  assert.equal(scanTitle(ct("CT"), "P-1"), "P-1 CT");
  assert.equal(scanTitle(ct("CT"), "P-1", "CT (2nd with this name)"), "P-1 CT (2nd with this name)");
  // One of a patient the slides don't name goes by its own name.
  assert.equal(scanTitle(ct("CT"), "CT"), "CT");
  // A patient the project doesn't name.
  assert.equal(scanTitle(ct("Phantom study"), null), "CT · Phantom study");
});
