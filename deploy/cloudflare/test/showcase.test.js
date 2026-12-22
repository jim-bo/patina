// showcase.tsv's project and slide ids, which shared links hold.

import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { linkProblems, readRows } from "../scripts/showcase-rows.mjs";

const A = "da220232-832f-48eb-a628-8360800ead4e";
const B = "ee00c911-ae05-482b-beae-d77060c7f39b";
const line = (project, id, slides) => ["set", project, id, "x", slides].join("\t");

test("the showcase gives every project an id and every slide a link", () => {
  const rows = readRows(readFileSync(new URL("../showcase.tsv", import.meta.url), "utf8"));
  assert.ok(rows.length > 0);
  for (const r of rows) assert.ok(r.links.length > 0, r.project);
});

test("a project needs one id and one name", () => {
  assert.throws(() => readRows(line("One", "", "1=a")), /not a project id/);
  assert.throws(() => readRows(line("One", A.toUpperCase(), "1=a")), /not a project id/);
  assert.throws(() => readRows([line("One", A, "1=a"), line("Two", A, "2=b")].join("\n")), /one name and one id/);
  assert.throws(() => readRows([line("One", A, "1=a"), line("One", B, "2=b")].join("\n")), /one name and one id/);
  assert.throws(() => readRows(line("One", A, "a")), /id=name/);
});

test("slides that would change ids are caught", () => {
  const rows = readRows([line("One", A, "1=he,2=mif"), line("One", A, "3=new")].join("\n"));
  const slides = [{ id: "1", name: "he" }, { id: "2", name: "mif" }, { id: "3", name: "new" }];
  assert.deepEqual(linkProblems(rows, slides), []);
  assert.equal(linkProblems(rows, slides.slice(0, 2)).length, 1);
  const swapped = [{ id: "1", name: "mif" }, { id: "2", name: "he" }, slides[2]];
  assert.equal(linkProblems(rows, swapped).length, 2);
  assert.match(linkProblems(rows, [...slides, { id: "4", name: "extra" }])[0], /4=extra is not in/);
});
