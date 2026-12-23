// node --test scripts/gcp-tile-test.test.mjs
// Nothing here reaches Google: a stand-in `gcloud` records what it is asked.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { countCopies, imageId, mostItCosts, publicSlides, summary } from "./gcp-tile-test.mjs";

const script = fileURLToPath(new URL("gcp-tile-test.mjs", import.meta.url));

test("only public slides are used", () => {
  const slides = publicSlides(8);
  assert.equal(new Set(slides).size, 8);
  for (const s of slides) assert.match(s, /^s3:\/\/camelyon-dataset\//);
  assert.match(imageId(slides[0]), /^[0-9a-f]{20}$/);
});

test("the figures", () => {
  // 100 copies for an hour is the $21 in the design document.
  assert.equal(Math.round(mostItCosts({ copies: 100, seconds: 3600, tilesPerSecond: 0 })), 21);
  const s = summary(
    [
      { at: 1, ms: 900, status: 200, bytes: 1e6 },
      { at: 8, ms: 100, status: 200, bytes: 1e6 },
      { at: 9, ms: 5, status: 429, bytes: 0 },
      { at: 9, ms: null, status: "TimeoutError", bytes: 0 },
    ],
    10,
  );
  assert.equal(s.tiles, 2);
  assert.equal(s.failed, 2);
  assert.equal(s.second_half.p95_ms, 100);
  const point = (at, n) => ({ interval: { endTime: `2026-12-23T10:0${at}:00Z` }, value: { int64Value: String(n) } });
  assert.deepEqual(
    countCopies([
      { metric: { labels: { state: "active" } }, points: [point(2, 0), point(1, 40)] },
      { metric: { labels: { state: "idle" } }, points: [point(2, 3)] },
    ]),
    [
      { at: "2026-12-23T10:01", active: 40, idle: 0 },
      { at: "2026-12-23T10:02", active: 0, idle: 3 },
    ],
  );
});

/** Run the script against a stand-in gcloud that fails at `failAt`. */
function runWith(failAt) {
  const dir = mkdtempSync(join(tmpdir(), "gcp-test-"));
  const secret = "THE-SECRET-PART";
  const key = { type: "service_account", project_id: "test-project", client_email: "t@example.com", private_key: secret };
  try {
    mkdirSync(join(dir, "bin"));
    mkdirSync(join(dir, "tmp"));
    writeFileSync(
      join(dir, "bin/gcloud"),
      `#!/bin/sh
echo "$*" >> "${dir}/calls"
env | grep -c "GCP_SA_KEY\\|CLOUDSDK_AUTH_ACCESS_TOKEN" >> "${dir}/leaks"
case "$*" in
  *activate*) stat -c %a "$CLOUDSDK_CONFIG" "$CLOUDSDK_CONFIG/key.json" > "${dir}/modes"; grep -q ${secret} "$CLOUDSDK_CONFIG/key.json" || exit 9 ;;
esac
case "$*" in *"${failAt}"*) echo "refused" >&2; exit 1 ;; esac
echo "[]"
`,
      { mode: 0o755 },
    );
    const r = spawnSync(process.execPath, [script, "--run"], {
      encoding: "utf8",
      env: {
        PATH: `${dir}/bin:${process.env.PATH}`,
        TMPDIR: `${dir}/tmp`,
        CLOUDSDK_AUTH_ACCESS_TOKEN: "placeholder",
        GCP_SA_KEY_B64: Buffer.from(JSON.stringify(key)).toString("base64"),
      },
    });
    const read = (f) => readFileSync(join(dir, f), "utf8").trim().split("\n");
    return { ...r, secret, calls: read("calls"), leaks: read("leaks"), modes: read("modes"), left: readdirSync(join(dir, "tmp")) };
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

test("the key stays in a private folder and is gone afterwards", () => {
  for (const failAt of ["activate-service-account", "run deploy"]) {
    const r = runWith(failAt);
    assert.equal(r.status, 1, r.stderr);
    assert.deepEqual(r.modes, ["700", "600"]);
    assert.deepEqual(r.left, [], "the folder with the key is deleted");
    assert.ok(!(r.stdout + r.stderr + r.calls.join()).includes(r.secret));
    assert.ok(r.leaks.every((n) => n === "0"), "gcloud does not get the variable itself");
  }
});

test("a run that fails removes what it made", () => {
  const { calls } = runWith("run deploy");
  assert.ok(calls.some((c) => c.startsWith(`run services delete patina-tile-test`)));
  assert.ok(calls.some((c) => c.startsWith(`artifacts repositories delete patina-tile-test`)));
  assert.ok(calls.some((c) => c.includes("--no-allow-unauthenticated")), "the server is private");
});
