// Every page can be left out of the counts: scripts/stamp.mjs puts
// scripts/not-counted.js in its head. What that does in a browser is
// checked by e2e/shell/view-only.mjs.
import { test } from "node:test";
import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { stamp, stampAll } from "../scripts/stamp.mjs";

test("the script comes before any other, once", () => {
  const page = '<!doctype html><html><head><meta charset="utf-8"><script src="a.js"></script></head><body></body></html>';
  const done = stamp(page, "S()");
  assert.ok(done.indexOf("charset") < done.indexOf("S()") && done.indexOf("S()") < done.indexOf("a.js"));
  assert.equal(stamp(done, "S()"), done);
  assert.match(stamp('<head class="x"><script>a</script></head>', "S()"), /^<head class="x">\n<script id="not-counted">/);
  assert.equal(stamp("<p>a fragment</p>", "S()"), null);
});

test("pages in every folder get it, and nothing else changes", () => {
  const dir = mkdtempSync(join(tmpdir(), "patina-stamp-"));
  try {
    mkdirSync(join(dir, "docs", "deep"), { recursive: true });
    for (const f of ["index.html", "docs/deep/a.html"]) writeFileSync(join(dir, f), "<head></head>");
    writeFileSync(join(dir, "docs", "b.js"), "<head></head>");
    assert.equal(stampAll(dir), 2);
    assert.match(readFileSync(join(dir, "docs/deep/a.html"), "utf8"), /patinaNotCounted/);
    assert.equal(readFileSync(join(dir, "docs/b.js"), "utf8"), "<head></head>");
  } finally {
    rmSync(dir, { recursive: true });
  }
});
