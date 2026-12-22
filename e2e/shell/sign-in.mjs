// The HTML shell on a shared server, end to end: the sign-in page
// (password, wrong password, guest), the terms of use, Home's project
// cards, the account menu's Sign out, and the viewer's Layers tray and
// mode tabs at laptop, narrow-laptop and phone sizes.
//
//   (cd crates/patina-app && trunk build --release)
//   (cd web-shell && npm ci && npm run build)
//   node e2e/shell/sign-in.mjs [target/debug/patina-server] [crates/patina-app/dist] [web-shell/dist]
//
// Writes screenshots to e2e-out/shell-signin-*.png.
import { spawn } from "node:child_process";
import { cpSync, mkdirSync, mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createRequire } from "node:module";

const require = createRequire(import.meta.url);
const { chromium } = require("playwright");

const bin = process.argv[2] || "target/debug/patina-server";
const dist = process.argv[3] || "crates/patina-app/dist";
const shellDist = process.argv[4] || "web-shell/dist";
const out = "e2e-out";
mkdirSync(out, { recursive: true });

const web = mkdtempSync(join(tmpdir(), "patina-shell-web-"));
cpSync(dist, web, { recursive: true });
cpSync(shellDist, join(web, "shell"), { recursive: true });

// A shared server with passwords, guests and terms of use.
const data = mkdtempSync(join(tmpdir(), "patina-shell-shared-"));
const theme = join(data, "theme");
mkdirSync(theme);
writeFileSync(
  join(theme, "terms.md"),
  "# Terms\n\nUse **{{ site.name }}** for research only. Version {{ terms.version }}.\n",
);
writeFileSync(
  join(data, "server.toml"),
  `[guests]\nenabled = true\n\n[site]\ntheme_dir = ${JSON.stringify(theme)}\n\n[site.terms]\nversion = "2026-12-21"\ntitle = "Terms of use"\n`,
);
const PASSWORD = "eve-password";
await new Promise((resolve, reject) => {
  const p = spawn(bin, ["--data", data, "user", "add", "eve", "--name", "Eve", "--admin"], {
    env: { ...process.env, PATINA_PASSWORD: PASSWORD },
    stdio: "inherit",
  });
  p.on("exit", (c) => (c === 0 ? resolve() : reject(new Error(`user add exited ${c}`))));
});
const port = 7800 + Math.floor(Math.random() * 500);
const origin = `http://127.0.0.1:${port}`;
const server = spawn(bin, ["--data", data, "--web", web, "--addr", `127.0.0.1:${port}`, "--name", "E2E Lab"], {
  stdio: ["ignore", "pipe", "inherit"],
});
await new Promise((resolve, reject) => {
  let buf = "";
  server.stdout.on("data", (d) => {
    buf += d;
    if (buf.includes("Patina server on")) resolve();
  });
  server.on("exit", (c) => reject(new Error(`patina-server exited with ${c}`)));
  setTimeout(() => reject(new Error("patina-server did not start")), 30000);
});

// Eve's project, made over the API (accepting the terms first, as every
// client must).
const login = await (
  await fetch(`${origin}/api/v1/auth/login`, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ login: "eve", password: PASSWORD, client: "e2e" }),
  })
).json();
async function api(method, path, body) {
  const r = await fetch(origin + "/api/v1" + path, {
    method,
    headers: { authorization: `Bearer ${login.token}`, "content-type": "application/json" },
    body: body && JSON.stringify(body),
  });
  if (!r.ok) throw new Error(`${method} ${path}: ${r.status} ${await r.text()}`);
  return r.status === 204 ? null : r.json();
}
const createProject = async () => {
  await api("POST", "/terms/accept", { version: "2026-12-21" });
  const p = await api("POST", "/projects", { name: "Lab cases", description: "Two generated slides." });
  const id = p.id ?? p.info?.id;
  await api("POST", `/projects/${id}/slides`, { name: "Synthetic H&E", uri: "patina:demo" });
  await api("POST", `/projects/${id}/slides`, { name: "Synthetic multiplex", uri: "patina:demo-multiplex" });
  return id;
};
process.on("exit", () => server.kill());
const pid = await createProject();

const browser = await chromium.launch({
  args: ["--use-angle=swiftshader", "--enable-unsafe-swiftshader", "--ignore-gpu-blocklist"],
});
let last = null;
async function freshPage(viewport = { width: 1280, height: 800 }) {
  const context = await browser.newContext({ viewport });
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  page.on("console", (m) => {
    if (m.type() === "error" || process.env.VERBOSE) console.error(`[page ${m.type()}] ${m.text()}`);
  });
  last = page;
  return { context, page, errors };
}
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
const shot = (page, name) => page.screenshot({ path: join(out, `shell-signin-${name}.png`) });
const noSideways = (page) => page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1);

