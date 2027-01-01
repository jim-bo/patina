#!/usr/bin/env node
// Which quick checks (.github/workflows/ci.yml) a change needs, and why.
//
//   node scripts/test-plan.mjs                what this branch would run in CI
//   node scripts/test-plan.mjs --base REF     compared with REF instead of origin/main
//   node scripts/test-plan.mjs --all          everything, as on main
//   node scripts/test-plan.mjs --json         the plan as JSON
//   node scripts/test-plan.mjs --mac          the shares of the full checks' macOS tests
//   node scripts/test-plan.mjs --learn LOG... new times for the app's test
//                                             programs, from logs of `cargo test`
//
// A crate's tests run when a changed file belongs to that crate or to one it
// is built on; cargo says which those are, so the map is never out of date.
// Files outside a crate follow RULES below. A file no rule knows means
// everything runs, so forgetting a rule costs minutes, never a missed test.
// Main always runs everything.
//
// The app's test modules and standalone programs are shared out over
// APP_MACHINES machines by how long each took before
// (.github/app-test-times.json). A file without a time still runs, and counts
// as an average one until its time is added by hand.
//
// On GitHub it also writes the job outputs and a table on the run's page.
// Tests: node --test scripts/test-plan.test.mjs
import { execFileSync } from "node:child_process";
import { appendFileSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, relative, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

export const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");

// Files outside the crates: the first rule that matches decides. `needs`
// names crates and the jobs below; "everything" is all of them. The tests
// check that every file the crates' code reads has a rule naming its crate.
export const RULES = [
  // Builds, dependencies and the checks themselves.
  { match: /^(Cargo\.(toml|lock)|deny\.toml|rust-toolchain.*)$/, needs: ["everything"] },
  { match: /^(\.cargo|\.config|\.github)\//, needs: ["everything"] },
  { match: /^scripts\/(test-plan.*|runners.*|source-times.*|ci-test-services\.sh|orthanc-test\.json|slurm-test-cluster\.sh)$/, needs: ["everything"] },
  // Pages that tests compare with the code.
  { match: /^docs\/commands\.md$/, needs: ["patina-app"] },
  { match: /^docs\/design\.md$/, needs: ["patina-app"] },
  { match: /^docs\/datasets\.md$/, needs: ["patina-catalog"] },
  { match: /^docs\/openapi\.json$/, needs: ["patina-server"] },
  { match: /^vendor\/hayro-jpeg2000\/.*\.(rs|toml|icc)$/, needs: ["patina-slide"] },
  // Data compiled into the crates, or read by their tests.
  { match: /^catalog\//, needs: ["patina-core", "patina-catalog", "worker"] },
  // Training runs patina-server, on the Slurm cluster its tests start.
  { match: /^(training\/.*\.(py|sbatch)|scripts\/(training-test\.sh|make-training-slides\.py))$/, needs: ["patina-server"] },
  { match: /^workflows\//, needs: ["patina-core", "patina-app"] },
  { match: /^cohorts\//, needs: ["patina-cohort"] },
  { match: /^methods\//, needs: ["patina-methods"] },
  { match: /^guides\//, needs: ["patina-app", "patina-phi", "patina-server", "worker"] },
  { match: /^packaging\/icons\//, needs: ["patina-app"] },
  { match: /^scripts\/make-ome-fixtures\.py$/, needs: ["patina-slide"] },
  { match: /^deploy\/cloudflare\/test\/fixtures\//, needs: ["patina-catalog", "worker"] },
  // The web parts. The Worker's pages share a file with the web shell.
  { match: /^web-shell\//, needs: ["web_shell", "worker"] },
  { match: /^deploy\/cloudflare\//, needs: ["worker"] },
  // Nothing in the quick checks reads these. The end-to-end scripts run in
  // full.yml.
  { match: /\.md$/, needs: [] },
  { match: /^(docs|brand|e2e|mockups|packaging|scripts|spikes|theme|training|deploy|test-corpus|evidence|\.githooks)\//, needs: [] },
  { match: /^(LICENSE|book\.toml|\.gitignore|\.gitattributes)$/, needs: [] },
];

// The app's tests take the most computing, so they run only for changes in
// these crates themselves, not in everything the app is built on.
const APP_TRIGGERS = ["patina-app", "patina-core", "patina-types", "patina-api"];
// Crates with a test job of their own; the `test` job has all the others.
const OWN_JOB = ["patina-app", "patina-register"];
// Crates the browser build compiles by name (ci.yml's `wasm` job).
const WASM = ["patina-types", "patina-core", "patina-api", "patina-remote", "patina-app"];

// How many machines share the app's tests. A fifth saves 20 seconds on a
// quiet day, but GitHub runs 20 jobs at once, and when several pull requests
// arrive together it makes everyone wait longer.
// COMPILE_S: what a program costs besides running, in seconds.
// scripts/runners.mjs asks for another number on Namespace.
const APP_MACHINES = Number(process.env.APP_MACHINES || 4);
const COMPILE_S = 4;
const TIMES = `${ROOT}/.github/app-test-times.json`;

/** The workspace's crates from `cargo metadata`: directory and dependencies. */
export function workspace(metadata) {
  const names = new Set(metadata.packages.map((p) => p.name));
  return metadata.packages.map((p) => {
    const deps = p.dependencies.filter((d) => names.has(d.name));
    return {
      name: p.name,
      dir: relative(metadata.workspace_root, dirname(p.manifest_path)).replaceAll("\\", "/"),
      builtOn: deps.filter((d) => d.kind !== "dev").map((d) => d.name),
      testedWith: deps.filter((d) => d.kind === "dev").map((d) => d.name),
      programs: (p.targets ?? []).filter((t) => t.kind.includes("test")).map((t) => t.name),
    };
  });
}

/** Every crate whose code is in `name`'s test programs, itself included. */
function inTestsOf(name, byName) {
  const seen = new Set([name]);
  const todo = [...byName.get(name).builtOn, ...byName.get(name).testedWith];
  while (todo.length) {
    const next = todo.pop();
    if (seen.has(next)) continue;
    seen.add(next);
    todo.push(...byName.get(next).builtOn);
  }
  return seen;
}

/**
 * Shares out test modules and programs: the longest first, each to the machine
 * with the least to do so far. "unit" is the crate's own unit and documentation
 * tests, which go along unless `also` says otherwise. An entry without a time
 * counts as an average one so a new file does not monopolise a machine as if
 * it were as slow as `behaviour`.
 */
export function share(programs, times, machines, also = ["unit"]) {
  const known = Object.values(times);
  const average = known.length ? known.reduce((a, b) => a + b, 0) / known.length : 0;
  const cost = (p) => (times[p] ?? average) + COMPILE_S;
  const shares = Array.from({ length: machines }, () => ({ programs: [], seconds: 0 }));
  for (const p of [...also, ...programs].sort((a, b) => cost(b) - cost(a) || (a < b ? -1 : 1))) {
    const least = shares.reduce((a, b) => (b.seconds < a.seconds ? b : a));
    least.programs.push(p);
    least.seconds += cost(p);
  }
  return shares.filter((s) => s.programs.length);
}

/** Seconds per test program of `crate`, from the output of `cargo test`. */
export function learn(log, crate, programs) {
  const unit = crate.replaceAll("-", "_");
  const times = {};
  let now;
  for (const line of log.replace(/(?:\x1b|\^\[)\[[0-9;]*m/g, "").split("\n")) {
    const name = /Running (?:unittests )?\S+ \(\S*\/([\w-]+)-[0-9a-f]{16}\)/.exec(line)?.[1];
    if (name) now = name === unit ? "unit" : programs.includes(name) ? name : undefined;
    const took = /^.*test result: .* finished in ([\d.]+)s/.exec(line)?.[1];
    if (took && now) {
      times[now] = Number(took);
      now = undefined;
    }
  }
  return times;
}

/**
 * The plan for `files` (paths from the repository root), or for everything
 * when `files` is null.
 */
export function plan(files, crates) {
  const byName = new Map(crates.map((c) => [c.name, c]));
  const changed = new Map(); // crate or job -> the first file that asks for it
  const ask = (what, file) => changed.has(what) || changed.set(what, file);
  if (!files) ask("everything", "every check was asked for");
  for (const file of files ?? []) {
    const crate = crates.find((c) => file.startsWith(`${c.dir}/`));
    const rule = !crate && RULES.find((r) => r.match.test(file));
    const needs = crate ? [crate.name] : (rule?.needs ?? ["everything"]);
    for (const what of needs) ask(what, file);
    if (/(^|\/)Cargo\.toml$/.test(file)) ask("licences", file);
  }

  const why = {}; // crate or job -> why it runs
  const all = changed.get("everything");
  for (const { name } of crates) {
    if (all) {
      why[name] = all;
      continue;
    }
    const inTests = inTestsOf(name, byName);
    const cause = [...changed.keys()].find((c) => inTests.has(c));
    if (cause) why[name] = cause === name ? changed.get(cause) : `${changed.get(cause)}, through ${cause}`;
  }
  const first = (names) => names.map((n) => why[n]).find(Boolean);
  const core = crates.map((c) => c.name).filter((n) => why[n] && !OWN_JOB.includes(n));
  const jobs = {
    rust: first(crates.map((c) => c.name)),
    core: first(core),
    register: why["patina-register"],
    app: all ?? APP_TRIGGERS.map((n) => changed.get(n)).find(Boolean),
    wasm: first(WASM),
    licences: all ?? changed.get("licences"),
    web_shell: all ?? changed.get("web_shell"),
    worker: all ?? changed.get("worker"),
  };
  return {
    // A nextest filter: the crates the `test` job runs, empty for none.
    core: all ? "all()" : core.map((n) => `package(=${n})`).join(" | "),
    crates: core,
    jobs,
  };
}

/** Modules listed in `crates/patina-app/tests/app.rs`. */
export function appModules(source = readFileSync(`${ROOT}/crates/patina-app/tests/app.rs`, "utf8")) {
  return [...source.matchAll(/^\s*mod\s+(\w+)\s*;/gm)].map((m) => m[1]).filter((m) => m !== "common");
}

/** ci.yml's matrix for the app's tests: a share, its compile args, standalone bins, and module filters. */
export function appShares(p, crates, times, machines = APP_MACHINES, modules = appModules()) {
  if (!p.jobs.app) return [];
  const { programs } = crates.find((c) => c.name === "patina-app");
  const standalone = programs.filter((n) => n !== "app");
  const modSet = new Set(modules);
  return share([...modules, ...standalone], times, machines).map((s, i, all) => {
    const mods = s.programs.filter((n) => modSet.has(n));
    const bins = s.programs.filter((n) => n !== "unit" && !modSet.has(n));
    const unit = s.programs.includes("unit");
    const compile = [
      ...(unit ? ["--lib --bins"] : []),
      ...(mods.length ? ["--test app"] : []),
      ...bins.map((n) => `--test ${n}`),
    ];
    const filter = [
      ...mods.map((n) => `${n}::`),
      ...(i === 0 ? ["every_test_file_is_listed"] : []),
    ];
    return {
      share: `${i + 1} of ${all.length}`,
      id: i + 1,
      unit,
      args: compile.join(" "),
      bins: bins.map((n) => `--test ${n}`).join(" "),
      filter: filter.join(" "),
    };
  });
}

/**
 * full.yml's matrix for macOS, where every crate's tests run: the app's
 * modules and standalone binaries on two machines, registration's, and all the
 * others. Each names patina-app, so that every dependency gets the features
 * the cache on main was built with; `--test` and `--lib` still decide what is
 * compiled. Registration's machine also runs one short app program
 * (WITH_REGISTER): with none, cargo builds the crates under every derive macro
 * with other debug settings, misses the cache for all that use them, and takes
 * 11 minutes instead of 3.
 */
const WITH_REGISTER = "headless";

export function macShares(crates, times, modules = appModules()) {
  const programs = (name) => crates.find((c) => c.name === name).programs;
  // Two crates can have a program of the same name; cargo then runs both.
  const tests = (list) => [...new Set(list)].map((n) => `--test ${n}`).join(" ");
  const standalone = programs("patina-app").filter((n) => n !== "app" && n !== WITH_REGISTER);
  const modSet = new Set(modules);
  const app = share([...modules, ...standalone], times, 2, []);
  const others = crates.filter((c) => !OWN_JOB.includes(c.name)).flatMap((c) => c.programs);
  return [
    ...app.map((s, i) => {
      const mods = s.programs.filter((n) => modSet.has(n));
      const bins = s.programs.filter((n) => !modSet.has(n));
      const compile = [
        ...(mods.length ? ["--test app"] : []),
        ...bins.map((n) => `--test ${n}`),
      ];
      const filter = [
        ...mods.map((n) => `${n}::`),
        ...(i === 0 ? ["every_test_file_is_listed"] : []),
      ];
      return {
        name: `app ${i + 1} of ${app.length}`,
        args: `-p patina-app ${compile.join(" ")}`,
        bins: bins.map((n) => `--test ${n}`).join(" "),
        filter: filter.join(" "),
      };
    }),
    {
      name: "registration",
      args: `-p patina-app -p patina-register ${tests([...programs("patina-register"), WITH_REGISTER])}`,
      bins: "",
      filter: "",
    },
    { name: "other crates", args: `--workspace --lib --bins ${tests(others)}`, bins: "", filter: "" },
  ];
}

const TITLES = {
  rust: "fmt and clippy",
  core: "tests of the crates",
  register: "registration tests",
  app: "app tests",
  wasm: "wasm32 check",
  licences: "dependency licences",
  web_shell: "web shell build",
  worker: "view-only Worker",
};

/** The plan as a Markdown table. */
export function table(p) {
  const rows = Object.entries(p.jobs).map(([job, why]) => {
    const what = job === "core" && why && p.core !== "all()" ? `: ${p.crates.join(", ")}` : "";
    return `| ${TITLES[job]}${what} | ${why ? "runs" : "skipped"} | ${why ?? "nothing it tests changed"} |`;
  });
  return ["| Check | | Because of |", "|---|---|---|", ...rows].join("\n");
}

/** The lines for GitHub's job outputs. */
export function outputs(p, shares) {
  const { core, app, ...jobs } = p.jobs;
  return [`core=${p.core}`, `app=${JSON.stringify(shares)}`, ...Object.entries(jobs).map(([job, why]) => `${job}=${Boolean(why)}`)];
}

export const run = (cmd, ...args) =>
  execFileSync(cmd, args, { cwd: ROOT, encoding: "utf8", maxBuffer: 1 << 28 });

export const readWorkspace = () =>
  workspace(JSON.parse(run("cargo", "metadata", "--no-deps", "--format-version", "1")));

/** Files that differ from where this branch left `base`, uncommitted ones included. */
function changedFiles(base) {
  const from = run("git", "merge-base", base, "HEAD").trim();
  // Without renames, a moved file counts at both its old and its new path.
  const names = run("git", "diff", "-z", "--name-only", "--no-renames", from);
  const untracked = run("git", "ls-files", "-z", "--others", "--exclude-standard");
  return (names + untracked).split("\0").filter(Boolean);
}

export const readTimes = () => JSON.parse(readFileSync(TIMES, "utf8"));

/** Replaces the times of the programs in `logs`; the slowest log counts. */
function relearn(logs, crates) {
  const { programs } = crates.find((c) => c.name === "patina-app");
  const known = [...appModules(), ...programs.filter((n) => n !== "app")];
  const learned = {};
  for (const file of logs) {
    for (const [name, s] of Object.entries(learn(readFileSync(file, "utf8"), "patina-app", programs))) {
      learned[name] = Math.max(learned[name] ?? 0, Math.round(s));
    }
  }
  const all = { ...readTimes(), ...learned };
  // Entries that no longer exist go.
  const kept = Object.entries(all).filter(([name]) => name === "unit" || known.includes(name));
  const sorted = Object.fromEntries(kept.sort((a, b) => b[1] - a[1] || (a[0] < b[0] ? -1 : 1)));
  writeFileSync(TIMES, `${JSON.stringify(sorted, null, 2)}\n`);
  console.log(`${Object.keys(learned).length} of ${known.length + 1} times are new`);
}

function main(args) {
  const crates = readWorkspace();
  if (args[0] === "--learn") return relearn(args.slice(1), crates);
  if (args[0] === "--mac") return console.log(JSON.stringify(macShares(crates, readTimes())));
  const at = args.indexOf("--base");
  const base = at >= 0 ? args[at + 1] : "origin/main";
  const p = plan(args.includes("--all") ? null : changedFiles(base), crates);
  const shares = appShares(p, crates, readTimes());
  const { GITHUB_OUTPUT, GITHUB_STEP_SUMMARY } = process.env;
  console.log(args.includes("--json") ? JSON.stringify({ ...p, app: shares }, null, 2) : table(p));
  if (GITHUB_OUTPUT) appendFileSync(GITHUB_OUTPUT, `${outputs(p, shares).join("\n")}\n`);
  if (GITHUB_STEP_SUMMARY) appendFileSync(GITHUB_STEP_SUMMARY, `${table(p)}\n`);
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) main(process.argv.slice(2));
