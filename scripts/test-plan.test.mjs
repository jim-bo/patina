// node --test scripts/test-plan.test.mjs
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { posix } from "node:path";
import { test } from "node:test";
import { appModules, appShares, learn, macShares, outputs, plan, readTimes, readWorkspace, ROOT, run, share } from "./test-plan.mjs";

const crates = readWorkspace();
const names = crates.map((c) => c.name);
const planned = (...files) => plan(files, crates);
const jobs = (p) => Object.keys(p.jobs).filter((j) => p.jobs[j]);
const EVERY_JOB = ["rust", "core", "register", "app", "wasm", "licences", "web_shell", "worker"];

test("documentation runs nothing", () => {
  assert.deepEqual(jobs(planned("README.md", "docs/compare.md", "docs/img/a.png", "LICENSE")), []);
  assert.deepEqual(jobs(planned()), []);
});

test("a page that tests compare with the code runs those tests", () => {
  assert.ok(planned("docs/openapi.json").crates.includes("patina-server"));
  assert.ok(planned("docs/datasets.md").crates.includes("patina-catalog"));
  assert.ok(planned("docs/commands.md").jobs.app);
});

test("everything runs for main, dependencies, CI and files no rule knows", () => {
  for (const p of [
    plan(null, crates),
    planned("Cargo.lock"),
    planned("README.md", ".github/workflows/ci.yml"),
    planned("scripts/test-plan.mjs"),
    planned("a-new-folder/file"),
    planned("a-new-file"),
  ]) {
    assert.deepEqual(jobs(p), EVERY_JOB);
    assert.equal(p.core, "all()");
  }
});

test("a change to training runs the server's tests, which train a model", () => {
  for (const file of ["training/train_dino.py", "training/train.sbatch", "scripts/training-test.sh"]) {
    assert.equal(planned(file).core, "package(=patina-server)", file);
  }
  assert.equal(planned("training/README.md").core, "");
});

test("a change in patina-types runs every crate built on it", () => {
  const p = planned("crates/patina-types/src/lib.rs");
  assert.ok(p.jobs.register && p.jobs.app && p.jobs.wasm);
  for (const c of ["patina-types", "patina-core", "patina-server", "patina-phi", "patina-slide"]) {
    assert.ok(p.crates.includes(c), c);
  }
  assert.ok(!p.crates.includes("patina-dicom-codecs"));
});

test("a change in patina-core skips registration and patina-slide", () => {
  const p = planned("crates/patina-core/src/project.rs");
  assert.ok(p.jobs.app && p.jobs.wasm);
  assert.ok(!p.jobs.register);
  for (const c of ["patina-core", "patina-server", "patina-phi"]) {
    assert.ok(p.crates.includes(c), c);
  }
  assert.ok(!p.crates.includes("patina-slide"));
  assert.ok(!p.crates.includes("patina-types"));
});

test("a change in registration skips the other crates' tests", () => {
  const p = planned("crates/patina-register/src/lib.rs");
  assert.ok(p.jobs.rust && p.jobs.register);
  assert.equal(p.core, "");
  assert.ok(!p.jobs.core && !p.jobs.app && !p.jobs.worker);
});

test("a change in the server skips registration", () => {
  const p = planned("crates/patina-server/src/lib.rs");
  assert.equal(p.core, "package(=patina-server)");
  assert.ok(!p.jobs.register);
});

test("dependencies used only by tests count for those tests alone", () => {
  const made = [
    { name: "a", dir: "crates/a", builtOn: [], testedWith: [] },
    { name: "b", dir: "crates/b", builtOn: [], testedWith: ["a"] },
    { name: "c", dir: "crates/c", builtOn: ["b"], testedWith: [] },
  ];
  assert.deepEqual(plan(["crates/a/x.rs"], made).crates, ["a", "b"]);
  assert.deepEqual(plan(["crates/b/x.rs"], made).crates, ["b", "c"]);
});

test("a crate whose name starts like another's is told apart", () => {
  const made = ["crates/a", "crates/a-b"].map((dir) => ({ name: dir.slice(7), dir, builtOn: [], testedWith: [] }));
  assert.deepEqual(plan(["crates/a-b/x.rs"], made).crates, ["a-b"]);
});

test("every crate has exactly one test job", () => {
  const p = plan(null, crates);
  const placed = [...p.crates, "patina-app", "patina-register"].sort();
  assert.deepEqual(placed, [...names].sort());
});

test("every app test program lands on exactly one machine", () => {
  const { programs } = crates.find((c) => c.name === "patina-app");
  const modules = appModules();
  const standalone = programs.filter((n) => n !== "app");
  assert.ok(modules.length > 30);
  // With the times on file, and with none: a module without a time runs too.
  for (const times of [readTimes(), {}]) {
    const shares = appShares(plan(null, crates), crates, times);
    assert.equal(shares.length, 4);
    const placedMods = shares.flatMap((s) => [...s.filter.matchAll(/(\w+)::/g)].map((m) => m[1]));
    const placedBins = shares.flatMap((s) => [...s.bins.matchAll(/--test (\S+)/g)].map((m) => m[1]));
    assert.deepEqual(placedMods.sort(), [...modules].sort());
    assert.deepEqual(placedBins.sort(), [...standalone].sort());
    assert.equal(shares.filter((s) => s.filter.includes("every_test_file_is_listed")).length, 1);
    assert.equal(shares.filter((s) => s.unit && s.args.includes("--lib --bins")).length, 1);
  }
});

