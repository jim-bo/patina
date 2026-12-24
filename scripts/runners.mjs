#!/usr/bin/env node
// Which machines a pull request's heavy checks (ci.yml) run on: GitHub's, or
// Namespace's (namespace.so), which are faster and cost money.
//
//   node scripts/runners.mjs                 what the variable below gives
//   node scripts/runners.mjs --on namespace  (or github), whatever it says
//
// One setting decides, the repository variable NAMESPACE_UNTIL (Settings >
// Secrets and variables > Actions > Variables): a date such as 2027-01-20.
// Up to and including that day (UTC) pull requests use Namespace. Without it,
// or after it, they use GitHub's machines, so a trial ends by itself.
//
// Main always uses GitHub's machines: nobody waits for it, and its runs save
// the caches that pull requests need once they are back on GitHub. The jobs
// that hold secrets, deploys and releases, stay there too.
// Tests: node --test scripts/runners.test.mjs
import { appendFileSync } from "node:fs";
import { pathToFileURL } from "node:url";

/** Machines that share the app's tests: fewer on Namespace, but larger. */
export const APP_MACHINES = { github: 4, namespace: 2 };

export const GITHUB = Object.fromEntries(
  ["lint", "test", "register", "app1", "app2", "app3", "app4"].map((job) => [job, "ubuntu-latest"]),
);

// Only the jobs that decide how long a pull request waits. Clippy and the
// registration tests are done well before them on GitHub's machines too.
// Namespace's smallest plan runs 32 processors at once; these take 24.
// Each has a cache volume of its own (its size in GB),
// because the last job to finish replaces the whole volume. A volume that
// overflows starts empty again; an app machine's target/ takes 21 GB.
const machine = (job, gb) => [
  "nscloud-ubuntu-26.04-amd64-8x16-with-cache",
  `nscloud-cache-tag-patina-${job}`,
  `nscloud-cache-size-${gb}gb`,
];
export const NAMESPACE = {
  ...GITHUB,
  test: machine("test", 40),
  app1: machine("app1", 50),
  app2: machine("app2", 50),
};

/** "namespace" or "github", for the variable's value, a day and what started the run. */
export function choose(until, today, event) {
  const day = (until ?? "").trim();
  if (!day) return "github";
  if (!/^\d{4}-\d{2}-\d{2}$/.test(day) || Number.isNaN(Date.parse(day))) {
    throw new Error(`NAMESPACE_UNTIL must be a date like 2027-01-20, not "${day}"`);
  }
  return event === "pull_request" && today.toISOString().slice(0, 10) <= day ? "namespace" : "github";
}

function main(args) {
  const { NAMESPACE_UNTIL, GITHUB_EVENT_NAME, GITHUB_OUTPUT } = process.env;
  const on = args[args.indexOf("--on") + 1 || args.length] || choose(NAMESPACE_UNTIL, new Date(), GITHUB_EVENT_NAME);
  if (!(on in APP_MACHINES)) throw new Error(`--on is github or namespace, not "${on}"`);
  const machines = on === "namespace" ? NAMESPACE : GITHUB;
  const lines = [`cloud=${on}`, `machines=${JSON.stringify(machines)}`, `app_machines=${APP_MACHINES[on]}`];
  console.log(lines.join("\n"));
  if (GITHUB_OUTPUT) appendFileSync(GITHUB_OUTPUT, `${lines.join("\n")}\n`);
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) main(process.argv.slice(2));
