// node --test scripts/gcp-warm-catalog.test.mjs
// Nothing here reaches Google or a slide: stand-ins for `gcloud` and
// `patina-server` answer.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { results, trialCost, wholeCatalog } from "./gcp-warm-catalog.mjs";

const script = fileURLToPath(new URL("gcp-warm-catalog.mjs", import.meta.url));
const task = fileURLToPath(new URL("../deploy/cloudflare/warm-cloud-run/task.sh", import.meta.url));
const id = (n) => String(n).padStart(20, "0");

function inFolder(f) {
  const dir = mkdtempSync(join(tmpdir(), "gcp-warm-"));
  try {
    mkdirSync(join(dir, "bin"));
    return f(dir);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}
const program = (dir, name, text) => writeFileSync(join(dir, "bin", name), text, { mode: 0o755 });

/** A whole pack with one tile of 3 bytes, as the server writes them. */
const PACK = `import json, struct, sys
h = json.dumps({"tiles": 1, "thumbnail": False}).encode()
at = 8 + len(h) + 12
data = b"PTP1" + struct.pack("<I", len(h)) + h + struct.pack("<QI", at, 3) + b"abc"
`;

test("the figures", () => {
  const [likely, most] = trialCost({ slides: 100, machines: 4 });
  assert.ok(likely < most && most < 0.5, `${likely} ${most}`);
  const all = wholeCatalog({ slides: 78976, secondsPerSlide: 0.3, mbPerSlide: 2.7 });
  assert.equal(all.gigabytes, 213);
  assert.equal(all.compute_usd, 2.08);
  assert.equal(all.sending_out_usd, 25.59);
});

test("each machine makes its share, and a second go only what is missing", () =>
  inFolder((dir) => {
    program(
      dir,
      "patina-server",
      `#!/usr/bin/env python3
${PACK}
import os
out = sys.argv[sys.argv.index("--out") + 1]
os.makedirs(out, exist_ok=True)
for line in sys.stdin:
    n = line.strip().rsplit("/", 1)[-1]
    if n == "${id(4)}" and not os.path.exists("${dir}/again"):
        print(json.dumps({"image": n, "error": "the network"}, separators=(",", ":")), flush=True)
        continue
    open(f"{out}/{n}.pack", "wb").write(data)
    print(json.dumps({"image": n, "bytes": len(data), "tiles": 1}, separators=(",", ":")), flush=True)
`,
    );
    writeFileSync(join(dir, "slides.tsv"), [1, 2, 3, 4, 5].map((n) => `${n % 2 ? 1 : 3}\t${id(n)}\ts3://b/${id(n)}\n`).join(""));
    const run = (index, attempt = 0) => {
      const r = spawnSync("bash", [task], {
        encoding: "utf8",
        env: { ...process.env, PATH: `${dir}/bin:${process.env.PATH}`, WORK: dir, CLOUD_RUN_TASK_INDEX: `${index}`, CLOUD_RUN_TASK_COUNT: "2", CLOUD_RUN_TASK_ATTEMPT: `${attempt}` },
      });
      assert.equal(r.status, 0, r.stderr);
      return JSON.parse(r.stdout);
    };
    const first = run(0);
    assert.deepEqual([first.asked, first.made, first.failed], [2, 1, 1]);
    assert.equal(run(1).made, 3);
    writeFileSync(join(dir, "again"), "");
    const second = run(0, 1);
    assert.deepEqual([second.asked, second.made], [1, 1]);
    for (const n of [1, 2, 3, 4, 5]) assert.ok(existsSync(join(dir, `packs/overview/${n % 2 ? 1 : 3}/${id(n)}.pack`)));

    // Truncated on the way.
    writeFileSync(join(dir, `packs/overview/1/${id(1)}.pack`), readFileSync(join(dir, `packs/overview/1/${id(1)}.pack`)).subarray(0, 40));
    const at = (s) => new Date(s * 1000).toISOString();
    const r = results(dir, { asked: 5, all: 1000, tasks: [{ status: { startTime: at(0), completionTime: at(10) } }, { status: { startTime: at(0), completionTime: at(100) } }] });
    assert.deepEqual([r.whole_packs, r.broken_packs, r.errors.length], [4, 1, 1]);
    assert.equal(r.machine_seconds_billed, 160, "a minute at least for each");
    assert.equal(r.whole_catalog.slides, 1000);
  }));

/** Run the script against a stand-in gcloud that fails at `failAt`. */
const runWith = (failAt) =>
  inFolder((dir) => {
    mkdirSync(join(dir, "tmp"));
    program(
      dir,
      "gcloud",
      `#!/bin/bash
echo "$*" >> "${dir}/calls"
case "$*" in *"${failAt}"*) echo "refused" >&2; exit 1 ;; esac
echo "[]"
`,
    );
    const key = { type: "service_account", project_id: "test-project", client_email: "t@example.com", private_key: "THE-SECRET-PART" };
    const r = spawnSync(process.execPath, [script, "--run", "--slides", "3"], {
      encoding: "utf8",
      env: { PATH: `${dir}/bin:${process.env.PATH}`, TMPDIR: join(dir, "tmp"), GCP_SA_KEY_B64: Buffer.from(JSON.stringify(key)).toString("base64") },
    });
    return { ...r, calls: readFileSync(join(dir, "calls"), "utf8").trim().split("\n"), left: readdirSync(join(dir, "tmp")) };
  });

test("a run that fails removes what it made, and the key", () => {
  for (const failAt of ["storage buckets create", "run jobs create"]) {
    const r = runWith(failAt);
    assert.equal(r.status, 1, r.stdout);
    assert.deepEqual(r.left, []);
    assert.ok(!(r.stdout + r.stderr + r.calls.join()).includes("THE-SECRET-PART"));
    for (const c of ["run jobs delete patina-warm-trial", "artifacts repositories delete patina-warm-trial", "storage rm --recursive gs://test-project-patina-warm-trial"]) {
      assert.ok(r.calls.some((x) => x.startsWith(c)), `${failAt}: ${c}`);
    }
    assert.ok(r.calls.some((c) => c.includes("--public-access-prevention")), "the bucket is private");
  }
});
