// node --test scripts/gcp-firestore-test.test.mjs
// Nothing here reaches Google: a stand-in for `gcloud` answers, and runs the
// job here with a stand-in for the tests.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { address, mostItCosts, results } from "./gcp-firestore-test.mjs";

const script = fileURLToPath(new URL("gcp-firestore-test.mjs", import.meta.url));

/** Run the script; the stand-in gcloud refuses `failAt`. */
function runWith(failAt, tests) {
  const dir = mkdtempSync(join(tmpdir(), "gcp-firestore-"));
  try {
    for (const d of ["bin", "tmp", "bucket"]) mkdirSync(join(dir, d));
    writeFileSync(join(dir, "tests"), `#!/bin/bash\n${tests}\n`, { mode: 0o755 });
    writeFileSync(
      join(dir, "bin/gcloud"),
      `#!/bin/bash
echo "$*" >> "${dir}/calls"
case "$*" in ${failAt ? `*"${failAt}"*) echo "refused" >&2; exit 1 ;;` : ""}
  "firestore databases create"*) echo "$*" | sed 's/.*--database=\\([^ ]*\\).*/\\1/' > "${dir}/database" ;;
  "firestore databases delete"*) rm "${dir}/database" ;;
  "firestore databases list"*) [ -f "${dir}/database" ] && echo "[{\\"name\\":\\"projects/p/databases/$(cat "${dir}/database")\\"}]" || echo "[]" ;;
  "firestore databases describe"*) echo '{"uid":"u-1","locationId":"us-east4"}' ;;
  "storage cp gs://"*) cp "${dir}/bucket/out.txt" "$4" ;;
  "storage cp "*) shift 2; while [ $# -gt 2 ]; do case "$2" in gs://*/tests) cp "$1" "${dir}/bucket/tests" ;; *) cp "$1" "${dir}/bucket/" ;; esac; shift; done ;;
  "run jobs execute"*) WORK="${dir}/bucket" bash "${dir}/bucket/task.sh"; echo '{"metadata":{"name":"x-1"}}' ;;
  "run jobs executions describe"*) echo '{"status":{"startTime":"2026-01-01T00:00:00Z","completionTime":"2026-01-01T00:01:00Z"}}' ;;
  *) echo "[]" ;;
esac
`,
      { mode: 0o755 },
    );
    const key = { type: "service_account", project_id: "test-project", client_email: "t@example.com", private_key: "THE-SECRET-PART" };
    const r = spawnSync(process.execPath, [script, "--run", "--program", join(dir, "tests"), "--every", "1"], {
      encoding: "utf8",
      env: { PATH: `${dir}/bin:${process.env.PATH}`, TMPDIR: join(dir, "tmp"), GCP_SA_KEY_B64: Buffer.from(JSON.stringify(key)).toString("base64") },
    });
    return { ...r, calls: readFileSync(join(dir, "calls"), "utf8").trim().split("\n"), left: readdirSync(join(dir, "tmp")).filter((f) => f.startsWith("patina-")) };
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

const PASSES = `case "$*" in *--ignored*) echo 'measured {"add_slide_ms":7.0}' ;; *) echo "test a ... ok"; echo "test c ... ok"; echo "test result: ok. 2 passed; 0 failed; 1 ignored" ;; esac`;
const FAILS = `echo "test records::mongodb::b ... FAILED"; echo "the reason"; echo "test result: FAILED. 50 passed; 1 failed; 1 ignored"; exit 101`;

function allGone(r) {
  assert.deepEqual(r.left, []);
  assert.ok(!(r.stdout + r.stderr + r.calls.join()).includes("THE-SECRET-PART"));
  for (const c of ["run jobs delete patina-firestore-test", "storage rm --recursive gs://test-project-patina-firestore-test"]) {
    assert.ok(r.calls.some((x) => x.startsWith(c)), c);
  }
}

test("the figures", () => {
  assert.ok(mostItCosts() < 1, `${mostItCosts()}`);
  const a = address({ uid: "u", locationId: "us-east4" }, "db");
  assert.ok(a.startsWith("mongodb://u.us-east4.firestore.goog:443/db?loadBalanced=true"), a);
  assert.throws(() => address({}, "db"));
  assert.equal(results("Killed").finished, false);
  // Stopped halfway, after the measuring had ended well.
  const cut = results("test result: ok. 1 passed\nmeasured {\"a\":1}\n== tests\ntest b ... FAILED\ntest c ... ok\nexit 124\n");
  assert.deepEqual(cut, { finished: false, passed: 1, failed: 1, failures: ["b"], measured: { a: 1 } });
});

test("a run says what passed and removes everything", () => {
  const r = runWith(null, PASSES);
  assert.equal(r.status, 0, r.stderr);
  const said = JSON.parse(r.stdout.slice(r.stdout.indexOf("{")));
  assert.deepEqual([said.finished, said.passed, said.failed, said.measured.add_slide_ms], [true, 2, 0, 7]);
  allGone(r);
  assert.ok(r.calls.some((c) => c.startsWith("firestore databases delete --database=patina-firestore-test-")));
  const job = r.calls.find((c) => c.startsWith("run jobs create"));
  assert.ok(job.includes("--service-account=t@example.com") && job.includes("--max-retries=0"), job);
  assert.ok(r.calls.some((c) => c.includes("--public-access-prevention")), "the bucket is private");
});

test("a test that fails is named, with its reason", () => {
  const r = runWith(null, FAILS);
  assert.equal(r.status, 1);
  assert.ok(r.stdout.includes("records::mongodb::b") && r.stderr.includes("the reason"));
  allGone(r);
});

test("a run that fails removes what it made, and the key", () => {
  for (const failAt of ["firestore databases create", "storage buckets create", "run jobs create"]) {
    const r = runWith(failAt, PASSES);
    assert.equal(r.status, 1, r.stdout);
    allGone(r);
    if (!failAt.startsWith("firestore")) assert.ok(r.calls.some((c) => c.startsWith("firestore databases delete")), failAt);
  }
});
