// The HTML shell on a shared server, end to end: the sign-in page
// (password, wrong password, guest), the terms of use, Home's project
// cards, and the viewer: its five task tabs (Look, Annotate, Cells,
// Compare, Review), the card on the left, Find anything, channels, cell
// detection, the cell table and gating, agent notes, Sign out, at laptop,
// narrow-laptop and phone sizes.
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
import { freePort } from "../port.mjs";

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
const port = await freePort();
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

/// Every task tab shows whole inside the window, none covering another.
async function tasksWhole(page) {
  return page.evaluate(() => {
    const tabs = [...document.querySelectorAll('nav[aria-label="Task"] button')].map((b) => b.getBoundingClientRect());
    if (tabs.length !== 5) return `found ${tabs.length} task tabs`;
    for (const [i, r] of tabs.entries()) {
      if (r.width < 24 || r.left < 0 || r.right > innerWidth) return `task tab ${i} is cut off`;
      if (i && r.left < tabs[i - 1].right - 2) return `task tabs ${i - 1} and ${i} overlap`;
    }
    const b = tabs[0];
    const el = document.elementFromPoint(b.left + b.width / 2, b.top + b.height / 2);
    return el?.closest('nav[aria-label="Task"]') ? null : "something covers the first task tab";
  });
}
const task = (page, name) => page.locator('nav[aria-label="Task"]').getByRole("button", { name, exact: true }).click();
const setRange = (loc, v) =>
  loc.evaluate((el, v) => {
    el.value = String(v);
    el.dispatchEvent(new Event("input", { bubbles: true }));
  }, v);

