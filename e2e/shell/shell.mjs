// The HTML shell, end to end and against the classic viewer: `patina
// serve` with the shell at /app/ and the classic viewer at /app/classic.html,
// driven in headless Chromium on a throttled link, fresh cache each run.
//
//   (cd crates/patina-app && trunk build --release)
//   (cd web-shell && npm ci && npm run build)
//   node e2e/shell/shell.mjs [target/debug/patina] [crates/patina-app/dist] [web-shell/dist]
//
// Prints a JSON timing table and writes screenshots to e2e-out/shell-*.png.
// MBPS (default 50) and LATENCY_MS (default 20) set the link.
import { spawn } from "node:child_process";
import { cpSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createRequire } from "node:module";
import { freePort } from "../port.mjs";

const require = createRequire(import.meta.url);
const { chromium } = require("playwright");

const bin = process.argv[2] || "target/debug/patina";
const dist = process.argv[3] || "crates/patina-app/dist";
const shellDist = process.argv[4] || "web-shell/dist";
const mbps = Number(process.env.MBPS || 50);
const latency = Number(process.env.LATENCY_MS || 20);
const out = "e2e-out";
mkdirSync(out, { recursive: true });

// One folder for /app/: the wasm build, with the shell under shell/.
const web = mkdtempSync(join(tmpdir(), "patina-shell-web-"));
cpSync(dist, web, { recursive: true });
cpSync(shellDist, join(web, "shell"), { recursive: true });

const data = mkdtempSync(join(tmpdir(), "patina-shell-data-"));
const port = await freePort();
const origin = `http://127.0.0.1:${port}`;
const server = spawn(bin, ["serve", "--data", data, "--web", web, "--addr", `127.0.0.1:${port}`], {
  stdio: ["ignore", "pipe", "inherit"],
});
await new Promise((resolve, reject) => {
  let buf = "";
  server.stdout.on("data", (d) => {
    buf += d;
    if (buf.includes("Patina server on")) resolve();
  });
  server.on("exit", (c) => reject(new Error(`patina serve exited with ${c}`)));
  setTimeout(() => reject(new Error("patina serve did not start")), 30000);
});
const token = readFileSync(join(data, "local-token"), "utf8").trim();
async function api(method, path, body) {
  const r = await fetch(origin + "/api/v1" + path, {
    method,
    headers: { authorization: `Bearer ${token}`, "content-type": "application/json" },
    body: body && JSON.stringify(body),
  });
  if (!r.ok) throw new Error(`${method} ${path}: ${r.status} ${await r.text()}`);
  return r.status === 204 ? null : r.json();
}
const signInCode = async () => (await api("POST", "/auth/sign-in-link")).path.split("#sign-in=")[1];

const project = await api("POST", "/projects", {
  name: "Shell spike",
  description: "Two generated slides, to try the HTML shell around the wasm viewer.",
});
const pid = project.id ?? project.info?.id;
const he = (await api("POST", `/projects/${pid}/slides`, { name: "Synthetic H&E", uri: "patina:demo" })).id;
const mif = (await api("POST", `/projects/${pid}/slides`, { name: "Synthetic multiplex", uri: "patina:demo-multiplex" })).id;
await api("POST", "/projects", { name: "Empty project", description: "Nothing here yet." });

const args = ["--use-angle=swiftshader", "--enable-unsafe-swiftshader", "--ignore-gpu-blocklist"];
const browser = await chromium.launch({ args });
// A browser with a profile on disk, as visitors have. `browser`'s contexts
// are private windows, whose cache is in memory and keeps no file over
// 6.55 MB (an eighth of 50 MiB): less than the viewer's wasm.
const profile = mkdtempSync(join(tmpdir(), "patina-shell-profile-"));
let onDisk = null;