test("the full checks on macOS leave out no test program", () => {
  const shares = macShares(crates, readTimes());
  const modules = appModules();
  assert.equal(shares.length, 4);
  const placedBins = shares.flatMap((s) => [...s.args.matchAll(/--test (\S+)/g)].map((m) => m[1]));
  assert.deepEqual(new Set(placedBins), new Set(crates.flatMap((c) => c.programs)));
  const placedMods = shares.flatMap((s) => [...s.filter.matchAll(/(\w+)::/g)].map((m) => m[1]));
  assert.deepEqual(placedMods.sort(), [...modules].sort());
  assert.equal(shares.filter((s) => s.filter.includes("every_test_file_is_listed")).length, 1);
  assert.equal(shares.filter((s) => s.args.includes("--workspace --lib --bins")).length, 1);
  const other = shares.find((s) => s.name === "other crates");
  assert.ok(!other.args.includes("--test app"));
  // Without an app program a share cannot use the cache of main.
  const app = crates.find((c) => c.name === "patina-app").programs;
  assert.ok(shares.every((s) => s.args.includes("--workspace") || app.some((n) => s.args.split(" ").includes(n))));
});

test("long programs are kept apart and the shares are close", () => {
  const shares = share(["a", "b", "c", "d"], { a: 90, b: 60, c: 30, d: 20, unit: 5 }, 2);
  assert.deepEqual(shares.map((s) => s.programs), [["a", "d"], ["b", "c", "unit"]]);
});

test("a program without a time counts as an average one", () => {
  const shares = share(["a", "b", "c", "new"], { a: 90, b: 60, c: 30, unit: 5 }, 2);
  assert.deepEqual(shares.map((s) => s.programs), [["a", "c"], ["b", "new", "unit"]]);
});

test("times are read from a log of cargo test", () => {
  const log = [
    "2026 \x1b[1m\x1b[92m     Running\x1b[0m unittests src/lib.rs (target/ci/build/patina-app/4db2e47e7eef2aef/out/patina_app-4db2e47e7eef2aef)",
    "2026 test result: ok. 27 passed; 0 failed; finished in 4.09s",
    "2026      Running unittests src/main.rs (target/ci/deps/patina-7e6ccfae4b4d77ce)",
    "2026 test result: ok. 0 passed; 0 failed; finished in 9.00s",
    "2026 ^[[1m^[[92m     Running^[[0m tests/explore.rs (target/ci/deps/explore-7e6ccfae4b4d77ce)",
    "2026 test result: FAILED. 1 passed; 1 failed; finished in 81.24s",
  ].join("\n");
  assert.deepEqual(learn(log, "patina-app", ["explore"]), { unit: 4.09, explore: 81.24 });
});

test("the web parts run their own checks only", () => {
  assert.deepEqual(jobs(planned("web-shell/src/App.svelte")), ["web_shell", "worker"]);
  assert.deepEqual(jobs(planned("deploy/cloudflare/src/worker.js")), ["worker"]);
});

test("a crate's manifest gets the licence check", () => {
  assert.ok(planned("crates/patina-stats/Cargo.toml").jobs.licences);
  assert.ok(!planned("crates/patina-stats/src/lib.rs").jobs.licences);
});

test("job outputs are what ci.yml reads", () => {
  const p = planned("crates/patina-server/src/lib.rs");
  const out = outputs(p, appShares(p, crates, {}));
  assert.ok(out.includes("app=[]"));
  assert.ok(out.includes("core=package(=patina-server)"));
  assert.ok(out.includes("register=false"));
  const ci = readFileSync(`${ROOT}/.github/workflows/ci.yml`, "utf8");
  const known = new Set(out.map((l) => l.split("=")[0]));
  const read = [...ci.matchAll(/steps\.plan\.outputs\.(\w+)/g)].map((m) => m[1]);
  assert.deepEqual([...read].sort(), [...known].sort());
  // The other outputs, the machines, come from scripts/runners.mjs.
  for (const [, name] of ci.matchAll(/(\w+): \$\{\{ steps\.runners\.outputs\.\1 \}\}/g)) known.add(name);
  for (const [, job] of ci.matchAll(/needs\.changes\.outputs\.(\w+)/g)) assert.ok(known.has(job), job);
});

// The rule table stays right as code changes: any file outside a crate that
// the crate's Rust code names must, when it changes, run that crate's tests.
test("files the crates read have a rule that runs their tests", () => {
  const tracked = run("git", "ls-files", "-z").split("\0").filter(Boolean);
  let checked = 0;
  for (const file of tracked.filter((f) => f.endsWith(".rs"))) {
    const crate = crates.find((c) => file.startsWith(`${c.dir}/`));
    if (!crate) continue;
    const text = readFileSync(`${ROOT}/${file}`, "utf8");
    for (const [, path] of text.matchAll(/"\/?((?:\.\.\/)+[^"\s]+)"/g)) {
      // include_str! counts from the file, CARGO_MANIFEST_DIR from the crate.
      for (const from of [posix.dirname(file), crate.dir]) {
        const target = posix.join(from, path);
        const hit = tracked.find((f) => f === target || f.startsWith(`${target}/`));
        if (!hit || hit.startsWith(`${crate.dir}/`)) continue;
        // The app's Help window shows these pages; no test reads their text.
        if (crate.name === "patina-app" && /^docs\/(?!commands)[\w-]+\.md$/.test(hit)) continue;
        // Reads every crate's code; the `lint` job runs it for any change.
        if (file === "crates/patina-core/tests/doc_links.rs") continue;
        checked += 1;
        const p = planned(hit);
        const runs =
          crate.name === "patina-app"
            ? p.jobs.app || p.jobs.rust
            : crate.name === "patina-register"
              ? p.jobs.register
              : p.crates.includes(crate.name);
        assert.ok(runs, `${file} reads ${hit}: add it to RULES in scripts/test-plan.mjs for ${crate.name}`);
      }
    }
  }
  assert.ok(checked > 20, `only ${checked} files found: has the pattern stopped matching?`);
});
