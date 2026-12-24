#!/usr/bin/env node
// Which machines the heavy jobs of ci.yml and full.yml run on: GitHub's, or
// Namespace's (namespace.so), which are faster and cost money.
//
//   node scripts/runners.mjs                 what the variable below gives
//   node scripts/runners.mjs --on namespace  (or github), whatever it says
//
// One setting decides, the repository variable NAMESPACE_UNTIL (Settings >
// Secrets and variables > Actions > Variables): a date such as 2027-01-20.
// Up to and including that day (UTC) the jobs run on Namespace. Without it, or
// after it, they run on GitHub's machines, so a trial ends by itself.
//
// Deploys and releases, the jobs that hold secrets, always stay on GitHub.
// Tests: node --test scripts/runners.test.mjs
import { appendFileSync } from "node:fs";
import { pathToFileURL } from "node:url";

/** Machines that share the app's tests: fewer on Namespace, but larger. */
export const APP_MACHINES = { github: 4, namespace: 2 };
const MAC_MACHINES = 4; // macShares() in test-plan.mjs

/** Job -> what `runs-on` gets. A job of several machines has a number each. */
const jobs = (linux, mac) => ({
  ...Object.fromEntries(["lint", "test", "register"].map((job) => [job, linux(job)])),
  ...Object.fromEntries([1, 2, 3, 4].slice(0, APP_MACHINES.github).map((n) => [`app${n}`, linux("app", n)])),
  ...Object.fromEntries(Array.from({ length: MAC_MACHINES }, (_, i) => [`mac${i + 1}`, mac("mac", i + 1)])),
});
export const GITHUB = jobs(() => "ubuntu-latest", () => "macos-latest");

// Each machine has a cache volume of its own, because the last job to finish
// replaces the whole volume. A pull request's Linux machines together fit the
// 32 processors Namespace's smallest plan runs at once.
const SHAPES = { lint: "4x8", test: "8x16", register: "4x8", app: "8x16" };
const volume = (machine, tag) => [`nscloud-${machine}-with-cache`, `nscloud-cache-tag-patina-${tag}`, "nscloud-cache-size-50gb"];
export const NAMESPACE = jobs(
  (job, n = "") => volume(`ubuntu-26.04-amd64-${SHAPES[job]}`, `${job}${n}`),
  (job, n) => volume("macos-tahoe-arm64-6x14", `${job}${n}`),
);

/** "namespace" or "github", for the variable's value on a day. */
export function choose(until, today) {
  const day = (until ?? "").trim();
  if (!day) return "github";
  if (!/^\d{4}-\d{2}-\d{2}$/.test(day) || Number.isNaN(Date.parse(day))) {
    throw new Error(`NAMESPACE_UNTIL must be a date like 2027-01-20, not "${day}"`);
  }
  return today.toISOString().slice(0, 10) <= day ? "namespace" : "github";
}

function main(args) {
  const { NAMESPACE_UNTIL, GITHUB_OUTPUT } = process.env;
  const on = args[args.indexOf("--on") + 1 || args.length] || choose(NAMESPACE_UNTIL, new Date());
  if (!(on in APP_MACHINES)) throw new Error(`--on is github or namespace, not "${on}"`);
  const machines = on === "namespace" ? NAMESPACE : GITHUB;
  const lines = [`cloud=${on}`, `machines=${JSON.stringify(machines)}`, `app_machines=${APP_MACHINES[on]}`];
  console.log(lines.join("\n"));
  if (GITHUB_OUTPUT) appendFileSync(GITHUB_OUTPUT, `${lines.join("\n")}\n`);
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) main(process.argv.slice(2));