async function freshPage(viewport = { width: 1280, height: 800 }, own = null) {
  const context = own ?? (await browser.newContext({ viewport }));
  const page = await context.newPage();
  const cdp = await context.newCDPSession(page);
  await cdp.send("Network.enable");
  await cdp.send("Network.emulateNetworkConditions", {
    offline: false,
    latency,
    downloadThroughput: (mbps * 1e6) / 8,
    uploadThroughput: (mbps * 1e6) / 8,
  });
  let bytes = 0;
  cdp.on("Network.loadingFinished", (e) => (bytes += e.encodedDataLength));
  const errors = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  page.on("console", (m) => {
    if (m.type() === "error" || m.type() === "warning" || process.env.VERBOSE) console.error(`[page ${m.type()}] ${m.text()}`);
  });
  last = page;
  return { context, page, bytes: () => bytes, errors };
}
const ms = (t0) => Math.round(performance.now() - t0);
const MB = (b) => Number((b / 1e6).toFixed(2));
const results = {};
let last = null;

async function waitFor(page, fn, arg, timeout = 120000) {
  const end = Date.now() + timeout;
  while (Date.now() < end) {
    try {
      const v = await page.evaluate(fn, arg);
      if (v) return v;
    } catch {}
    await new Promise((r) => setTimeout(r, 50));
  }
  throw new Error("timed out");
}

