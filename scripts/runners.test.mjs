import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { readFileSync, readdirSync } from "node:fs";
import { test } from "node:test";
import { choose, GITHUB, NAMESPACE } from "./runners.mjs";

const at = (day) => new Date(`${day}T12:00:00Z`);

test("the variable's date decides, and its last day still counts", () => {
  assert.equal(choose(undefined, at("2026-12-24")), "github");
  assert.equal(choose("", at("2026-12-24")), "github");
  assert.equal(choose("2027-01-20", at("2027-01-20")), "namespace");
  assert.equal(choose("2027-01-20", at("2027-01-21")), "github");
  assert.throws(() => choose("20 January", at("2026-12-24")), /must be a date/);
});

test("both kinds of machine cover the same jobs", () => {
  assert.deepEqual(Object.keys(NAMESPACE), Object.keys(GITHUB));
  const run = (on) => execFileSync("node", ["scripts/runners.mjs", "--on", on], { encoding: "utf8", env: { PATH: process.env.PATH } });
  assert.match(run("namespace"), /^cloud=namespace\nmachines=\{.*\}\napp_machines=2\n$/);
  assert.match(run("github"), /^cloud=github\n.*"lint":"ubuntu-latest"/);
});

test("no workflow with secrets runs on Namespace", () => {
  for (const file of readdirSync(".github/workflows")) {
    const text = readFileSync(`.github/workflows/${file}`, "utf8");
    if (/runners\.mjs|nscloud/.test(text)) assert.doesNotMatch(text, /\$\{\{[^}]*\bsecrets\b|secrets: inherit/, file);
  }
});
