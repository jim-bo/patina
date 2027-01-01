import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { existsSync, readFileSync, readdirSync } from "node:fs";
import { test } from "node:test";
import { APP_MACHINES, choose, GITHUB, NAMESPACE } from "./runners.mjs";
// The browser tests' ports are checked in the same step.
import "../e2e/port.test.mjs";
// So are the browser's PHI chips, against the Mac app's.
import "../web-shell/src/lib/phi.test.mjs";

const at = (day) => new Date(`${day}T12:00:00Z`);

test("the variable's date decides, and its last day still counts", () => {
  assert.equal(choose(undefined, at("2026-12-24"), "pull_request"), "github");
  assert.equal(choose("", at("2026-12-24"), "pull_request"), "github");
  assert.equal(choose("2027-01-20", at("2027-01-20"), "pull_request"), "namespace");
  assert.equal(choose("2027-01-20", at("2027-01-21"), "pull_request"), "github");
  assert.throws(() => choose("20 January", at("2026-12-24")), /must be a date/);
});

test("only pull requests use Namespace", () => {
  for (const event of ["push", "workflow_dispatch", undefined]) {
    assert.equal(choose("2027-01-20", at("2026-12-24"), event), "github");
  }
});

test("both kinds of machine cover the same jobs", () => {
  const shares = (on) => Array.from({ length: APP_MACHINES[on] }, (_, i) => `app${i + 1}`);
  assert.deepEqual(Object.keys(GITHUB), ["lint", "test", "register", ...shares("github")]);
  for (const job of ["lint", "test", "register", ...shares("namespace")]) assert.ok(NAMESPACE[job], job);
  assert.deepEqual(Object.keys(NAMESPACE).filter((job) => Array.isArray(NAMESPACE[job])), ["test", "app1", "app2"]);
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

// Nobody sees a nightly workflow stop: the catalog's had asked for a deleted
// example for a week (#1191). This runs on every pull request, so it also
// notices one that deletes the example and leaves the workflow alone.
test("every example that a workflow names is there", () => {
  const examples = new Set(
    readdirSync("crates").flatMap((crate) => {
      const dir = `crates/${crate}/examples`;
      // `name.rs`, or a folder `name/` with a main.rs.
      return existsSync(dir) ? readdirSync(dir).map((f) => f.replace(/\.rs$/, "")) : [];
    }),
  );
  let named = 0;
  for (const file of readdirSync(".github/workflows")) {
    const text = readFileSync(`.github/workflows/${file}`, "utf8");
    for (const [, name] of text.matchAll(/(?:--example[ =]|\/examples\/)([\w-]+)/g)) {
      named += 1;
      assert.ok(examples.has(name), `${file} names the example ${name}, which no crate has`);
    }
  }
  assert.ok(named > 0);
});
