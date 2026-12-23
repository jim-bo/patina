#!/usr/bin/env node
// Which quick checks (.github/workflows/ci.yml) a change needs, and why.
//
//   node scripts/test-plan.mjs                what this branch would run in CI
//   node scripts/test-plan.mjs --base REF     compared with REF instead of origin/main
//   node scripts/test-plan.mjs --all          everything, as on main
//   node scripts/test-plan.mjs --json         the plan as JSON
//
// A crate's tests run when a changed file belongs to that crate or to one it
// is built on; cargo says which those are, so the map is never out of date.
// Files outside a crate follow RULES below. A file no rule knows means
// everything runs, so forgetting a rule costs minutes, never a missed test.
// Main always runs everything.
//
// On GitHub it also writes the job outputs and a table on the run's page.
// Tests: node --test scripts/test-plan.test.mjs
import { execFileSync } from "node:child_process";
import { appendFileSync } from "node:fs";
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
  { match: /^scripts\/(test-plan.*|ci-test-services\.sh|orthanc-test\.json|slurm-test-cluster\.sh)$/, needs: ["everything"] },
  // Pages that tests compare with the code.
  { match: /^docs\/commands\.md$/, needs: ["patina-app"] },
  { match: /^docs\/datasets\.md$/, needs: ["patina-catalog"] },
  { match: /^docs\/openapi\.json$/, needs: ["patina-server"] },
  // Data compiled into the crates, or read by their tests.
  { match: /^catalog\//, needs: ["patina-core", "patina-catalog", "worker"] },
  { match: /^workflows\//, needs: ["patina-core", "patina-app"] },
  { match: /^guides\//, needs: ["patina-app"] },
  { match: /^packaging\/icons\//, needs: ["patina-app"] },
  { match: /^scripts\/make-ome-fixtures\.py$/, needs: ["patina-slide"] },
  { match: /^deploy\/cloudflare\/test\/fixtures\//, needs: ["patina-catalog", "worker"] },
  // The web parts. The Worker's pages share a file with the web shell.
  { match: /^web-shell\//, needs: ["web_shell", "worker"] },
  { match: /^deploy\/cloudflare\//, needs: ["worker"] },
  // Nothing in the quick checks reads these. The end-to-end scripts run in
  // full.yml.
  { match: /\.md$/, needs: [] },
  { match: /^(docs|brand|e2e|mockups|packaging|scripts|spikes|theme|deploy|test-corpus)\//, needs: [] },
  { match: /^(LICENSE|book\.toml|\.gitignore|\.gitattributes)$/, needs: [] },
];

// The app's tests take 15 minutes, so for now they run only for changes in
// these crates themselves, not in everything the app is built on.
const APP_TRIGGERS = ["patina-app", "patina-core", "patina-api"];
// Crates with a test job of their own; the `test` job has all the others.
const OWN_JOB = ["patina-app", "patina-register"];
// Crates the browser build compiles by name (ci.yml's `wasm` job).
const WASM = ["patina-core", "patina-api", "patina-remote", "patina-app"];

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
export function outputs(p) {
  const { core, ...jobs } = p.jobs;
  return [`core=${p.core}`, ...Object.entries(jobs).map(([job, why]) => `${job}=${Boolean(why)}`)];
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

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const args = process.argv.slice(2);
  const at = args.indexOf("--base");
  const base = at >= 0 ? args[at + 1] : "origin/main";
  const p = plan(args.includes("--all") ? null : changedFiles(base), readWorkspace());
  console.log(args.includes("--json") ? JSON.stringify(p, null, 2) : table(p));
  if (process.env.GITHUB_OUTPUT) appendFileSync(process.env.GITHUB_OUTPUT, `${outputs(p).join("\n")}\n`);
  if (process.env.GITHUB_STEP_SUMMARY) appendFileSync(process.env.GITHUB_STEP_SUMMARY, `${table(p)}\n`);
}
