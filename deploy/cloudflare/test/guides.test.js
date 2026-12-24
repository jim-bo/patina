// The page of recorded demos (scripts/guides.py): every guided demo is on it,
// with its steps.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, readdirSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { test } from "node:test";

const root = fileURLToPath(new URL("../../../", import.meta.url));

test("the recordings page shows every guided demo", () => {
  const out = mkdtempSync(join(tmpdir(), "guides-"));
  try {
    execFileSync("python3", [join(root, "deploy/cloudflare/scripts/guides.py"), out, "--no-video"]);
    const page = readFileSync(join(out, "index.html"), "utf8");
    const demos = readdirSync(join(root, "guides")).filter((f) => f.endsWith(".toml"));
    assert.equal(page.match(/<article /g).length, demos.length);
    for (const f of demos) {
      const id = f.replace(".toml", "");
      const article = page.split(`<article id="${id}">`)[1]?.split("</article>")[0];
      assert.ok(article, `${id} is on the page`);
      assert.ok(article.includes(`src="${id}.mp4"`), `${id} has its video`);
      const steps = readFileSync(join(root, "guides", f), "utf8").match(/^\[\[steps\]\]/gm).length;
      assert.equal(article.match(/<li>/g).length, steps, `${id} has all its steps`);
    }
    // Nothing of the template or the demos' markup is left over.
    assert.doesNotMatch(page, /\{\{|\*\*/);
  } finally {
    rmSync(out, { recursive: true });
  }
});

test("the front page leads to the recordings", () => {
  const front = readFileSync(join(root, "deploy/cloudflare/public/index.html"), "utf8");
  assert.ok(front.includes('href="/guides/"'));
});