try {
  // ---- the classic viewer: /app/classic.html (egui draws everything) ----
  {
    const { page, bytes, errors } = await freshPage();
    const t0 = performance.now();
    await page.goto(`${origin}/app/classic.html#sign-in=${await signInCode()}`);
    await page.waitForFunction(() => window.patina, null, { timeout: 120000 });
    await page.evaluate(() => window.patina.ready);
    const ready = ms(t0);
    const readyBytes = bytes();
    await waitFor(page, async () => (await window.patina.run("server.list"))[0]?.signed_in);
    // Home with projects is drawn once the viewer has signed in.
    const home = ms(t0);
    await page.screenshot({ path: join(out, "shell-today-home.png") });
    await page.evaluate(([o, p]) => window.patina.act("server.open-project", { server: o, project: p }), [origin, pid]);
    await page.evaluate(() => window.patina.call("wait"));
    const projectMs = ms(t0);
    await page.evaluate((s) => window.patina.act("project.open-slide", { slide: s }), he);
    await page.evaluate(() => window.patina.call("wait"));
    const slideMs = ms(t0);
    await page.screenshot({ path: join(out, "shell-today-slide.png") });
    results.today = { first_ui_ms: ready, home_ms: home, project_ms: projectMs, slide_ms: slideMs, bytes_to_first_ui_mb: MB(readyBytes), bytes_total_mb: MB(bytes()), errors };
  }

  // ---- the shell: /app/ (HTML around the canvas), from the sign-in link
  // `patina serve` prints ----
  {
    const { page, bytes, errors } = await freshPage();
    const t0 = performance.now();
    await page.goto(`${origin}/app/#sign-in=${await signInCode()}`);
    await page.getByRole("link", { name: /^Shell spike/ }).waitFor({ timeout: 60000 });
    const home = ms(t0);
    const homeBytes = bytes();
    check(!page.url().includes("sign-in="), "the sign-in code stays in the address bar");
    await page.screenshot({ path: join(out, "shell-home.png") });

    await page.getByRole("link", { name: /^Shell spike/ }).click();
    await page.getByRole("link", { name: "Synthetic H&E" }).waitFor();
    await page.waitForFunction(() => [...document.querySelectorAll(".tile img")].every((i) => i.complete));
    const projectMs = ms(t0);
    const projectBytes = bytes();
    await page.screenshot({ path: join(out, "shell-project.png") });

    const t1 = performance.now();
    await page.getByRole("link", { name: "Synthetic H&E" }).click();
    await waitFor(page, () => window.patina?.page?.()?.place?.slide_name);
    await page.evaluate(() => window.patina.call("wait"));
    const slideMs = ms(t0);
    const slideFromClick = ms(t1);
    const startMs = await page.evaluate(() => document.querySelector(".loading") === null);
    check(startMs, "a loading message is still up");
    const st = await page.evaluate(() => window.patina.state());
    check(st.hidden_layers.includes("AnnotationPanel"), "egui panels shown in shell mode");

    // Annotations made by an agent show up in the HTML panel through
    // patina-change, with no polling.
    await page.evaluate(() => window.patina.run("objects.add", { rectangle: [2000, 2000, 9000, 7000], class: "Tumor", name: "Tumour region" }));
    await page.evaluate(() => window.patina.run("objects.add", { ellipse: [12000, 4000, 18000, 9000], class: "Stroma" }));
    await page.evaluate(() => window.patina.run("objects.add", { geometry: { type: "Polygon", coordinates: [[[20000, 3000], [26000, 5000], [24000, 11000], [19000, 9000], [20000, 3000]]] }, class: "Immune cells", name: "Lymphoid aggregate" }));
    const anns = page.locator("section.card.left ul.anns button");
    await anns.nth(2).waitFor({ timeout: 10000 });
    check((await anns.count()) === 3, "the card does not list three annotations");

    // Clicking in HTML selects in the viewer; the class chips classify.
    await anns.filter({ hasText: "Stroma" }).click();
    await waitFor(page, () => window.patina.page().slide.selected.length === 1);
    await page.locator("section.card.right").getByRole("button", { name: "Necrosis" }).click();
    await waitFor(page, async () => {
      const fc = await window.patina.run("objects.get", { selected_only: true });
      return fc.features[0]?.properties?.classification?.name !== "Stroma";
    });
    // A tool from Annotate's bar is the viewer's tool.
    await page.locator('nav[aria-label="Task"]').getByRole("button", { name: "Annotate" }).click();
    await page.getByRole("button", { name: "Polygon" }).click();
    await waitFor(page, () => window.patina.page().slide.tool === "polygon");
    check((await page.getByRole("button", { name: "Polygon" }).getAttribute("aria-pressed")) === "true", "toolbar does not show the tool");
    await page.getByRole("button", { name: "Move", exact: true }).click();
    await page.evaluate(() => window.patina.call("wait"));
    await page.screenshot({ path: join(out, "shell-viewer.png") });

    // An agent's picture of the whole window has the HTML panels in it, and
    // matches what the browser itself shows.
    await page.mouse.move(640, 400);
    await sameAsBrowser(page, "shell-agent-window.png");

    // Undo from the toolbar.
    await page.getByRole("button", { name: "Undo" }).click();
    await page.waitForTimeout(300);

    // Back to the project page: the viewer stays running, hidden; coming
    // back is instant.
    await page.locator(".acct > button").click();
    await page.getByRole("menuitem", { name: /^All slides in Shell spike/ }).click();
    await page.getByRole("link", { name: "Synthetic multiplex" }).waitFor();
    const t2 = performance.now();
    await page.getByRole("link", { name: "Synthetic multiplex" }).click();
    await waitFor(page, () => window.patina.page()?.place?.slide_name === "Synthetic multiplex" || /multiplex/i.test(window.patina.page()?.place?.slide_name || ""));
    await page.evaluate(() => window.patina.call("wait"));
    const secondSlide = ms(t2);

    // An agent that wants to open another slide asks on a card first.
    const asked = page.evaluate((s) => window.patina.run("project.open-slide", { slide: s }), he);
    const card = page.getByRole("alert", { name: "An agent asks" });
    await card.waitFor({ timeout: 10000 });
    check((await card.textContent()).includes("wants to open the slide"), `the card says ${await card.textContent()}`);
    await page.screenshot({ path: join(out, "shell-agent-asks.png") });
    await card.getByRole("button", { name: "Stay here" }).click();
    check((await asked)?.answer === "stay", "the agent was not told that the person stays");
    await card.waitFor({ state: "detached" });
    check(/multiplex/i.test(await page.evaluate(() => window.patina.page().place.slide_name)), "the slide changed anyway");

    // Compare: pick the other slide.
    await page.locator('nav[aria-label="Task"]').getByRole("button", { name: "Compare" }).click();
    await page.getByLabel("Compare with").selectOption({ label: "Synthetic H&E" });
    await waitFor(page, () => window.patina.page()?.mode === "compare");
    await page.evaluate(() => window.patina.call("wait"));
    // Each slide has its own controls, whichever pane was pressed last.
    await page.getByRole("button", { name: /^Left: channels/ }).waitFor();
    await page.getByRole("button", { name: /^Right: colour/ }).waitFor();
    const shows = () => page.evaluate(async () => (await window.patina.run("compare.state")).panes.map((p) => p.display));
    const pane1 = (await page.evaluate(async () => (await window.patina.run("compare.state")).panes[1].rect));
    const box = await page.locator("#patina").boundingBox();
    const right = [box.x + pane1[0] + pane1[2] / 2, box.y + pane1[1] + pane1[3] / 2];
    await page.mouse.click(...right);
    const first = (await shows())[0].channels.find((c) => c.visible);
    await page.getByRole("button", { name: `Hide ${first.name}` }).click();
    await page.getByLabel("Brightness").fill("0.3");
    await page.waitForTimeout(500);
    const [left, other] = await shows();
    check(!left.channels.find((c) => c.name === first.name).visible, "hiding a channel of the left slide did not");
    check(left.adjust.brightness === 0, "the right slide's brightness changed the left one's");
    check(Math.abs(other.adjust.brightness - 0.3) < 0.01, `the right slide's brightness is ${other.adjust.brightness}`);
    await page.getByLabel("Brightness").fill("0");
    // The lens, over the second pane, with no overlay and no alignment.
    await page.getByRole("button", { name: "Lens", exact: true }).click();
    await page.mouse.move(right[0] + 5, right[1]);
    await page.evaluate(() => window.patina.call("wait"));
    await page.screenshot({ path: join(out, "shell-compare.png") });

    // Reload keeps the place (the view is in the address).
    const url = page.url();
    check(/view=/.test(url), `no view in the address: ${url}`);

    results.shell = {
      first_ui_ms: home,
      home_ms: home,
      project_ms: projectMs,
      slide_ms: slideMs,
      slide_from_click_ms: slideFromClick,
      second_slide_ms: secondSlide,
      bytes_to_first_ui_mb: MB(homeBytes),
      bytes_to_project_mb: MB(projectBytes),
      bytes_total_mb: MB(bytes()),
      errors,
    };
  }

  // ---- the shell when someone spends a moment on Home first ----
  // The viewer downloads and compiles in the background from Home, so the
  // first slide opens without that wait; a second visit takes the wasm
  // from the browser's cache (the server marks it immutable).
  {
    const viewport = { width: 1280, height: 800 };
    onDisk = await chromium.launchPersistentContext(profile, { args, viewport });
    const { page, bytes } = await freshPage(viewport, onDisk);
    const t0 = performance.now();
    await page.goto(`${origin}/app/#sign-in=${await signInCode()}`);
    await page.getByRole("link", { name: /^Shell spike/ }).waitFor({ timeout: 60000 });
    await waitFor(page, () => performance.getEntriesByType("resource").some((e) => e.name.endsWith("_bg.wasm") && e.responseEnd > 0));
    const preloaded = ms(t0);
    await page.getByRole("link", { name: /^Shell spike/ }).click();
    const t1 = performance.now();
    await page.getByRole("link", { name: "Synthetic H&E" }).click();
    await waitFor(page, () => window.patina?.page?.()?.place?.slide_name);
    await page.evaluate(() => window.patina.call("wait"));
    const slideFromClick = ms(t1);
    const firstBytes = bytes();

    const t2 = performance.now();
    await page.reload();
    await waitFor(page, () => window.patina?.page?.()?.place?.slide_name);
    await page.evaluate(() => window.patina.call("wait"));
    const reloadSlide = ms(t2);
    const reloadBytes = bytes() - firstBytes;
    check(reloadBytes < 2e6, `the reload downloaded ${MB(reloadBytes)} MB: the wasm was not cached`);
    results.shell_preloaded = {
      wasm_preloaded_ms: preloaded,
      slide_from_click_ms: slideFromClick,
      reload_slide_ms: reloadSlide,
      reload_bytes_mb: MB(reloadBytes),
    };
  }

  // ---- phone ----
  {
    const { page } = await freshPage({ width: 390, height: 844 });
    await page.goto(`${origin}/app/#sign-in=${await signInCode()}`);
    await page.getByRole("link", { name: /^Shell spike/ }).waitFor({ timeout: 60000 });
    await page.screenshot({ path: join(out, "shell-phone-home.png") });
    await page.getByRole("link", { name: /^Shell spike/ }).click();
    await page.getByRole("link", { name: "Synthetic H&E" }).click();
    await waitFor(page, () => window.patina?.page?.()?.place?.slide_name);
    await page.evaluate(() => window.patina.call("wait"));
    await page.screenshot({ path: join(out, "shell-phone-viewer.png") });

    // An agent asks from another page too, and Go there goes there.
    await page.goBack();
    await page.getByRole("link", { name: "Synthetic multiplex" }).waitFor();
    const opened = page.evaluate((s) => window.patina.run("project.open-slide", { slide: s }), mif);
    const card = page.getByRole("alert", { name: "An agent asks" });
    await card.waitFor({ timeout: 10000 });
    await page.screenshot({ path: join(out, "shell-phone-agent-asks.png") });
    await card.getByRole("button", { name: "Go there" }).click();
    await opened;
    await waitFor(page, () => /multiplex/i.test(window.patina.page()?.place?.slide_name || ""), null, 20000);
    await page.locator("#patina").waitFor({ state: "visible", timeout: 10000 });
  }

  console.log(JSON.stringify({ link: { mbps, latency_ms: latency }, ...results }, null, 2));
  writeFileSync(join(out, "shell-timings.json"), JSON.stringify({ link: { mbps, latency_ms: latency }, ...results }, null, 2));
} catch (e) {
  console.error("FAILED:", e);
  if (last) await last.screenshot({ path: join(out, "shell-failed.png") }).catch(() => {});
  process.exitCode = 1;
} finally {
  await onDisk?.close();
  await browser.close();
  rmSync(profile, { recursive: true, force: true });
  server.kill();
}