async function signInAs(page, login) {
  await page.goto(`${origin}/app/shell/`);
  await page.getByRole("heading", { name: "Sign in to E2E Lab" }).waitFor({ timeout: 60000 });
  await page.getByLabel("Login").fill(login);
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

    // The viewer at a laptop size: the slide fills the window, the task
    // tabs are whole, and Look's card lists the annotations.
    await page.getByRole("link", { name: /^Lab cases/ }).click();
    await page.getByRole("link", { name: "Synthetic H&E" }).click();
    await waitFor(page, () => window.patina?.page?.()?.place?.slide_name);
    await page.evaluate(() => window.patina.call("wait"));
    await page.evaluate(() => window.patina.run("objects.add", { rectangle: [2000, 2000, 9000, 7000], class: "Tumor", name: "Tumour region" }));
    const card = page.locator("section.card.left");
    await card.getByRole("button", { name: /Tumour region/ }).waitFor({ timeout: 10000 });
    check((await tasksWhole(page)) === null, await tasksWhole(page));
    const canvasBox = await page.locator("#patina").boundingBox();
    check(Math.abs(canvasBox.x + canvasBox.width - 1280) <= 1 && canvasBox.x < 80 && canvasBox.height >= 799, `the canvas is ${canvasBox.width}x${canvasBox.height}, not the window beside the rail`);
    await shot(page, "viewer-laptop");

    // Picking an annotation selects it and shows its details on the right.
    await card.getByRole("button", { name: /Tumour region/ }).click();
    await page.locator("section.card.right").getByLabel("Name").waitFor({ timeout: 10000 });
    check((await page.locator("section.card.right").getByLabel("Name").inputValue()) === "Tumour region", "details show another name");
    await page.locator("section.card.right").getByRole("button", { name: "Stroma" }).click();
    await waitFor(page, () => window.patina.run("objects.get").then((f) => f.features[0].properties.classification?.name === "Stroma"), undefined, 10000);
    await page.locator("section.card.right").getByRole("button", { name: "Close" }).click();

    // Folded, the card is a button that says what it holds.
    await page.getByRole("button", { name: "Fold this card" }).click();
    await page.locator("button.unfold").waitFor();
    await shot(page, "viewer-folded");
    await page.locator("button.unfold").click();
    await card.waitFor();

    // Colour on a brightfield slide: brightness, contrast and gamma.
    const contrast = card.getByRole("slider", { name: "Contrast" });
    await contrast.waitFor();
    await setRange(contrast, 1.5);
    await waitFor(page, () => Math.abs(window.patina.page().slide.display.adjust.contrast - 1.5) < 1e-3, undefined, 10000);
    await card.getByRole("button", { name: "Reset", exact: true }).click();
    await waitFor(page, () => window.patina.page().slide.display.adjust.contrast === 1, undefined, 10000);

    // Annotate: the drawing tools under the tabs, and the class new
    // shapes get.
    await task(page, "Annotate");
    await page.getByRole("group", { name: "Drawing tools" }).getByRole("button", { name: "Rectangle" }).click();
    await waitFor(page, () => window.patina.page().slide.tool === "rectangle", undefined, 10000);
    await card.getByRole("group", { name: "Class for new shapes" }).getByRole("button", { name: "Tumor" }).click();
    await waitFor(page, () => window.patina.page().slide.draw_class === "Tumor", undefined, 10000);
    await shot(page, "viewer-annotate");
    await page.getByRole("group", { name: "Drawing tools" }).getByRole("button", { name: "Move", exact: true }).click();
    await waitFor(page, () => window.patina.page().slide.tool === "move", undefined, 10000);

    // Find anything: Ctrl+K, a few letters, Enter.
    const scaleBar = () => window.patina.page().commands.find((c) => c.id === "view.scale-bar")?.on;
    const before = await page.evaluate(scaleBar);
    await page.keyboard.press("Control+k");
    await page.getByRole("dialog", { name: "Find anything" }).waitFor();
    await page.keyboard.type("scale bar");
    await shot(page, "find");
    await page.keyboard.press("Enter");
    await waitFor(page, (b) => window.patina.page().commands.find((c) => c.id === "view.scale-bar")?.on !== b, before, 10000);
    check((await page.getByRole("dialog", { name: "Find anything" }).count()) === 0, "Find anything stayed open");

    // A multiplex slide from the slides strip: channels in use get a row,
    // the rest are chips.
    await task(page, "Look");
    await page.locator(".filmstrip").getByRole("button", { name: /Synthetic multiplex/ }).click();
    await waitFor(page, () => /multiplex/i.test(window.patina.page()?.place?.slide_name || "") && window.patina.page()?.slide?.display?.channels?.length === 6);
    await page.evaluate(() => window.patina.call("wait"));
    const first = await page.evaluate(() => window.patina.page().slide.display.channels[0]);
    await card.getByRole("button", { name: `Hide ${first.name}` }).click();
    await waitFor(page, () => window.patina.page().slide.display.channels[0].visible === false, undefined, 10000);
    await card.getByRole("group", { name: "Show a channel" }).getByRole("button", { name: first.name }).click();
    await waitFor(page, () => window.patina.page().slide.display.channels[0].visible === true, undefined, 10000);
    await setRange(card.getByRole("slider", { name: `${first.name}: black at` }), 400);
    await waitFor(page, (m) => Math.abs(window.patina.page().slide.display.channels[0].min - m) > 1, first.min, 10000);
    await shot(page, "display-multiplex");

    // Cells: find them in view, then the classes, the plot, the table and
    // the gating.
    await task(page, "Cells");
    // (A small square, so the test doesn't wait on the whole view.)
    await card.getByRole("button", { name: "In view" }).waitFor();
    await page.evaluate(() => {
      const [x, y] = window.patina.page().place.view;
      return window.patina.run("analysis.detect", { rect: [x - 400, y - 400, 800, 800] });
    });
    await waitFor(page, () => window.patina.page().slide.detections > 20, undefined, 180000);
    await card.locator(".types li").first().waitFor({ timeout: 60000 });
    await card.getByText("Table").click();
    await card.locator("table.cells tbody tr").first().waitFor({ timeout: 30000 });
    await card.locator("table.cells tbody tr").nth(2).click();
    await waitFor(page, () => window.patina.page().slide.cell === 2, undefined, 10000);
    const measure = card.getByRole("button", { name: "Measure the markers" });
    if (await measure.count()) {
      await measure.click();
      await card.locator(".markers .marker").first().waitFor({ timeout: 120000 });
    }
    const markers = card.locator(".markers .marker");
    if (await markers.count()) {
      await markers.first().click();
      await card.locator("svg.hist rect").first().waitFor({ timeout: 30000 });
      await card.getByRole("button", { name: "Auto", exact: true }).first().click();
      await waitFor(page, () => window.patina.run("multiplex.gating").then((g) => g.markers.length === 1), undefined, 20000);
    }
    await page.evaluate(() => window.patina.call("wait"));
    await shot(page, "viewer-cells");

    // Review: an agent's notes on the slide. A finding to accept, and a
    // question to answer from its choices.
    await task(page, "Review");
    const review = page.locator("section.card.left");
    await page.evaluate(() => window.patina.run("notes.post", { kind: "finding", text: "Dense lymphocytes along the edge", anchor: "view" }));
    await review.getByText("Dense lymphocytes along the edge").waitFor({ timeout: 10000 });
    await review.getByRole("button", { name: "Accept", exact: true }).click();
    await review.getByText(/^Accepted/).waitFor({ timeout: 10000 });
    await page.evaluate(() => window.patina.run("notes.post", { kind: "question", text: "Is the left edge tumour?", options: ["Yes", "No"] }));
    await review.getByRole("group", { name: "Answers" }).getByRole("button", { name: "No" }).click();
    await review.locator(".reply", { hasText: "No" }).waitFor({ timeout: 10000 });
    await shot(page, "viewer-review-notes");

    // A narrow laptop: the tabs still whole.
    await page.setViewportSize({ width: 900, height: 700 });
    await page.waitForTimeout(300);
    check((await tasksWhole(page)) === null, `at 900: ${await tasksWhole(page)}`);
    await shot(page, "viewer-900");
    // The way out of the viewer: back to the project's slides.
    const back = await page.getByRole("link", { name: /^Back to / }).getAttribute("href");
    check(/^#\/projects\/[^/]+$/.test(back ?? ""), `the viewer's back button goes to ${back}`);

    // Sign out from the account menu: back to the sign-in page.
    await page.locator(".acct > button").click();
    await page.getByRole("menuitem", { name: "Sign out", exact: true }).click();
    await page.getByRole("heading", { name: "Sign in to E2E Lab" }).waitFor({ timeout: 30000 });
    check(errors.length === 0, `page errors: ${errors.join("; ")}`);
  }

  // ---- a sign-in link pasted into the open tab, wherever it is ----
  {
    const { page } = await freshPage();
    await page.goto(`${origin}/app/shell/`);
    await page.getByRole("heading", { name: "Sign in to E2E Lab" }).waitFor({ timeout: 60000 });
    const link = await api("POST", "/auth/sign-in-link");
    await page.evaluate((h) => (location.hash = h), link.path.slice(link.path.indexOf("#")));
    await page.getByRole("link", { name: /^Lab cases/ }).waitFor({ timeout: 30000 });
    check(!page.url().includes("sign-in="), "a pasted code stays in the address bar");

    // ---- this server has no data catalog, and says where there is one ----
    for (const [at, to] of [["", ""], ["/gtex", "/gtex"]]) {
      await page.goto(`${origin}/app/shell/#/catalog${at}`);
      await page.getByText("This server has no data catalog.").waitFor({ timeout: 10000 });
      check((await page.getByRole("link", { name: "patina.bio" }).getAttribute("href")) === `https://patina.bio/app/#/catalog${to}`, `the catalog's address with "${at}" leads elsewhere`);
      check((await page.getByText("Loading the catalog").count()) === 0, "it still says that it is loading");
    }
    await page.setViewportSize({ width: 390, height: 844 });
    check(await noSideways(page), "the page about the catalog scrolls sideways");
    await shot(page, "no-catalog-phone");
    await page.close();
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

  // ---- projects are made in one of your groups, and organised only by those who may ----
  {
    await api("POST", "/users", { login: "bob", display_name: "Bob", password: PASSWORD });
    for (const [name, level] of [["lab", "read-write"], ["readers", "read-only"]]) {
      const g = await api("POST", "/groups", { name, level });
      await api("PUT", `/groups/${g.id}/members/bob`, { role: "member" });
      await api("POST", "/projects", { name: `Eve's in ${name}`, group: name });
    }
    const { page, errors } = await freshPage();
    await signInAs(page, "bob");
    await page.getByRole("button", { name: "I accept" }).click();
    const edit = page.getByRole("button", { name: "Edit project" });
    for (const [name, may] of [["lab", true], ["readers", false]]) {
      await page.getByRole("navigation", { name: "Places" }).getByRole("link", { name: "Home" }).click();
      await page.getByRole("link", { name: new RegExp(`^Eve's in ${name}`) }).click();
      await page.getByText(may ? /No slides yet/ : /0 of 0 slides/).waitFor({ timeout: 10000 });
      check((await edit.count()) === (may ? 1 : 0), `Bob ${may ? "can't" : "can"} edit a project in a ${name} group`);
      check((await page.getByRole("button", { name: "Delete project" }).count()) === 0, "Bob can delete Eve's project");
    }
    await page.goto(`${origin}/app/shell/#/projects`);
    await page.getByLabel("Name of the new project").fill("Bob's");
    await page.getByLabel("In group").selectOption("readers");
    await page.getByRole("button", { name: "New project" }).click();
    await page.getByRole("heading", { name: "Bob's" }).waitFor({ timeout: 10000 });
    check((await api("GET", "/projects")).find((p) => p.name === "Bob's").group.name === "readers", "Bob's project is not in the group picked for it");
    await page.getByRole("button", { name: "Delete project" }).waitFor();
    check(errors.length === 0, `page errors: ${errors.join("; ")}`);
  }

  // ---- a phone ----
  {
    const { page, errors } = await freshPage({ width: 390, height: 844 });
    await signInAs(page, "eve");
    await page.getByRole("link", { name: /^Lab cases/ }).waitFor({ timeout: 30000 });
    check(await noSideways(page), "Home scrolls sideways on a phone");
    await shot(page, "phone-home");
    await page.getByRole("link", { name: /^Lab cases/ }).click();
    check(await noSideways(page), "the project page scrolls sideways on a phone");
    await page.getByRole("link", { name: "Synthetic H&E" }).click();
    await waitFor(page, () => window.patina?.page?.()?.place?.slide_name);
    await page.evaluate(() => window.patina.call("wait"));
    // The slide gets the screen: no sheet open, the tasks along the
    // bottom with 40 px targets.
    check((await page.locator("section.sheet").count()) === 0, "a sheet starts open on a phone");
    check((await tasksWhole(page)) === null, `on a phone: ${await tasksWhole(page)}`);
    const tapSmall = await page.evaluate(() =>
      [...document.querySelectorAll('nav[aria-label="Task"] button, .where button, .actions button')]
        .map((b) => b.getBoundingClientRect())
        .filter((r) => r.width && (r.height < 40 || r.width < 40)).length,
    );
    check(tapSmall === 0, `${tapSmall} buttons are under 40 px`);
    await shot(page, "phone-viewer");
    // A task opens a sheet over the lower part; the slide keeps the rest.
    await task(page, "Look");
    await page.locator("section.sheet").waitFor();
    const sheetTop = await page.evaluate(() => document.querySelector("section.sheet").getBoundingClientRect().top / innerHeight);
    check(sheetTop > 0.45, `the sheet covers ${Math.round((1 - sheetTop) * 100)}% of the screen`);
    await page.getByRole("slider", { name: "Brightness" }).waitFor();
    await shot(page, "phone-look");
    await task(page, "Annotate");
    await page.locator("section.sheet").getByRole("button", { name: "Rectangle" }).waitFor();
    await shot(page, "phone-annotate");
    // Tapping the open task again closes its sheet.
    await task(page, "Annotate");
    await page.waitForTimeout(200);
    check((await page.locator("section.sheet").count()) === 0, "the sheet stayed open");
    check(errors.length === 0, `page errors: ${errors.join("; ")}`);
  }
  // ---- slides that need each person's own Hugging Face account ----
  // The server's side is tests/personal.rs; here its answers are made up.
  for (const viewport of [{ width: 1280, height: 800 }, { width: 390, height: 844 }]) {
    const { page, errors } = await freshPage(viewport);
    let connected = false;
    await page.route("**/api/v1/server", async (r) => r.fulfill({ json: { ...(await (await r.fetch()).json()), own_accounts: true } }));
    await page.route("**/api/v1/me/hugging-face*", (r) => {
      if (r.request().method() === "PUT") {
        if (r.request().postDataJSON().token !== "hf_test") return r.fulfill({ status: 400, json: { error: "bad_request", message: "Hugging Face does not accept this token." } });
        connected = true;
      }
      if (r.request().method() === "DELETE") {
        connected = false;
        return r.fulfill({ status: 204 });
      }
      return r.fulfill({
        json: {
          enabled: true,
          connected,
          name: connected ? "eve-hf" : undefined,
          token_page: "https://huggingface.co/settings/tokens/new",
          datasets: [{ repo: "lab/slides", page: "https://huggingface.co/datasets/lab/slides", access: connected ? "granted" : "no-token", message: connected ? "You have access." : "Connect your account." }],
        },
      });
    });
    await signInAs(page, "eve");
    await page.getByRole("link", { name: /^Lab cases/ }).click();
    await page.getByRole("button", { name: "Get access…" }).click();
    const dialog = page.getByRole("dialog", { name: "Hugging Face account" });
    await dialog.getByRole("link", { name: "Read and accept the terms" }).waitFor();
    check(await noSideways(page), "the project page scrolls sideways with the access notice");
    await shot(page, `own-account-${viewport.width}`);
    await dialog.getByLabel("Access token").fill("hf_wrong");
    await dialog.getByRole("button", { name: "Connect", exact: true }).click();
    await dialog.getByRole("alert").getByText("does not accept this token").waitFor();
    await dialog.getByLabel("Access token").fill("hf_test");
    await dialog.getByRole("button", { name: "Connect", exact: true }).click();
    await dialog.getByText("Connected as eve-hf.").waitFor();
    check((await dialog.getByLabel("Access token").count()) === 0, "the token box stays after connecting");
    // Closing shows the project again, now with its pictures and no notice.
    await Promise.all([page.waitForEvent("load"), dialog.getByRole("button", { name: "Close" }).click()]);
    await page.getByRole("link", { name: "Synthetic H&E" }).waitFor();
    await page.waitForTimeout(500);
    check((await page.getByRole("button", { name: "Get access…" }).count()) === 0, "the notice stays after connecting");
    // The account is in the menu under the person's name, to disconnect.
    await page.locator('header button[aria-haspopup]').last().click();
    await page.getByRole("menuitem", { name: "Hugging Face account…" }).click();
    await dialog.getByRole("button", { name: "Disconnect" }).click();
    await dialog.getByLabel("Access token").waitFor();
    check(errors.length === 0, `page errors: ${errors.join("; ")}`);
  }
  console.log("shell sign-in, terms, Home and viewer: ok");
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
