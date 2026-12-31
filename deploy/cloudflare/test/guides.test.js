// The page of recorded demos (scripts/guides.py): every guided demo is on it,
// with its steps.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, readdirSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { test } from "node:test";

import worker from "../src/worker.js";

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

// CAMELYON16 publishes six outlines of tumour on this slide, and one area
// left out of one of them (#1095).
test("the front page's example says how many outlines tumor_091 has", () => {
  const front = readFileSync(join(root, "deploy/cloudflare/public/index.html"), "utf8");
  const said = front.split("<b>tumor_091</b>")[1].split("</div>")[0];
  assert.match(said, /six outlines of tumour/);
  assert.doesNotMatch(said, /one metastasis/);
});

test("the front page leads to the recordings", () => {
  const front = readFileSync(join(root, "deploy/cloudflare/public/index.html"), "utf8");
  assert.ok(front.includes('href="/guides/"'));
});

test("a demo that runs in the browser has its slides, steps and result", async () => {
  const out = mkdtempSync(join(tmpdir(), "guides-"));
  try {
    execFileSync("python3", [join(root, "deploy/cloudflare/scripts/guides.py"), join(out, "guides"), "--no-video"]);
    const asked = [];
    const env = {
      ASSETS: {
        async fetch(request) {
          try {
            const path = new URL(request.url).pathname;
            return new Response(readFileSync(join(out, path)), { headers: { "content-type": path.endsWith(".json") ? "application/json" : "application/octet-stream" } });
          } catch {
            return new Response("<p>not found", { status: 404, headers: { "content-type": "text/html" } });
          }
        },
      },
      // A site with nothing published: no more of R2 is asked for.
      SNAPSHOT: {
        async get(key) {
          const site = { "current.json": { format: 1, version: "tours", manifest: "m.json" }, "m.json": { version: "tours", routes: {}, images: [], projects: [] } }[key];
          if (!site) asked.push(key);
          return site ? { text: async () => JSON.stringify(site) } : null;
        },
      },
    };
    const get = (path) => worker.fetch(new Request(`https://patina.bio${path}`), env, { waitUntil() {} });

    const index = JSON.parse(readFileSync(join(out, "guides/tours/index.json")));
    assert.deepEqual(index.map((t) => t.id), ["alignment"]);
    const tour = JSON.parse(readFileSync(join(out, "guides/tours/alignment.json")));
    assert.ok(tour.steps.every((s) => s.title && !s.web && !s.command));
    const names = tour.slides.map((s) => s.name);
    assert.ok(names.includes(tour.open));
    const [found] = tour.registrations;
    assert.ok(names.includes(found.fixed) && names.includes(found.moving));
    assert.equal(found.details.status, "verified");
    // It meets what the same step asks of the Mac app.
    const wanted = tour.steps.find((s) => s.expect).expect["compare.last_run.error_um"].max;
    assert.ok(found.error_um < wanted);

    const project = await (await get(`/api/v1/projects/${tour.project}`)).json();
    assert.equal(project.name, tour.title);
    for (const s of tour.slides) {
      const info = await get(`/api/v1/images/${s.image}/info`);
      assert.equal(info.status, 200, s.name);
      const { levels } = await info.json();
      assert.deepEqual([levels[0].width, levels[0].height], s.size);
      const tile = await get(`/api/v1/images/${s.image}/tiles/0/0/0${s.name === "Multiplex" ? "?c=0&enc=view" : ""}`);
      assert.equal(tile.status, 200, `${s.name} at full size`);
      assert.match(tile.headers.get("content-type"), /^(image\/|application\/x-patina-view)/);
    }
    assert.deepEqual(asked, []);
    assert.equal((await get("/api/v1/projects/guide.nothing")).status, 404);
  } finally {
    rmSync(out, { recursive: true });
  }
});