/// The screenshot tool's whole-window picture against the browser's own.
async function sameAsBrowser(page, name) {
  const shot = await page.evaluate(() => window.patina.call("screenshot", { window: true }));
  check(!shot.isError, `window screenshot: ${shot.content[0].text}`);
  const [img, text] = shot.content;
  writeFileSync(join(out, name), Buffer.from(img.data, "base64"));
  const meta = JSON.parse(text.text);
  check(meta.canvas && meta.region?.length === 4, `no canvas in ${text.text}`);
  const real = (await page.screenshot()).toString("base64");
  // Mean difference per 8 x 8 block, so font smoothing does not count but
  // a missing or moved panel does.
  const off = await page.evaluate(async ([a, b]) => {
    const load = async (src) => {
      const i = new Image();
      i.src = src;
      await i.decode();
      const c = document.createElement("canvas");
      c.width = innerWidth >> 3;
      c.height = innerHeight >> 3;
      const x = c.getContext("2d");
      x.imageSmoothingQuality = "high";
      x.drawImage(i, 0, 0, c.width, c.height);
      return x.getImageData(0, 0, c.width, c.height).data;
    };
    const [p, q] = [await load(a), await load(b)];
    let n = 0;
    for (let i = 0; i < p.length; i += 4) if (Math.abs(p[i] - q[i]) + Math.abs(p[i + 1] - q[i + 1]) + Math.abs(p[i + 2] - q[i + 2]) > 60) n++;
    return n / (p.length / 4);
  }, [`data:${img.mimeType};base64,${img.data}`, `data:image/png;base64,${real}`]);
  check(off < 0.02, `the window screenshot differs from the page in ${(off * 100).toFixed(1)}% of blocks`);
}

function check(cond, what) {
  if (!cond) throw new Error(what);
}