/// Every mode tab shows whole inside the window, none covering another.
async function modesWhole(page) {
  return page.evaluate(() => {
    const tabs = [...document.querySelectorAll('[aria-label="Mode"] [role="tab"]')].map((b) => b.getBoundingClientRect());
    if (tabs.length !== 4) return `found ${tabs.length} mode tabs`;
    for (const [i, r] of tabs.entries()) {
      if (r.width < 24 || r.left < 0 || r.right > innerWidth) return `mode tab ${i} is cut off`;
      if (i && r.left < tabs[i - 1].right - 2) return `mode tabs ${i - 1} and ${i} overlap`;
    }
    const b = tabs[0];
    const el = document.elementFromPoint(b.left + b.width / 2, b.top + b.height / 2);
    return el?.closest('[role="tab"]') ? null : "something covers the first mode tab";
  });
}

async function signInAsEve(page) {
  await page.goto(`${origin}/app/shell/`);
  await page.getByRole("heading", { name: "Sign in to E2E Lab" }).waitFor({ timeout: 60000 });
  await page.getByLabel("Login").fill("eve");
  await page.getByLabel("Password").fill(PASSWORD);
  await page.getByRole("button", { name: "Sign in", exact: true }).click();
}

try {
  // ---- password, wrong then right; the terms; Home; Sign out ----
  {
    const { page, errors } = await freshPage();
    await page.goto(`${origin}/app/shell/#/projects/${pid}`);
    await page.getByRole("heading", { name: "Sign in to E2E Lab" }).waitFor({ timeout: 60000 });
    check(await page.getByRole("button", { name: "Try it as a guest" }).isVisible(), "no guest button");
    await shot(page, "page");
    await page.getByLabel("Login").fill("eve");
    await page.getByLabel("Password").fill("not her password");
    await page.getByRole("button", { name: "Sign in", exact: true }).click();
    await page.getByRole("alert").waitFor();
    await page.getByLabel("Password").fill(PASSWORD);
    await page.getByRole("button", { name: "Sign in", exact: true }).click();
    // Accepted over the API, so the browser goes straight on; the address
    // it was opened at is kept.
    await page.getByRole("link", { name: "Synthetic H&E" }).waitFor({ timeout: 30000 });
    check(page.url().includes(`#/projects/${pid}`), `lost the address: ${page.url()}`);
    await page.getByRole("link", { name: "Home", exact: true }).click();
    await page.getByRole("link", { name: /^Lab cases/ }).waitFor();
    const cover = page.locator(".card img.cover");
    await cover.waitFor({ timeout: 30000 });
    check(await noSideways(page), "Home scrolls sideways at 1280");
    await shot(page, "home");

    // The viewer at a laptop size: Layers open beside the slide, the
    // mode tabs whole.
    await page.getByRole("link", { name: /^Lab cases/ }).click();
    await page.getByRole("link", { name: "Synthetic H&E" }).click();
    await waitFor(page, () => window.patina?.page?.()?.place?.slide_name);
    await page.evaluate(() => window.patina.call("wait"));
    await page.evaluate(() => window.patina.run("objects.add", { rectangle: [2000, 2000, 9000, 7000], class: "Tumor", name: "Tumour region" }));
    await page.getByRole("option").first().waitFor({ timeout: 10000 });
    check(await page.getByRole("tab", { name: "Layers" }).isVisible(), "no Layers tab");
    check((await modesWhole(page)) === null, await modesWhole(page));
    await shot(page, "viewer-laptop");

    // Closed, the tray is a labelled strip with a count, not gone.
    await page.getByRole("button", { name: "Hide the layers panel" }).click();
    const strip = page.locator("button.strip");
    await strip.waitFor();
    check(/Layers\s*1/.test(await strip.innerText()), `strip says ${await strip.innerText()}`);
    await shot(page, "viewer-closed");
    await strip.click();
    await page.getByRole("tab", { name: "Layers" }).waitFor();

    // Display on a brightfield slide: brightness, contrast and gamma.
    await page.getByRole("tab", { name: "Display" }).click();
    const contrast = page.getByRole("slider", { name: /^Contrast/ });
    await contrast.waitFor();
    await contrast.evaluate((el) => {
      el.value = "1.5";
      el.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await waitFor(page, () => Math.abs(window.patina.page().slide.display.adjust.contrast - 1.5) < 1e-3, undefined, 10000);
    await page.getByRole("button", { name: "Reset", exact: true }).click();
    await waitFor(page, () => window.patina.page().slide.display.adjust.contrast === 1, undefined, 10000);

    // Display on a multiplex slide: a row per channel.
    await page.getByRole("tab", { name: "Slides" }).click();
    await page.locator(".slides a", { hasText: "Synthetic multiplex" }).click();
    await waitFor(page, () => /multiplex/i.test(window.patina.page()?.place?.slide_name || "") && window.patina.page()?.slide?.display?.channels?.length === 6);
    await page.evaluate(() => window.patina.call("wait"));
    await page.getByRole("tab", { name: "Display" }).click();
    const first = await page.evaluate(() => window.patina.page().slide.display.channels[0]);
    await page.locator(".channels li").first().getByRole("checkbox").uncheck();
    await waitFor(page, () => window.patina.page().slide.display.channels[0].visible === false, undefined, 10000);
    const minBox = page.getByLabel(`${first.name} minimum value`);
    await minBox.fill("1234");
    await minBox.press("Enter");
    await waitFor(page, () => Math.abs(window.patina.page().slide.display.channels[0].min - 1234) < 1, undefined, 10000);
    await page.locator(".channels li").first().getByRole("checkbox").check();
    await page.getByRole("button", { name: "Auto", exact: true }).last().click();
    await waitFor(page, () => Math.abs(window.patina.page().slide.display.channels[0].min - 1234) > 1, undefined, 10000);
    await page.evaluate(() => window.patina.call("wait"));
    await shot(page, "display-multiplex");

    // A narrow laptop: modes still whole, the tools drop to glyphs.
    await page.setViewportSize({ width: 900, height: 700 });
    await page.waitForTimeout(300);
    check((await modesWhole(page)) === null, `at 900: ${await modesWhole(page)}`);
    await shot(page, "viewer-900");

    // Sign out from the account menu: back to the sign-in page.
    await page.locator(".account > button").click();
    await page.getByRole("menuitem", { name: "Sign out" }).click();
    await page.getByRole("heading", { name: "Sign in to E2E Lab" }).waitFor({ timeout: 30000 });
    check(errors.length === 0, `page errors: ${errors.join("; ")}`);
  }

  // ---- a guest: the terms first, then an empty Home ----
  {
    const { page, errors } = await freshPage();
    await page.goto(`${origin}/app/shell/`);
    await page.getByRole("button", { name: "Try it as a guest" }).click();
    await page.getByRole("heading", { name: "Terms of use" }).waitFor({ timeout: 30000 });
    check((await page.locator(".terms").innerText()).includes("E2E Lab for research only"), "terms not filled in");
    await shot(page, "terms");
    await page.getByRole("button", { name: "I accept" }).click();
    await page.getByRole("heading", { name: "Home" }).waitFor({ timeout: 30000 });
    check(await page.getByText("guest account").isVisible(), "Home does not say guest");
    check(errors.length === 0, `page errors: ${errors.join("; ")}`);
  }

  // ---- a phone ----
  {
    const { page, errors } = await freshPage({ width: 390, height: 844 });
    await signInAsEve(page);
    await page.getByRole("link", { name: /^Lab cases/ }).waitFor({ timeout: 30000 });
    check(await noSideways(page), "Home scrolls sideways on a phone");
    await shot(page, "phone-home");
    await page.getByRole("link", { name: /^Lab cases/ }).click();
    check(await noSideways(page), "the project page scrolls sideways on a phone");
    await page.getByRole("link", { name: "Synthetic H&E" }).click();
    await waitFor(page, () => window.patina?.page?.()?.place?.slide_name);
    await page.evaluate(() => window.patina.call("wait"));
    // The slide gets the screen: the tray starts closed, as a bar along the
    // bottom, with a one-time pointer to it.
    check(await page.locator("#side").isHidden(), "the layers sheet starts open on a phone");
    await page.locator("button.strip").waitFor();
    await page.getByRole("note").waitFor({ timeout: 10000 });
    check((await modesWhole(page)) === null, `on a phone: ${await modesWhole(page)}`);
    const tapSmall = await page.evaluate(() =>
      [...document.querySelectorAll(".toolbar button, button.strip")]
        .filter((b) => b.offsetParent)
        .map((b) => b.getBoundingClientRect())
        .filter((r) => r.right > 0 && r.left < innerWidth && (r.height < 40 || r.width < 40)).length,
    );
    check(tapSmall === 0, `${tapSmall} toolbar buttons are under 40 px`);
    await shot(page, "phone-viewer");
    await page.getByRole("button", { name: "Show layers" }).click();
    await page.getByRole("tab", { name: "Layers" }).waitFor();
    const canvasShare = await page.evaluate(() => document.querySelector("#patina").getBoundingClientRect().height / innerHeight);
    check(canvasShare > 0.35, `the open sheet leaves the slide ${Math.round(canvasShare * 100)}% of the screen`);
    await shot(page, "phone-layers");
    await page.getByRole("tab", { name: "Display" }).click();
    await page.getByRole("slider", { name: /^Brightness/ }).waitFor();
    await shot(page, "phone-display");
    await page.getByRole("tab", { name: "Layers" }).click();
    // Seen once, the pointer does not come back.
    await page.getByRole("button", { name: "Hide the layers panel" }).click();
    await page.waitForTimeout(200);
    check((await page.getByRole("note").count()) === 0, "the pointer came back");
    check(errors.length === 0, `page errors: ${errors.join("; ")}`);
  }
  console.log("shell sign-in, terms, Home and tray: ok");
} catch (e) {
  console.error("FAILED:", e);
  if (last) await last.screenshot({ path: join(out, "shell-signin-failed.png") }).catch(() => {});
  process.exitCode = 1;
} finally {
  await browser.close();
  server.kill();
}

function check(cond, what) {
  if (!cond) throw new Error(what);
}
