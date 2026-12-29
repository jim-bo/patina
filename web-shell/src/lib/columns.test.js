import test from "node:test";
import assert from "node:assert/strict";
import { formatColumnName, plotColumnName } from "./columns.js";

test("plot menu names include compartments and never repeat on an H-DAB slide", () => {
  const cols = [
    "Detection probability",
    "Nucleus: Area µm^2",
    "Nucleus: Perimeter µm",
    "Cell: Area µm^2",
    "Cell: Perimeter µm",
    "Nucleus: Hematoxylin OD mean",
    "Nucleus: Hematoxylin OD std",
    "Cytoplasm: Hematoxylin OD mean",
    "Cell: Hematoxylin OD mean",
    "Nucleus: DAB OD mean",
    "Nucleus: DAB OD std",
    "Nucleus: DAB OD min",
    "Nucleus: DAB OD max",
    "Cytoplasm: DAB OD mean",
    "Cytoplasm: DAB OD std",
    "Cell: DAB OD mean",
    "Cell: DAB OD std",
    "Cell: DAB OD min",
    "Cell: DAB OD max",
  ];
  const labels = cols.map((c) => plotColumnName(c, cols));
  assert.equal(new Set(labels).size, labels.length, `duplicate labels: ${labels.join(", ")}`);
  assert.equal(plotColumnName("Nucleus: Area µm^2", cols), "Nucleus area µm²");
  assert.equal(plotColumnName("Cell: Area µm^2", cols), "Cell area µm²");
  assert.equal(plotColumnName("Nucleus: DAB OD mean", cols), "Nucleus DAB OD");
  assert.equal(plotColumnName("Cytoplasm: DAB OD mean", cols), "Cytoplasm DAB OD");
  assert.equal(plotColumnName("Cell: DAB OD mean", cols), "Cell DAB OD");
});

test("plot menu keeps compartment even for a single-compartment measurement", () => {
  const cols = ["Nucleus: Area µm^2", "Nucleus: DAB OD mean"];
  assert.equal(plotColumnName("Nucleus: Area µm^2", cols), "Nucleus area µm²");
  assert.equal(plotColumnName("Nucleus: DAB OD mean", cols), "Nucleus DAB OD");
});

test("plot menu keeps 'mean' when dropping it would collide with another entry", () => {
  const cols = ["Cell: DAB OD mean", "Cell: DAB OD"];
  const labels = cols.map((c) => plotColumnName(c, cols));
  assert.deepEqual(labels, ["Cell DAB OD mean", "Cell DAB OD"]);
});

test("formatColumnName includes compartment when repeated and omits when unique", () => {
  const cols = [{ name: "Nucleus: Area µm^2" }, { name: "Cell: Area µm^2" }, { name: "Cell: CD8 mean" }];
  assert.equal(formatColumnName("Nucleus: Area µm^2", cols), "Nucleus area µm²");
  assert.equal(formatColumnName("Cell: Area µm^2", cols), "Cell area µm²");
  assert.equal(formatColumnName("Cell: CD8 mean", cols), "CD8 mean");
});
